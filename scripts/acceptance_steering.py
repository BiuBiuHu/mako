#!/usr/bin/env python3
"""Real PTY acceptance for mid-run steering; local model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_steering.py --binary dist/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/steering-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-steering-key"
RELEASE = threading.Event()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        messages = body["messages"]
        last = messages[-1]
        call = harness.call
        if len(REQUESTS) == 1:
            # Hold the first model call open so the user can type while it runs.
            assert RELEASE.wait(20), "test never released the model"
            message = {"role": "assistant", "content": None,
                       "tool_calls": [call("look", "list_files", {"path": "."})]}
        elif len(REQUESTS) == 2:
            assert messages[-2]["role"] == "tool", messages[-2]
            assert last["role"] == "user" and last["content"].endswith("STEER_MARKER 也看看 README"), last
            message = {"role": "assistant", "content": "COMPLETE_WITH_STEER"}
        else:
            raise AssertionError(f"unexpected request {len(REQUESTS)}")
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
    config.write_text(f'''default_provider = "steering-fixture"
[providers.steering-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "steering-fixture"
api_key_env = "MAKO_STEERING_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    session = workspace / "steering.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_STEERING_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("original-task")
        terminal.wait(lambda: "插话 · Enter 发送" in terminal.text and len(REQUESTS) == 1)
        terminal.wait(lambda: "正在生成回复或文件内容" in terminal.text)
        # The model is blocked and has emitted nothing: repaint the animation locally.
        frames = set()
        for _ in range(4):
            row = next(row for row in terminal.rows if "Ctrl+C 取消" in row)
            frames.add(row[0])
            terminal.pump(.15)
        assert len(frames) > 1, "busy animation did not advance while waiting for the model"
        terminal.snapshot("01-running")
        submit("STEER_MARKER 也看看 README")
        terminal.pump(.5)
        # The draft was sent (editor cleared), not kept as a pending draft.
        assert "STEER_MARKER" not in terminal.text, "steer stayed in the editor"
        assert len(REQUESTS) == 1, "steering must not start a new request on its own"
        RELEASE.set()
        terminal.wait(lambda: "COMPLETE_WITH_STEER" in terminal.text and "┌ 任务" in terminal.text)
        assert "正在生成回复或文件内容" not in terminal.text
        assert "Ctrl+C 取消" not in terminal.text
        assert "你（插话）" in terminal.text and "STEER_MARKER" in terminal.text
        terminal.snapshot("02-delivered")
        saved = json.loads(session.read_text())
        roles = [m["role"] for m in saved["messages"]]
        assert roles[-3:] == ["tool", "user", "assistant"], roles
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "requests": len(REQUESTS), "checks": ["busy animation without model events", "busy indicator removed on completion",
            "Enter while running steers", "editor title", "no extra request",
            "delivered after tool results", "transcript shows steer", "session order tool→user→assistant"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: steering PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        RELEASE.set()
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_STEERING_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
