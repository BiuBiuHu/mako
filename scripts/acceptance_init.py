#!/usr/bin/env python3
"""Real PTY acceptance for /init; local model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_init.py --binary dist/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/init-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-init-key"
CONTENT = "# Fixture project\n\n- Test: `cargo test INIT_RELOADED_MARKER`\n"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        system = body["messages"][0]["content"]
        user = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        last = body["messages"][-1]
        call = harness.call
        if user.startswith("Task (/init)"):
            assert "Create AGENTS.md" in user and "Additional focus from the user: FOCUS_TEXT" in user, user
            if last["role"] == "user":
                message = {"role": "assistant", "content": None, "tool_calls": [
                    call("find", "glob", {"pattern": "Cargo.toml"})]}
            elif last["tool_call_id"] == "find":
                assert json.loads(last["content"])["result"]["files"] == ["Cargo.toml"]
                message = {"role": "assistant", "content": None, "tool_calls": [
                    call("write", "write_file", {"path": "AGENTS.md", "content": CONTENT})]}
            else:
                assert json.loads(last["content"])["ok"], last
                message = {"role": "assistant", "content": "INIT_SUMMARY 已生成 AGENTS.md"}
        else:
            assert user == "after-init", user
            # The generated instructions are live without /reload.
            assert "INIT_RELOADED_MARKER" in system, system
            message = {"role": "assistant", "content": "COMPLETE_AFTER_INIT"}
        data = json.dumps(harness.completion(message), ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "init-fixture"
[providers.init-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "init-fixture"
api_key_env = "MAKO_INIT_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "Cargo.toml").write_text("[package]\nname = \"fixture\"\n")
    session = workspace / "init.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_INIT_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("/init FOCUS_TEXT")
        terminal.wait(lambda: "权限审批" in terminal.text and "工具：write_file" in terminal.text)
        assert "AGENTS.md" in terminal.text
        assert not (workspace / "AGENTS.md").exists(), "write before approval"
        terminal.snapshot("01-approval")
        terminal.send(b"1\r")
        terminal.wait(lambda: "INIT_SUMMARY" in terminal.text and "已重新加载项目配置" in terminal.text)
        assert (workspace / "AGENTS.md").read_text() == CONTENT
        terminal.snapshot("02-written")
        submit("after-init")
        terminal.wait(lambda: "COMPLETE_AFTER_INIT" in terminal.text)
        submit("/project")
        terminal.wait(lambda: "AGENTS.md" in terminal.text and "详情" in terminal.text)
        terminal.snapshot("03-project")
        terminal.send(b"\x1b")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "requests": len(REQUESTS), "checks": ["/init prompt with focus", "write gated by approval",
            "file written after approval", "auto reload", "next turn sees instructions", "/project lists AGENTS.md"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: /init PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_INIT_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
