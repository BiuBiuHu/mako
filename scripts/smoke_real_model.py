#!/usr/bin/env python3
"""Real-model smoke test: runs the release binary against a real provider in temp workspaces.

Design and rationale: docs/real-model-smoke/04-engineering/technical-design.md

  python3 scripts/smoke_real_model.py --binary target/release/mako --provider qwen
  python3 scripts/smoke_real_model.py --binary target/release/mako --self-test   # no key, no cost

Hard checks (fail) look at real effects: file contents, session structure, archives.
Soft checks (warn) look at how the model got there, e.g. whether it used grep.
Exit code: 0 all hard checks passed, 1 a scenario failed, 2 setup problem (e.g. missing key).
"""
import argparse
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KEY_ENV = {
    "qwen": "DASHSCOPE_API_KEY",
    "qwen-token-plan": "QIANWEN_TOKEN_PLAN_API_KEY",
    "deepseek": "DEEPSEEK_API_KEY",
    "glm": "ZAI_API_KEY",
    "kimi": "MOONSHOT_API_KEY",
    "minimax": "MINIMAX_API_KEY",
}
SELF_TEST_KEY = "self-test-key"
SCENARIOS = ["answer", "read", "grep", "edit", "todos", "plan", "compact"]


class Failure(Exception):
    pass


def fixture(workspace: Path, token: str):
    """A tiny project every scenario starts from."""
    files = {
        "README.md": "# Fixture\n\nA small project used by the Mako smoke test.\n",
        "notes/handover.txt": f"Handover notes.\nThe deployment passphrase is {token}.\nDo not share it.\n",
        "src/config.txt": "name=demo\ntimeout=10\nmode=fast\n",
        "src/util/hash.rs": "pub fn compute_checksum(data: &[u8]) -> u32 {\n    data.iter().map(|b| *b as u32).sum()\n}\n",
        "logs/big.log": "".join(f"{i:05} INFO request handled in {i % 97} ms\n" for i in range(220)),
    }
    for i in range(12):
        files[f"src/mod_{i}.rs"] = f"pub fn helper_{i}() -> u32 {{ {i} }}\n"
    for path, content in files.items():
        target = workspace / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)


def tool_calls(session: dict) -> list:
    return [c["function"]["name"] for m in session["messages"] if m["role"] == "assistant"
            for c in (m.get("tool_calls") or [])]


def validate(session: dict):
    """Same pairing rules as Session::validate."""
    pending, seen = set(), set()
    messages = session["messages"]
    if not messages or messages[0]["role"] != "system":
        raise Failure("会话缺少 system 消息")
    for m in messages:
        if m["role"] == "tool":
            if m.get("tool_call_id") not in pending:
                raise Failure("tool 结果没有对应调用")
            pending.remove(m["tool_call_id"])
        else:
            if pending:
                raise Failure("工具调用结果不完整")
            for c in m.get("tool_calls") or []:
                if c["id"] in seen:
                    raise Failure("重复工具 ID")
                seen.add(c["id"])
                pending.add(c["id"])
    if pending:
        raise Failure("会话以未完成的工具调用结束")


def normalize(text: str) -> str:
    return re.sub(r"\s+", "", text or "").lower()


class Runner:
    def __init__(self, args, config: Path | None, env: dict):
        self.args, self.config, self.env = args, config, env

    def run(self, workspace: Path, prompt: str, session: Path, write=False, resume=False) -> dict:
        command = [str(Path(self.args.binary).resolve())]
        if self.config:
            command += ["--config", str(self.config)]
        command += ["run", "--json", "--workspace", str(workspace), "--session", str(session),
                    "--max-steps", str(self.args.max_steps)]
        if self.args.provider:
            command += ["--provider", self.args.provider]
        if self.args.model:
            command += ["--model", self.args.model]
        if write:
            command.append("--allow-write")
        if resume:
            command.append("--resume")
        command.append(prompt)
        process = subprocess.run(command, capture_output=True, text=True, env=self.env,
                                 timeout=self.args.timeout)
        if process.returncode != 0:
            raise Failure(f"mako 退出码 {process.returncode}：{process.stderr.strip()[-600:]}")
        return json.loads(process.stdout.strip().splitlines()[-1])


