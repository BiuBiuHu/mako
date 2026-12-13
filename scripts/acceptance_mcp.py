#!/usr/bin/env python3
"""Real PTY acceptance for MCP: user + project servers, /mcp, /mcp trust, approvals.

Local model fixture and fake MCP servers (crates/mako-sdk/tests/fixtures/mcp_server.py);
no paid API. Run: work/qa-venv/bin/python scripts/acceptance_mcp.py --binary target/release/mako
"""
import argparse
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness
from acceptance_image_input import SHOT, data_url, images_of

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/mcp-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
FIXTURE = ROOT / "crates/mako-sdk/tests/fixtures/mcp_server.py"
REQUESTS = []
KEY = "fixture-mcp-key"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        tools = [t["function"]["name"] for t in body.get("tools", [])]
        REQUESTS.append({"tools": tools, "last": body["messages"][-1]})
        last = body["messages"][-1]
        user = next(m for m in reversed(body["messages"]) if m["role"] == "user")
        assert images_of(user) == [data_url(SHOT)] and "view_image" in tools
        call = harness.call
        if last["role"] == "user":
            # Both the user server and the now-trusted project server are offered.
            assert "mcp__fake__echo" in tools and "mcp__proj__echo" in tools, tools
            message = {"role": "assistant", "content": None, "tool_calls": [
                call("p1", "mcp__proj__echo", {"text": "PTY"})]}
        elif last["tool_call_id"] == "p1":
            assert json.loads(last["content"]) == {"ok": True, "result": "echo:PTY"}, last
            message = {"role": "assistant", "content": None, "tool_calls": [
                call("f1", "mcp__fake__echo", {"text": "SESSION"})]}
        else:
            assert json.loads(last["content"]) == {"ok": True, "result": "echo:SESSION"}, last
            message = {"role": "assistant", "content": "MCP_DONE echo:PTY echo:SESSION"}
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
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    user_log, project_log = workspace.parent / f"user-{harness.RUN}.jsonl", workspace.parent / f"proj-{harness.RUN}.jsonl"
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "mcp-fixture"
[providers.mcp-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "mcp-fixture"
vision_models = ["mcp-fixture"]
api_key_env = "MAKO_MCP_FIXTURE_KEY"

[mcp_servers.fake]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(FIXTURE))}, "stdio", "modern", {json.dumps(str(user_log))}]
''')
    (workspace / ".mcp.json").write_text(json.dumps({"mcpServers": {"proj": {
        "command": sys.executable, "args": [str(FIXTURE), "stdio", "legacy-error", str(project_log)]}}}))
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(workspace / "mcp.session.json")]
    os.environ["MAKO_MCP_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.wait(lambda: "MCP 已就绪" in terminal.text or "发现项目 MCP 服务器" in terminal.text)
        terminal.snapshot("01-started")
        assert not project_log.exists(), "untrusted project server was started"
        submit("/mcp")
        terminal.wait(lambda: "## fake" in terminal.text and "已连接" in terminal.text and "未信任" in terminal.text)
        terminal.snapshot("02-status")
        terminal.send(b"\x1b")
        submit("/mcp trust")
        terminal.wait(lambda: "已信任并开始连接：proj" in terminal.text)
        terminal.snapshot("03-trusted")
        terminal.send(b"\x1b")
        (workspace / "shot.png").write_bytes(SHOT)
        submit("/image shot.png")
        terminal.wait(lambda: "[1] shot.png" in terminal.text)
        submit("call both servers")
        terminal.wait(lambda: "权限审批" in terminal.text and "mcp__proj__echo" in terminal.text)
        assert "MCP 外部工具" in terminal.text
        terminal.snapshot("04-approval")
        terminal.send(b"2\r")  # allow MCP for this session
        terminal.wait(lambda: "MCP_DONE" in terminal.text, seconds=30)
        terminal.snapshot("05-done")
        assert len(REQUESTS) == 3, REQUESTS
        legacy = [json.loads(line) for line in project_log.read_text().splitlines()]
        assert any(m.get("method") == "initialize" for m in legacy), "project server used the legacy handshake"
        submit("/new")
        terminal.wait(lambda: "已创建新会话" in terminal.text)
        submit("/mcp")
        terminal.wait(lambda: "## fake" in terminal.text and "已连接" in terminal.text and "未信任" in terminal.text)
        terminal.snapshot("06-new-session")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback model + fake MCP servers",
            "requests": len(REQUESTS), "checks": ["user server auto-starts", "project server waits for /mcp trust",
            "/mcp status", "image preserved across approved MCP calls", "first run offers both servers' tools", "approval popup names MCP capability",
            "session grant covers the second MCP call", "legacy server via initialize fallback"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: MCP PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_MCP_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
