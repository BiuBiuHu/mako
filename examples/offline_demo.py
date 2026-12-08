#!/usr/bin/env python3
"""Exercise the real Rust CLI against a local deterministic model fixture."""
import argparse
import json
import os
from pathlib import Path
import shlex
import socketserver
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", help="已构建的 han-agent 路径；默认使用 cargo run")
    args = parser.parse_args()
    project = Path(__file__).resolve().parents[1]
    events = []

    def tool(call_id, name, arguments):
        return {"id": call_id, "type": "function", "function": {
            "name": name, "arguments": json.dumps(arguments, ensure_ascii=False)}}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            if self.path != "/v1/chat/completions":
                self.send_error(404)
                return
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            events.append(request)
            index = len(events) - 1
            calls = [
                tool("read-1", "read_file", {"path": "calculator.py"}),
                tool("edit-1", "edit_file", {"path": "calculator.py", "old_text": "return a - b", "new_text": "return a + b"}),
                tool("test-1", "run_command", {"command": shlex.quote(sys.executable) + " -c " + shlex.quote("from calculator import add; assert add(2, 3) == 5; print('test passed')")}),
            ]
            if index < len(calls):
                message = {"role": "assistant", "content": None, "encrypted_content": "mock-ciphertext", "tool_calls": [calls[index]]}
                finish = "tool_calls"
            else:
                results = [json.loads(m["content"]) for m in request["messages"] if m["role"] == "tool"]
                passed = len(results) == 3 and all(r["ok"] for r in results) and results[-1]["result"]["exit_code"] == 0
                message = {"role": "assistant", "content": "已将减法修复为加法，断言测试通过。" if passed else "演示失败，请检查工具结果。", "tool_calls": None}
                finish = "stop"
            body = json.dumps({"choices": [{"message": message, "finish_reason": finish}], "usage": {"prompt_tokens": 0, "completion_tokens": 0}}, ensure_ascii=False).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    class LocalServer(ThreadingHTTPServer):
        def server_bind(self):
            # Avoid HTTPServer's reverse-DNS lookup, which can delay offline demos.
            socketserver.TCPServer.server_bind(self)
            self.server_name = "localhost"
            self.server_port = self.server_address[1]

    server = LocalServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory(prefix="han-demo-") as directory:
            target = Path(directory) / "calculator.py"
            target.write_text("def add(a, b):\n    return a - b\n", encoding="utf-8")
            command = [str(Path(args.binary).resolve())] if args.binary else ["cargo", "run", "--quiet", "--locked", "--"]
            command += ["run", "--workspace", directory, "--base-url", f"http://127.0.0.1:{server.server_port}/v1", "--allow-write", "--allow-shell", "修复 add 函数并运行测试"]
            env = {**os.environ, "DASHSCOPE_API_KEY": "offline-demo-key"}
            result = subprocess.run(command, cwd=project, env=env, timeout=300, check=False)
            if result.returncode or target.read_text(encoding="utf-8") != "def add(a, b):\n    return a + b\n":
                raise SystemExit("离线演示失败")
            assert len(events) == 4, "预期四轮模型调用"
            assert events[1]["messages"][2]["encrypted_content"] == "mock-ciphertext"
            output = json.loads(events[3]["messages"][-1]["content"])
            assert output["result"]["exit_code"] == 0
            assert "test passed" in output["result"]["stdout"]
            print("离线验收通过：读取 → 编辑 → 执行测试 → 总结；未调用外部模型。")
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


if __name__ == "__main__":
    main()
