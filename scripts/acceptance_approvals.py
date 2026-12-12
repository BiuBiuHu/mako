#!/usr/bin/env python3
"""Actual PTY permission approval acceptance; local model fixture, no paid API/keychain writes.
Run: work/qa-venv/bin/python scripts/acceptance_approvals.py --binary dist/mako
"""
import argparse
import json
import os
from pathlib import Path
import threading
from http.server import BaseHTTPRequestHandler
import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/approval-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
HTML = "<!doctype html>\n<html><body>\n" + "\n".join(f"<p>REVIEW_LINE_{i:03}</p>" for i in range(85)) + "\n<h1>APPROVAL_END_MARKER</h1>\n</body></html>"
KEY = "fixture-approval-key"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        user = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        REQUESTS.append(body)
        assert {"write_file", "edit_file", "run_command"} <= {t["function"]["name"] for t in body["tools"]}
        call = harness.call
        if body["messages"][-1]["role"] == "user":
            operations = {
                "approval-flow": [call("write-once", "write_file", {"path": "index.html", "content": HTML}),
                                  call("edit-session", "edit_file", {"path": "index.html", "old_text": "APPROVAL_END_MARKER", "new_text": "SESSION_EDIT_APPROVED"}),
                                  call("session-write", "write_file", {"path": "session.txt", "content": "same capability approved"}),
                                  call("shell-denied", "run_command", {"command": "printf unexpected > forbidden.txt"})],
                "cancel-flow": [call("cancel-wait", "run_command", {"command": "printf unexpected > cancelled.txt"}),
                                call("cancel-pair", "run_command", {"command": "printf unexpected > cancelled-next.txt"})],
                "continue-flow": [call("write-still-granted", "write_file", {"path": "continued.txt", "content": "yes"}),
                                  call("shell-once", "run_command", {"command": "printf approved > granted.txt"}),
                                  call("shell-not-granted", "run_command", {"command": "printf unexpected > second-shell.txt"})],
                "quit-flow": [call("quit-wait", "run_command", {"command": "printf unexpected > quit.txt"})],
                "restart-flow": [call("restart-write", "write_file", {"path": "restart.txt", "content": "must be denied by default"})],
            }
            message = {"role": "assistant", "content": None, "tool_calls": operations[user]}
        else:
            tools = [json.loads(m["content"]) for m in body["messages"] if m["role"] == "tool"]
            if user == "approval-flow":
                assert all(t["ok"] for t in tools[-4:-1]) and tools[-1]["denied"]
            elif user == "continue-flow":
                assert tools[-3]["ok"] and tools[-2]["ok"] and tools[-1]["denied"]
            elif user == "restart-flow":
                assert tools[-1]["denied"]
            message = {"role": "assistant", "content": f"COMPLETE_{user}"}
        data = json.dumps(harness.completion(message)).encode()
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
    config.write_text(f'''default_provider = "approval-fixture"
[providers.approval-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "approval-fixture"
api_key_env = "HAN_APPROVAL_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    session = workspace / "acceptance.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui", "--workspace", str(workspace), "--session", str(session)]
    os.environ["HAN_APPROVAL_FIXTURE_KEY"] = KEY
    terminal = None
    def ask(tool):
        terminal.wait(lambda: "权限审批" in terminal.text and f"工具：{tool}" in terminal.text)
    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")
    def forbidden():
        for name in ["forbidden.txt", "cancelled.txt", "cancelled-next.txt", "second-shell.txt", "quit.txt", "restart.txt"]:
            assert not (workspace / name).exists(), name
    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("approval-flow")
        ask("write_file")
        assert not (workspace / "index.html").exists()
        assert "▶ 1 仅本次允许" in terminal.text  # Default: allow once, never a session grant.
        assert "index.html" in terminal.text
        terminal.snapshot("01-write-review")
        before = terminal.text
        terminal.send(b"\x1b[6~")
        assert terminal.text != before
        for _ in range(40):
            terminal.send(b"\x1b[<65;8;12M")
        terminal.snapshot("02-review-bottom")
        assert "APPROVAL_END_MARKER" in terminal.text
        terminal.send(b"1")
        assert not (workspace / "index.html").exists()  # Selection alone cannot authorize.
        terminal.send(b"\r")
        ask("edit_file")
        assert (workspace / "index.html").read_text() == HTML
        terminal.snapshot("03-edit-session")
        terminal.send(b"2\r")
        ask("run_command")
        assert (workspace / "session.txt").exists()  # Third write needed no extra popup.
        assert "printf unexpected > forbidden.txt" in terminal.text
        assert "当前用户完整权限" in terminal.text
        terminal.snapshot("04-shell-deny")
        terminal.send(b"3\r")
        terminal.wait(lambda: "COMPLETE_approval-flow" in terminal.text)
        forbidden()
        submit("cancel-flow")
        ask("run_command")
        terminal.send(b"\x03")
        terminal.wait(lambda: "权限审批" not in terminal.text and "任务已取消" in terminal.text)
        forbidden()
        saved = json.loads(session.read_text())
        cancelled = [json.loads(m["content"]) for m in saved["messages"] if m["role"] == "tool"][-2:]
        assert all(t["cancelled"] for t in cancelled)
        terminal.snapshot("05-cancelled")
        submit("continue-flow")
        ask("run_command")
        assert "printf approved > granted.txt" in terminal.text
        assert (workspace / "continued.txt").exists()
        terminal.send(b"1\r")
        terminal.wait(lambda: "printf unexpected > second-shell.txt" in terminal.text)
        assert (workspace / "granted.txt").read_text() == "approved"
        terminal.send(b"\x1b")
        terminal.wait(lambda: "COMPLETE_continue-flow" in terminal.text)
        forbidden()
        submit("quit-flow")
        ask("run_command")
        terminal.snapshot("06-quit-pending")
        terminal.quit()
        forbidden()
        # Same binary, same session, same config: process-local grants must reset.
        terminal = harness.Terminal(command + ["--resume"])
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("restart-flow")
        ask("write_file")
        assert "▶ 1 仅本次允许" in terminal.text  # Grants did not survive the restart.
        terminal.snapshot("07-restart-allow-once-default")
        terminal.send(b"\x1b")  # Esc denies.
        terminal.wait(lambda: "COMPLETE_restart-flow" in terminal.text)
        forbidden()
        terminal.snapshot("08-finished")
        terminal.quit()
        assert all(KEY not in (OUT / file).read_text(errors="replace") for file in ["01-write-review.txt", "08-finished.txt"])
        assert KEY not in session.read_text()
        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model", "binary": str(Path(args.binary).resolve()), "workspace": str(workspace), "requests": len(REQUESTS), "checks": ["gate before effects", "full details scrolling", "select then confirm", "allow once", "session grant", "capability separation", "deny", "cancel pending batch", "resume task", "shell once", "Esc deny", "quit pending", "terminal restoration", "restart clears grants", "default deny", "Cargo excluded from PATH"]}, ensure_ascii=False, indent=2))
        print(f"PASS: interactive approval PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("HAN_APPROVAL_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
