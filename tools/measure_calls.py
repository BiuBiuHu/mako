"""Compare request-body bytes for the same offline task. Python 3, mako v0.8.0."""
import json
import os
import shutil
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

SCRIPT = """const counts = [];
for (const path of ['a.rs', 'b.rs']) {
  const file = await tools.read_file({path});
  if (file.truncated) throw Error('short read');
  counts.push((file.text.match(/TODO/g) || []).length);
}
return counts;"""


def call(call_id, name, **args):
    return dict(id=call_id, type="function",
                function=dict(name=name, arguments=json.dumps(args)))


VARIANTS = {
    "read": [call("a", "read_file", path="a.rs"), call("b", "read_file", path="b.rs")],
    "code": [call("c", "execute_code", code=SCRIPT)],
    "grep": [call("g", "grep", pattern="TODO", output_mode="count")],
}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        payload = json.loads(raw)
        messages = payload["messages"]
        mode = self.server.mode
        self.server.sizes.append(len(raw))
        if len(self.server.sizes) == 1:
            message = dict(role="assistant", content=None, tool_calls=VARIANTS[mode])
            finish = "tool_calls"
        else:
            results = [json.loads(m["content"])["result"] for m in messages if m["role"] == "tool"]
            if mode == "read":
                assert not any(r["truncated"] for r in results)
                counts = [r["text"].count("TODO") for r in results]
            elif mode == "code":
                counts = results[0]["value"]
            else:
                assert not results[0]["truncated"]
                counts = [r["count"] for r in sorted(results[0]["counts"], key=lambda x: x["path"])]
            assert counts == [1, 2], counts
            message = dict(role="assistant", content=json.dumps(counts))
            finish = "stop"
        data = json.dumps({"choices": [{"message": message, "finish_reason": finish}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    binary = shutil.which("mako")
    if not binary:
        raise SystemExit("Install mako and add it to PATH.")
    print(subprocess.check_output([binary, "--version"], text=True).strip())
    with HTTPServer(("127.0.0.1", 0), Handler) as server, tempfile.TemporaryDirectory() as tmp:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(tmp)
        print("bytes/file,mode,request1,request2,total")
        for size in (64, 1024, 1504, 1505, 2048, 16384):
            for file, count in [("a.rs", 1), ("b.rs", 2)]:
                lines = "// TODO\n" * count
                (root / file).write_bytes((lines + "//").ljust(size, "x").encode())
            for mode in VARIANTS:
                server.mode, server.sizes = mode, []
                args = [binary, "run", "--provider", "qwen", "--max-steps", "2",
                        "--base-url", f"http://127.0.0.1:{server.server_port}/v1"]
                if mode == "code":
                    args.append("--code-mode")
                result = subprocess.run(args + ["Count TODO in a.rs and b.rs."], cwd=tmp,
                                        env={"HOME": tmp, "PATH": os.environ["PATH"],
                                             "DASHSCOPE_API_KEY": "fixture", "NO_PROXY": "*"},
                                        capture_output=True, text=True, timeout=15, check=True)
                assert "[1, 2]" in result.stdout and len(server.sizes) == 2
                print(size, mode, *server.sizes, sum(server.sizes), sep=",")
        server.shutdown()


if __name__ == "__main__":
    main()