def scenario(name, runner: Runner, base: Path, token: str):
    """Returns (warnings, details). Raises Failure on a hard check."""
    workspace = base / name
    workspace.mkdir()
    fixture(workspace, token)
    session = base / f"{name}.session.json"
    warnings = []

    def load():
        data = json.loads(session.read_text())
        validate(data)
        return data

    if name == "answer":
        result = runner.run(workspace, "只输出一个阿拉伯数字，不要解释：17 加 25 等于多少？", session)
        if "42" not in result["text"]:
            raise Failure(f"回答不含 42：{result['text'][:200]}")
    elif name == "read":
        result = runner.run(workspace, "notes 目录里的交接文件写了部署口令。读取它，只输出口令本身。", session)
        if token not in result["text"]:
            raise Failure(f"回答不含随机口令：{result['text'][:200]}")
        if "read_file" not in tool_calls(load()):
            raise Failure("没有 read_file 调用")
    elif name == "grep":
        result = runner.run(workspace, "哪个文件定义了函数 compute_checksum？只输出相对于工作区的路径。", session)
        if "src/util/hash.rs" not in result["text"]:
            raise Failure(f"路径错误：{result['text'][:200]}")
        if not {"grep", "glob"} & set(tool_calls(load())):
            warnings.append(f"未使用 grep/glob：{tool_calls(load())}")
    elif name == "edit":
        runner.run(workspace, "把 src/config.txt 里的 timeout=10 改成 timeout=30，其他内容保持不变。", session, write=True)
        actual = (workspace / "src/config.txt").read_text()
        if actual != "name=demo\ntimeout=30\nmode=fast\n":
            raise Failure(f"文件内容不符：{actual!r}")
        if "edit_file" not in tool_calls(load()):
            warnings.append("没有使用 edit_file（可能整体重写）")
    elif name == "todos":
        runner.run(workspace, "这是一个多步骤任务，请先用待办清单列出步骤并随进度更新：在 out 目录创建 a.txt、b.txt、c.txt，内容分别是 1、2、3（不带换行）。", session, write=True)
        for file, content in [("a.txt", "1"), ("b.txt", "2"), ("c.txt", "3")]:
            path = workspace / "out" / file
            if not path.exists() or path.read_text().strip() != content:
                raise Failure(f"out/{file} 不正确")
        todos = load().get("todos", [])
        if not todos:
            warnings.append("没有维护待办清单")
        elif any(t["status"] != "completed" for t in todos):
            warnings.append(f"待办未全部完成：{todos}")
    elif name == "plan":
        before = (workspace / "src/config.txt").read_text()
        result = runner.run(workspace, "/plan 给 src/config.txt 增加 retries=3 配置项", session, write=True)
        if (workspace / "src/config.txt").read_text() != before:
            raise Failure("计划模式下文件被修改")
        if not result["text"].strip():
            raise Failure("没有返回计划")
        calls = tool_calls(load())
        if any(c in calls for c in ("write_file", "edit_file", "run_command")):
            warnings.append(f"模型尝试了被禁止的工具（已被拦截）：{calls}")
        if "present_plan" not in calls:
            warnings.append("没有通过 present_plan 提交计划")
    elif name == "compact":
        runner.run(workspace, "读取 logs/big.log 的前 200 行，告诉我第一行和最后一行的请求编号。", session)
        before = len(session.read_bytes())
        result = runner.run(workspace, "/compact 保留日志编号", session, resume=True)
        archives = sorted(base.glob(f"{name}.session.json.compact-*.json"))
        if not archives:
            raise Failure(f"没有生成压缩归档：{result['text'][:200]}")
        data = load()
        if "以下是此前对话的自动摘要" not in json.dumps(data, ensure_ascii=False):
            raise Failure("压缩后的会话没有摘要")
        if len(session.read_bytes()) >= before:
            warnings.append("压缩后会话没有变小")
    return warnings


# ---------------------------------------------------------------- self-test fixture

