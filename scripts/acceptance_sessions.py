#!/usr/bin/env python3
"""Session boundaries, overwrite review and undo in a real terminal with a loopback model."""
import argparse
from http.server import BaseHTTPRequestHandler
import json
import os
from pathlib import Path
import tempfile
import threading
import acceptance_tui as h


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        if body["messages"][-1]["role"] == "user":
            calls = [h.call("cmd-" + prompt, "run_command", {"command": "printf PREVIOUS_OUTPUT"})]
            if prompt == "first":
                calls.append(h.call("write", "write_file", {"path": "old.txt", "content": "NEW_CONTENT\n"}))
            msg = dict(role="assistant", content=None, tool_calls=calls)
        else:
            msg = dict(role="assistant", content="DONE_" + prompt)
        data = json.dumps(h.completion(msg)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def check(binary, directory, port):
    config = directory / "test.toml"
    config.write_text(f'''default_provider="probe"
[providers.probe]
base_url="http://127.0.0.1:{port}/v1"
model="probe"
api_key_env="MAKO_LOCAL_FIXTURE"
''')
    os.environ["MAKO_LOCAL_FIXTURE"] = "local"
    old = directory / "old.txt"
    old.write_text("OLD_CONTENT\n")
    t = h.Terminal([str(binary.resolve()), "--config", str(config), "tui", "--workspace", str(directory)])

    def submit(text):
        t.paste(text)
        t.send(b"\r")

    def see(marker):
        t.wait(lambda: marker in t.text)

    try:
        see("Enter 发送")
        submit("first")
        see("工具：run_command")
        t.send(b"2\r")
        see("工具：write_file")
        see("-OLD_CONTENT")
        see("+NEW_CONTENT")
        assert old.read_text() == "OLD_CONTENT\n"
        t.send(b"2\r")
        see("DONE_first")
        submit("/undo")
        see("按 Y 确认")
        t.send(b"\x1b")
        assert old.read_text() == "NEW_CONTENT\n"
        submit("/undo")
        see("按 Y 确认")
        t.send(b"y")
        see("已撤销")
        assert old.read_text() == "OLD_CONTENT\n"
        # Type immediately after Enter, without waiting for a redraw or pressing Esc.
        t.send(b"/new\rnext-draft")
        see("已创建新会话")
        see("Enter 发送")
        assert "详情 · Esc 关闭" not in t.text and t.text.count("已创建新会话") == 1
        assert "next-draft" in "\n".join(t.rows[-7:])
        t.snapshot("new-session-ready")
        t.send(b"\x15")
        t.send(b"\x1b[15~")
        see("详情")
        assert "PREVIOUS_OUTPUT" not in t.text
        t.send(b"\x1b")
        submit("/permissions")
        see("Shell：false")
        see("写入：false")
        t.send(b"\x1b")
        submit("second")
        see("工具：run_command")
        t.send(b"\x1b")
        see("DONE_second")
        submit("/resume")
        see("恢复会话")
        see("first")
        t.send(b"\x1b")
        see("DONE_second")
        submit("/resume")
        see("恢复会话")
        t.send(b"\r")
        see("已恢复会话")
        see("DONE_first")
        assert "DONE_second" not in t.text
        t.send(b"\x1b[15~")
        see("PREVIOUS_OUTPUT")
        t.send(b"\x1b")
        submit("/permissions")
        see("Shell：false")
        t.send(b"\x1b")
        t.quit()
    finally:
        t.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    h.OUT = h.ROOT / "work/session-acceptance"
    h.OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp, h.Server(("127.0.0.1", 0), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(parser.parse_args().binary, Path(tmp), server.server_port)
        finally:
            server.shutdown()
    print("PASS overwrite diff, undo cancel/confirm, new grants, F5, resume cancel/restore")
