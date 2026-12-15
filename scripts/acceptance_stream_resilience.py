#!/usr/bin/env python3
"""Real PTY acceptance for the 2026-12-15 macOS preview issues
(docs/triage/2026-12-15-macos-preview, design in docs/stream-resilience).

A loopback server sends Qwen's real wire format (`"content":""` beside every
`reasoning_content` chunk). Each scenario is a fresh `mako tui` process:

  abort   M-01. The first reply streams ~2k characters of reasoning, then the
          connection is reset (RST, like macOS "connection abort, os error 53").
          New: the TUI says it retries automatically and the retried reply
          arrives; nothing of the broken reply is executed.
          Old: "读取模型流失败" and the run stops.
  goal    M-01. /goal, and every request is reset until the retries run out:
          the run fails once, with one message whose hint is /goal resume. Then
          /retry resumes the *goal* and it completes.
          Old: two error messages with conflicting hints (/retry and /goal resume).
  cap     M-03. 80k characters of reasoning, then 18 s of silence, then the
          answer. New: the title says the preview reached its cap, the newest
          reasoning is still visible, and the activity line says how long no
          model data has arrived. Old: the count freezes at 64.0k.
  jitter  M-02. Long CJK/ASCII reasoning lines in a 60-column terminal. The
          live reasoning block's height is sampled every 50 ms while it streams.
          New: one height. Old: the height jumps as long lines scroll out.

Run: /path/to/venv/bin/python scripts/acceptance_stream_resilience.py --binary target/release/mako
     add --expect-bug with an old binary to show each scenario fails there.
"""
import argparse
import fcntl
import json
import os
import socket
import struct
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import pyte

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/stream-resilience-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
KEY = "fixture-qwen-key"
STATE = {"mode": None, "resets_left": 0}
REQUESTS = []


def chunk(delta, finish=None):
    return {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 1765780000,
            "model": "qwen4-max", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}


def sse(event):
    return f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode()


def reasoning(text, size=40):
    # Qwen sends an empty answer fragment with every reasoning chunk.
    return [chunk({"content": "", "reasoning_content": text[i:i + size]}) for i in range(0, len(text), size)]


def answer(text):
    return [chunk({"content": text}), chunk({"content": ""}, "stop")]


def goal_call(status, summary):
    return [chunk({"content": None, "tool_calls": [{"index": 0, "id": f"g{len(REQUESTS)}", "type": "function",
             "function": {"name": "update_goal",
                          "arguments": json.dumps({"status": status, "summary": summary}, ensure_ascii=False)}}]}),
            chunk({"content": None}, "tool_calls")]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def finish(self):
        try:
            super().finish()
        except (OSError, ValueError):
            pass  # the socket was reset on purpose

    def head(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

    def send(self, events, delay=0.0, done=True):
        for event in events:
            self.wfile.write(sse(event))
            if delay:
                self.wfile.flush()
                time.sleep(delay)
        if done:
            self.wfile.write(sse({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "qwen4-max",
                                  "choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 10,
                                                           "total_tokens": 110}}))
            self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()

    def reset(self):
        self.wfile.flush()
        time.sleep(0.2)
        self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        self.connection.close()
        self.close_connection = True

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        mode = STATE["mode"]
        self.head()
        if STATE["resets_left"] > 0:
            STATE["resets_left"] -= 1
            self.send(reasoning("先读一下项目结构，再决定改哪里。" * 120), done=False)
            return self.reset()
        if mode == "abort":
            return self.send(reasoning("连接恢复后重新思考。") + answer(f"RETRY_OK 第 {len(REQUESTS)} 次请求"))
        if mode == "goal":
            last = body["messages"][-1]
            if last["role"] == "tool":
                return self.send(answer("GOAL_DONE 目标已经完成"))
            return self.send(reasoning("可以收尾了。") + goal_call("complete", "整理完成"))
        if mode == "cap":
            text = "".join(f"第{i:04d}段推理，检查配置与测试。\n" for i in range(5000))  # ~85k chars
            self.send(reasoning(text, 400) + reasoning("TAIL_MARK 最后的推理就在这里\n"), done=False)
            time.sleep(18)
            return self.send(answer("CAP_DONE 回答完成"))
        if mode == "jitter":
            lines = []
            for i in range(60):
                if i % 4 == 0:
                    lines.append(f"长行{i} " + "中文与 English 混排的长推理内容，" * 5)
                else:
                    lines.append(f"short {i}")
            self.send(reasoning("\n".join(lines) + "\n", 25), delay=0.03, done=False)
            return self.send(answer("JITTER_DONE"))
        raise AssertionError(mode)


class Terminal(harness.Terminal):
    def __init__(self, command, columns=130, lines=32):
        super().__init__(command)
        if columns != 130 or lines != 32:
            fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", lines, columns, 0, 0))
            self.screen = pyte.Screen(columns, lines)
            self.stream = pyte.Stream(self.screen)
            os.kill(self.process.pid, 28)  # SIGWINCH


def launch(binary, config, name, columns=130):
    workspace = OUT / f"workspace-{name}-{harness.RUN}"
    workspace.mkdir()
    command = [str(Path(binary).resolve()), "--config", str(config), "tui", "--allow-write",
               "--workspace", str(workspace), "--session", str(workspace / "s.session.json")]
    terminal = Terminal(command, columns=columns)
    terminal.wait(lambda: "Enter 发送" in terminal.text or "Enter" in terminal.text, 15)
    return terminal