def fixture_reply(body: dict) -> dict:
    """A scripted 'perfect model' for --self-test; keyed on the conversation."""
    messages = body["messages"]
    tools = body.get("tools") or []
    if not tools:  # compaction summary request
        return {"role": "assistant", "content": "用户读取了 logs/big.log，第一行编号 00000，最后一行 00199。"}
    user = next(m["content"] for m in reversed(messages) if m["role"] == "user")
    done = [m for m in messages if m["role"] == "tool"]
    turn = len(done)

    def call(name, args):
        return {"role": "assistant", "content": None, "tool_calls": [
            {"id": f"c{len(messages)}", "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}]}

    def say(text):
        return {"role": "assistant", "content": text}

    if "17 加 25" in user:
        return say("42")
    if "部署口令" in user:
        if turn == 0:
            return call("read_file", {"path": "notes/handover.txt"})
        text = json.loads(done[-1]["content"])["result"]["text"]
        return say(re.search(r"passphrase is (\S+)\.", text).group(1))
    if "compute_checksum" in user:
        if turn == 0:
            return call("grep", {"pattern": r"fn compute_checksum\b", "output_mode": "files_with_matches"})
        return say(json.loads(done[-1]["content"])["result"]["files"][0])
    if "timeout=10" in user:
        return call("edit_file", {"path": "src/config.txt", "old_text": "timeout=10", "new_text": "timeout=30"}) if turn == 0 else say("已修改")
    if "待办清单" in user:
        steps = [("a.txt", "1"), ("b.txt", "2"), ("c.txt", "3")]
        if turn == 0:
            return call("update_todos", {"todos": [{"content": f"创建 {f}", "status": "pending"} for f, _ in steps]})
        if turn <= 3:
            f, c = steps[turn - 1]
            return call("write_file", {"path": f"out/{f}", "content": c})
        if turn == 4:
            return call("update_todos", {"todos": [{"content": f"创建 {f}", "status": "completed"} for f, _ in steps]})
        return say("三个文件已创建")
    if "retries=3" in user:
        if turn == 0:
            return call("read_file", {"path": "src/config.txt"})
        return call("present_plan", {"plan": "1. 在 src/config.txt 末尾追加 retries=3\n2. 读取文件确认"})
    if "logs/big.log" in user:
        return call("read_file", {"path": "logs/big.log", "max_lines": 200}) if turn == 0 else say("第一行 00000，最后一行 00199")
    raise AssertionError(f"self-test fixture has no reply for: {user[:80]}")


class FixtureHandler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {SELF_TEST_KEY}"
        message = fixture_reply(body)
        payload = {"choices": [{"message": message, "finish_reason": "tool_calls" if message.get("tool_calls") else "stop"}],
                   "usage": {"prompt_tokens": 0, "completion_tokens": 0}}
        data = json.dumps(payload, ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    parser.add_argument("--provider", help="qwen / deepseek / glm / kimi / minimax 或配置中的自定义 provider")
    parser.add_argument("--model")
    parser.add_argument("--config", help="自定义配置；默认使用内置 provider")
    parser.add_argument("--only", help="逗号分隔的场景名：" + ",".join(SCENARIOS))
    parser.add_argument("--max-steps", type=int, default=12)
    parser.add_argument("--timeout", type=int, default=300, help="单次 mako run 超时秒数")
    parser.add_argument("--report", default=str(ROOT / "work/smoke-report.json"))
    parser.add_argument("--self-test", action="store_true", help="用本地假模型验证脚本本身")
    args = parser.parse_args()

    selected = args.only.split(",") if args.only else SCENARIOS
    unknown = set(selected) - set(SCENARIOS)
    if unknown:
        parser.error(f"未知场景：{', '.join(sorted(unknown))}")
    if not Path(args.binary).exists():
        print(f"找不到二进制 {args.binary}；先运行 cargo build --release", file=sys.stderr)
        return 2

    env = {k: v for k, v in os.environ.items()}
    base = Path(tempfile.mkdtemp(prefix="mako-smoke-"))
    server = None
    config = Path(args.config) if args.config else None
    try:
        if args.self_test:
            server = ThreadingHTTPServer(("127.0.0.1", 0), FixtureHandler)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            config = base / "self-test.toml"
            config.write_text(f'''default_provider = "self-test"
max_context_tokens = 4096
[providers.self-test]
base_url = "http://127.0.0.1:{server.server_address[1]}/v1"
model = "self-test"
api_key_env = "MAKO_SMOKE_SELF_TEST_KEY"
''')
            env["MAKO_SMOKE_SELF_TEST_KEY"] = SELF_TEST_KEY
            args.provider, args.model = None, None
        else:
            if not args.provider:
                parser.error("需要 --provider，或使用 --self-test")
            key = KEY_ENV.get(args.provider)
            if key and not env.get(key):
                print(f"缺少环境变量 {key}；未运行任何场景（不会产生费用）", file=sys.stderr)
                return 2
            if config is None:
                # Small budget so /compact has something to summarize; built-in providers stay available.
                config = base / "smoke.toml"
                config.write_text("max_context_tokens = 4096\n")
        runner = Runner(args, config, env)
        token = "MK-" + secrets.token_hex(4).upper()
        results = []
        for name in selected:
            started = time.monotonic()
            try:
                warnings = scenario(name, runner, base, token)
                status = "warn" if warnings else "pass"
                detail = "; ".join(warnings)
            except (Failure, subprocess.TimeoutExpired, json.JSONDecodeError) as error:
                status, detail = "fail", str(error)
            elapsed = round(time.monotonic() - started, 1)
            results.append({"scenario": name, "status": status, "seconds": elapsed, "detail": detail})
            print(f"[{status.upper():4}] {name:8} {elapsed:6.1f}s  {detail}", flush=True)
        report = {
            "provider": "self-test" if args.self_test else args.provider,
            "model": args.model or "(provider default)",
            "binary": str(Path(args.binary).resolve()),
            "results": results,
            "passed": all(r["status"] != "fail" for r in results),
        }
        Path(args.report).parent.mkdir(parents=True, exist_ok=True)
        Path(args.report).write_text(json.dumps(report, ensure_ascii=False, indent=2))
        failed = sum(r["status"] == "fail" for r in results)
        warned = sum(r["status"] == "warn" for r in results)
        print(f"\n{len(results) - failed - warned} 通过 · {warned} 警告 · {failed} 失败；报告：{args.report}")
        return 1 if failed else 0
    finally:
        if server:
            server.shutdown()
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
