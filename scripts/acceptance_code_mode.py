#!/usr/bin/env python3
"""Real PTY acceptance for Code Mode (docs/code-mode); local model fixture and fake MCP server, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_code_mode.py --binary target/release/mako
"""
import argparse
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/code-mode-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
FIXTURE = ROOT / "crates/mako-sdk/tests/fixtures/mcp_server.py"
REQUESTS = []
KEY = "fixture-code-mode-key"
SCRIPT = r"""const counts = {};
for (const path of ["src/a.rs", "src/b.rs"]) {
  const file = await tools.read_file({ path });
  counts[path] = (file.text.match(/TODO/g) || []).length;
}
console.log("CODE_LOG scanned", Object.keys(counts).length, "files");
const schema = mako.describe("mcp__fake__echo").parameters;
const echo = await tools.mcp__fake__echo({ text: "hi" });
await tools.write_file({ path: "summary.txt", content: JSON.stringify(counts) });
return { counts, echo, required: schema.required };"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        (OUT / "last-request.json").write_text(json.dumps(body, ensure_ascii=False, indent=2))
        tools = {t["function"]["name"]: t for t in body.get("tools", [])}
        system = body["messages"][0]["content"]
        user = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        last = body["messages"][-1]
        if user == "code-task":
            assert "CODE MODE IS ACTIVE" in system
            assert "execute_code" in tools and "read_file" in tools, list(tools)
            assert not any(n.startswith("mcp__") for n in tools), list(tools)
            assert "mcp__fake__echo — [MCP fake] Echo text back" in tools["execute_code"]["function"]["description"]
            if last["role"] == "user":
                message = {"role": "assistant", "content": None,
                           "tool_calls": [harness.call("code-1", "execute_code", {"code": SCRIPT})]}
            else:
                result = json.loads(last["content"])
                assert result["ok"], result
                value = result["result"]["value"]
                assert value["counts"] == {"src/a.rs": 1, "src/b.rs": 2}, value
                assert "echo:hi" in json.dumps(value["echo"]), value
                assert value["required"] == ["text"], value
                assert result["result"]["logs"] == "CODE_LOG scanned 2 files", result
                assert [c["tool"] for c in result["result"]["calls"]] == [
                    "read_file", "read_file", "mcp__fake__echo", "write_file"], result
                # Nested calls stay out of the conversation: one call, one result.
                assert sum(m["role"] == "tool" for m in body["messages"]) == 1
                message = {"role": "assistant", "content": "CODE_MODE_DONE"}
        else:
            assert user == "direct-task", user
            assert "CODE MODE IS ACTIVE" not in system
            assert "execute_code" not in tools and "mcp__fake__echo" in tools, list(tools)
            message = {"role": "assistant", "content": "DIRECT_DONE"}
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
    mcp_log = OUT / f"mcp-{harness.RUN}.jsonl"
    config.write_text(f'''default_provider = "code-fixture"
[providers.code-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "code-fixture"
api_key_env = "MAKO_CODE_FIXTURE_KEY"

[mcp_servers.fake]
command = {json.dumps(sys.executable)}
args = [{json.dumps(str(FIXTURE))}, "stdio", "modern", {json.dumps(str(mcp_log))}]
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    (workspace / "src").mkdir(parents=True)
    (workspace / "src/a.rs").write_text("// TODO one\nfn a() {}\n")
    (workspace / "src/b.rs").write_text("// TODO two\n// TODO three\n")
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui", "--workspace", str(workspace)]
    os.environ["MAKO_CODE_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("/code")
        terminal.wait(lambda: "已打开 Code Mode" in terminal.text and "Code Mode" in terminal.rows[1])
        assert not REQUESTS, "/code must not call the model"
        terminal.snapshot("01-code-on")

        submit("code-task")
        # The MCP call inside the script asks for approval on its own.
        terminal.wait(lambda: "权限审批" in terminal.text and "工具：mcp__fake__echo" in terminal.text, 20)
        terminal.snapshot("02-mcp-approval-from-script")
        terminal.send(b"1\r")
        terminal.wait(lambda: "权限审批" in terminal.text and "工具：write_file" in terminal.text, 20)
        assert not (workspace / "summary.txt").exists()
        terminal.snapshot("03-write-approval-from-script")
        terminal.send(b"1\r")
        terminal.wait(lambda: "CODE_MODE_DONE" in terminal.text, 20)
        assert json.loads((workspace / "summary.txt").read_text()) == {"src/a.rs": 1, "src/b.rs": 2}
        assert "execute_code" in terminal.text
        terminal.snapshot("04-code-done")

        submit("/code off")
        terminal.wait(lambda: "已关闭 Code Mode" in terminal.text and "Code Mode" not in terminal.rows[1])
        submit("direct-task")
        terminal.wait(lambda: "DIRECT_DONE" in terminal.text)
        terminal.snapshot("05-code-off")
        terminal.quit()

        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback model + fake MCP server",
            "binary": str(Path(args.binary).resolve()), "requests": len(REQUESTS),
            "checks": ["/code local toggle", "status bar indicator", "execute_code offered, MCP tools hidden",
                       "MCP catalog in execute_code description", "script loops over read_file",
                       "mako.describe", "MCP call from script needs approval", "write from script needs approval",
                       "only script result enters conversation", "/code off restores direct MCP tools"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: Code Mode PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_CODE_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
