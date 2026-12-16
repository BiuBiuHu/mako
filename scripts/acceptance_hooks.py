#!/usr/bin/env python3
"""Real PTY acceptance for lifecycle hooks: user + project hooks, /hooks, /hooks trust.

A local model fixture plays the agent; hooks are small shell scripts. No paid API.
Run: work/qa-venv/bin/python scripts/acceptance_hooks.py --binary target/release/mako
Design: docs/hooks/04-engineering/technical-design.md
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/hooks-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-hooks-key"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        last = body["messages"][-1]
        REQUESTS.append(last)
        call = harness.call
        if last["role"] == "user" and "hook_feedback" in (last["content"] or ""):
            # The Stop hook sent the agent back once.
            assert "先确认测试通过" in last["content"], last
            message = {"role": "assistant", "content": "HOOKS_DONE 测试已确认"}
        elif last["role"] == "user":
            # UserPromptSubmit stdout and SessionStart context reach the model.
            assert "<hook_context>" in last["content"] and "BRANCH=fixture" in last["content"], last
            assert "SESSION=startup" in last["content"], last
            message = {"role": "assistant", "content": None, "tool_calls": [
                call("r1", "run_command", {"command": "rm -rf build"})]}
        elif last["tool_call_id"] == "r1":
            result = json.loads(last["content"])
            assert result.get("blocked_by_hook") is True and "禁止 rm" in result["error"], result
            message = {"role": "assistant", "content": None, "tool_calls": [
                call("l1", "list_files", {"path": "."})]}
        else:
            assert last["tool_call_id"] == "l1", last
            assert json.loads(last["content"])["ok"] is True
            message = {"role": "assistant", "content": "FIRST_DONE"}
        data = json.dumps(harness.completion(message), ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def script(path, body):
    path.write_text("#!/bin/sh\n" + body + "\n")
    return f"sh {json.dumps(str(path))[1:-1]}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    hooks_dir = OUT / f"hooks-{harness.RUN}"
    hooks_dir.mkdir()
    prompt = script(hooks_dir / "prompt.sh", "cat >/dev/null; echo BRANCH=fixture")
    start = script(hooks_dir / "start.sh", "grep -o '\"source\":\"[a-z]*\"' | sed 's/.*:\"\\(.*\\)\"/SESSION=\\1/'")
    pre = script(hooks_dir / "pre.sh", "if grep -q 'rm -rf'; then echo '禁止 rm：请改用 git clean' >&2; exit 2; fi")
    stop = script(hooks_dir / "stop.sh",
                  "if grep -q '\"stop_hook_active\":false'; then echo '{\"decision\":\"block\",\"reason\":\"先确认测试通过\"}'; fi")
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "hooks-fixture"
[providers.hooks-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "hooks-fixture"
api_key_env = "MAKO_HOOKS_FIXTURE_KEY"
streaming = false

[[hooks.SessionStart]]
hooks = [{{ type = "command", command = {json.dumps(start)} }}]

[[hooks.UserPromptSubmit]]
hooks = [{{ type = "command", command = {json.dumps(prompt)} }}]

[[hooks.PreToolUse]]
matcher = "Bash"
hooks = [{{ type = "command", command = {json.dumps(pre)}, timeout = 10 }}]

[[hooks.Stop]]
hooks = [{{ type = "command", command = {json.dumps(stop)} }}]
''')
    (workspace / ".mako").mkdir()
    (workspace / ".mako/settings.json").write_text(json.dumps({"hooks": {"PostToolUse": [
        {"matcher": "LS", "hooks": [{"type": "command", "command": 'cat >> "$MAKO_PROJECT_DIR/post.log"'}]}]}}))
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(workspace / "hooks.session.json")]
    os.environ["MAKO_HOOKS_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.wait(lambda: "发现项目 hooks" in terminal.text)
        terminal.snapshot("01-started")
        submit("/hooks")
        terminal.wait(lambda: "## PreToolUse" in terminal.text and "未信任" in terminal.text)
        terminal.snapshot("02-status")
        terminal.send(b"\x1b")
        submit("/hooks trust")
        terminal.wait(lambda: "已启用 1 个项目 hooks" in terminal.text)
        terminal.snapshot("03-trusted")
        terminal.send(b"\x1b")
        submit("清理构建目录")
        terminal.wait(lambda: "HOOKS_DONE" in terminal.text, seconds=30)
        terminal.wait(lambda: "Hook · Stop" in terminal.text)
        terminal.snapshot("04-done")
        assert len(REQUESTS) == 4, REQUESTS
        assert "权限审批" not in terminal.text, "a blocked call must not ask for approval"
        post = [json.loads(line) for line in (workspace / "post.log").read_text().splitlines()]
        assert post[0]["hook_event_name"] == "PostToolUse" and post[0]["tool_name"] == "list_files", post
        assert not (workspace / "build").exists()
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback model + shell hooks",
            "requests": len(REQUESTS), "checks": [
                "untrusted project hooks announced at startup", "/hooks lists events, matchers, trust state",
                "/hooks trust enables project hooks", "SessionStart + UserPromptSubmit stdout reach the model",
                "PreToolUse exit 2 blocks run_command before approval (Bash alias)",
                "trusted project PostToolUse (LS alias) receives stdin JSON",
                "Stop hook sends the agent back once, notice shown"]}, ensure_ascii=False, indent=2))
        print(f"PASS: hooks PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_HOOKS_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