def ask(terminal, text, done, seconds=30):
    terminal.paste(text)
    terminal.send(b"\r")
    terminal.wait(done, seconds)


def scenario(binary, config, name, expect_bug):
    STATE["mode"] = name
    STATE["resets_left"] = {"abort": 1, "goal": 3}.get(name, 0)
    REQUESTS.clear()
    label = f"{name}-{'old' if expect_bug else 'new'}"
    terminal = launch(binary, config, name, columns=60 if name == "jitter" else 130)
    try:
        if name == "abort":
            ask(terminal, "看看项目", lambda: "RETRY_OK" in terminal.text or "错误" in terminal.text, 30)
            terminal.snapshot(label)
            if expect_bug:
                assert "读取模型流失败" in terminal.text and "RETRY_OK" not in terminal.text, terminal.text
                return f"abort: old binary stops with 读取模型流失败 after {len(REQUESTS)} request"
            assert "自动重试" in terminal.text and "RETRY_OK 第 2 次请求" in terminal.text, terminal.text
            assert "不会重复操作" in terminal.text
            return "abort: reset mid-reasoning, TUI showed the automatic retry, retried reply arrived (2 requests)"
        if name == "goal":
            ask(terminal, "/goal 整理项目", lambda: "目标已暂停" in terminal.text, 40)
            time.sleep(0.5)
            terminal.pump(0.5)
            terminal.snapshot(f"{label}-failed")
            text = terminal.text
            if expect_bug:
                assert "输入 /retry 从当前状态继续" in text and "/goal resume" in text, text
                return f"goal: old binary shows both '/retry' and '/goal resume' hints after {len(REQUESTS)} request(s)"
            # One failure message (no separate "错误：…/retry" block) whose hint resumes the goal.
            assert "错误：" not in text and "输入 /retry 从当前状态继续" not in text, text
            assert "/goal resume（或 /retry）继续目标" in text and "第 2/2 次" in text, text
            assert len(REQUESTS) == 3, len(REQUESTS)
            ask(terminal, "/retry", lambda: "GOAL_DONE" in terminal.text, 30)
            terminal.pump(0.5)
            terminal.snapshot(f"{label}-resumed")
            assert "目标已完成" in terminal.text, terminal.text
            return "goal: 3 resets -> one paused message pointing to /goal resume; /retry resumed the goal to completion"
        if name == "cap":
            ask(terminal, "长时间思考", lambda: "TAIL_MARK" in terminal.text or "64.0k" in terminal.text, 30)
            time.sleep(1)
            if expect_bug:
                terminal.pump(16)
            else:
                terminal.wait(lambda: "未收到模型数据" in terminal.text, 20)
            terminal.snapshot(f"{label}-silent")
            text = terminal.text
            if expect_bug:
                assert "64.0k" in text and "TAIL_MARK" not in text and "未收到模型数据" not in text, text
                terminal.wait(lambda: "CAP_DONE" in terminal.text, 15)
                return "cap: old binary freezes at 64.0k with no sign whether data still arrives"
            assert "思考预览已达上限" in text and "TAIL_MARK" in text, text
            assert "未收到模型数据" in text, text
            terminal.wait(lambda: "CAP_DONE" in terminal.text, 15)
            return "cap: past 64k the tail kept moving (TAIL_MARK visible), title marked the cap, silence reported"
        if name == "jitter":
            terminal.paste("思考很长的问题")
            terminal.send(b"\r")
            heights = []
            end = time.monotonic() + 30
            while "JITTER_DONE" not in terminal.text and time.monotonic() < end:
                terminal.pump(0.05)
                rows = terminal.rows
                title = [i for i, r in enumerate(rows) if "思考中" in r]
                activity = [i for i, r in enumerate(rows) if "正在思考 ·" in r]
                if title and activity:
                    heights.append(activity[0] - title[-1])
            terminal.snapshot(label)
            steady = heights[len(heights) // 4:]  # after the first lines
            distinct = sorted(set(steady))
            if expect_bug:
                assert len(distinct) > 1, distinct
                return f"jitter: old binary's live block height varied over {distinct} rows ({len(heights)} samples)"
            assert len(distinct) == 1 and len(heights) > 20, (distinct, len(heights))
            return f"jitter: live block height stayed {distinct[0]} rows over {len(steady)} samples at 60 columns"
        raise AssertionError(name)
    finally:
        terminal.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    parser.add_argument("--expect-bug", action="store_true", help="assert the old binary's failures")
    parser.add_argument("--only", choices=["abort", "goal", "cap", "jitter"])
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "qwen-fixture"
[providers.qwen-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "qwen4-max"
api_key_env = "MAKO_QWEN_FIXTURE_KEY"
''')
    os.environ["MAKO_QWEN_FIXTURE_KEY"] = KEY
    results = []
    try:
        for name in [args.only] if args.only else ["abort", "goal", "cap", "jitter"]:
            started = time.monotonic()
            results.append(scenario(args.binary, config, name, args.expect_bug))
            print(f"PASS {results[-1]} ({time.monotonic() - started:.1f}s)", flush=True)
    finally:
        server.shutdown()
        os.environ.pop("MAKO_QWEN_FIXTURE_KEY", None)
    label = "old" if args.expect_bug else "new"
    (OUT / f"result-{label}.json").write_text(json.dumps({"result": "PASS", "binary": label, "checks": results},
                                                         ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
