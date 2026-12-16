#!/usr/bin/env python3
"""Acceptance for the built-in magpie provider against a fake magpie gateway.

The fixture mimics what magpie documents in docs/integrating.md: the port in
`$XDG_CONFIG_HOME/magpie/settings.json`, an OpenAI `/v1/models` catalog with
`provider/model` ids, `context_window` and `modalities`, and
`/v1/chat/completions` streaming. No real model, no API key, no --config.

Run: work/qa-venv/bin/python scripts/acceptance_magpie.py --binary target/release/mako
"""
import argparse
import json
import os
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/magpie-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
CATALOG = {"object": "list", "data": [
    {"id": "deepseek/deepseek-v4-pro", "display_name": "DeepSeek V4 Pro", "owned_by": "deepseek",
     "context_window": 1000000, "max_output_tokens": 384000, "reasoning": True,
     "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}]},
    {"id": "claude/claude-opus-5-5", "owned_by": "claude", "context_window": 200000,
     "modalities": {"input": ["text", "image"], "output": ["text"]}},
    {"id": "group/daily-coding", "owned_by": "group"},
]}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def record(self, body=None):
        REQUESTS.append({"path": self.path, "auth": self.headers.get("Authorization"),
                         "agent": self.headers.get("User-Agent"), "body": body})

    def reply_json(self, payload):
        data = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.record()
        if self.path == "/v1/models":
            self.reply_json(CATALOG)
        else:
            self.send_error(404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.record(body)
        text = f"MAGPIE_OK model={body['model']}"
        if not body.get("stream"):
            self.reply_json({"choices": [{"message": {"role": "assistant", "content": text},
                                          "finish_reason": "stop"}],
                             "usage": {"prompt_tokens": 10, "completion_tokens": 3}})
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for event in [{"choices": [{"delta": {"role": "assistant", "content": text}}]},
                      {"choices": [{"delta": {}, "finish_reason": "stop"}],
                       "usage": {"prompt_tokens": 10, "completion_tokens": 3}}]:
            self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def chats():
    return [r for r in REQUESTS if r["path"] == "/v1/chat/completions"]


def run(binary, workspace, env, *args):
    return subprocess.run([binary, "run", "--provider", "magpie", "--workspace", str(workspace), *args],
                          capture_output=True, text=True, env=env, timeout=60)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    binary = str(Path(args.binary).resolve())
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    xdg = Path(tempfile.mkdtemp(prefix="magpie-xdg-"))
    (xdg / "magpie").mkdir()
    (xdg / "magpie/settings.json").write_text(json.dumps({"port": server.server_port, "theme": "dark"}))
    env = {k: v for k, v in os.environ.items() if k != "MAGPIE_API_KEY"}
    env["XDG_CONFIG_HOME"] = str(xdg)
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    checks = []

    # 1. Headless run: port from magpie's settings, first catalog model, no key prompt.
    done = run(binary, workspace, env, "hello")
    assert done.returncode == 0, done.stderr
    assert "MAGPIE_OK model=deepseek/deepseek-v4-pro" in done.stdout, done.stdout
    chat = chats()[-1]
    assert chat["auth"] == "Bearer magpie-mako", chat["auth"]
    assert chat["agent"].startswith("Mako/"), chat["agent"]
    assert REQUESTS[0]["path"] == "/v1/models" and REQUESTS[0]["auth"] == "Bearer magpie-mako"
    checks.append("run: settings.json port, catalog's first model, key magpie-mako, User-Agent Mako/")

    # 2. An explicit model and a gateway key from the environment.
    done = run(binary, workspace, {**env, "MAGPIE_API_KEY": "sk-magpie-test"}, "--model", "claude/claude-opus-5-5", "hi")
    assert done.returncode == 0, done.stderr
    assert "model=claude/claude-opus-5-5" in done.stdout
    assert chats()[-1]["auth"] == "Bearer sk-magpie-test"
    checks.append("run --model: chosen id sent as is; MAGPIE_API_KEY wins over the local key")

    # 3. Gateway not running: a clear error, no request anywhere else.
    (xdg / "magpie/settings.json").write_text(json.dumps({"port": 1}))
    done = run(binary, workspace, env, "hello")
    assert done.returncode != 0 and "magpie" in done.stderr and "magpie serve" in done.stderr, done.stderr
    (OUT / "gateway-down.txt").write_text(done.stderr)
    (xdg / "magpie/settings.json").write_text(json.dumps({"port": server.server_port}))
    checks.append("gateway down: fails with a hint to start magpie")

    # 4. TUI: no key prompt, context window from the catalog, F2 lists magpie's models.
    os.environ["XDG_CONFIG_HOME"] = str(xdg)
    os.environ.pop("MAGPIE_API_KEY", None)
    command = [binary, "tui", "--provider", "magpie", "--workspace", str(workspace)]
    terminal = None
    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        assert "API Key" not in terminal.text
        assert "magpie/deepseek/deepseek-v4-pro" in terminal.text
        terminal.wait(lambda: "/1000k" in terminal.rows[2])
        terminal.snapshot("01-tui-start")
        terminal.paste("hello")
        terminal.send(b"\r")
        terminal.wait(lambda: "MAGPIE_OK model=deepseek/deepseek-v4-pro" in terminal.text)
        terminal.send(b"\x1bOQ")
        terminal.wait(lambda: "选择厂商与模型" in terminal.text)
        terminal.send(b"\x1b[B")
        terminal.send(b"\x1b[B")
        assert "magpie · claude/claude-opus-5-5" in terminal.text
        assert "magpie · group/daily-coding" in terminal.text
        terminal.snapshot("02-picker")
        terminal.send(b"\x1b[A")
        terminal.send(b"\r")
        # Switching re-reads the catalog: claude's own 200k, not deepseek's 1M.
        terminal.wait(lambda: "magpie/claude/claude-opus-5-5" in terminal.text and "/200k" in terminal.rows[2])
        terminal.snapshot("03-switched")
        terminal.quit()
        checks.append("tui: no key prompt, 1M window from catalog, F2 picker lists catalog ids, switching takes the new model's window")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()

    (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "fake magpie gateway on loopback",
        "requests": len(REQUESTS), "checks": checks}, ensure_ascii=False, indent=2))
    print(f"PASS: magpie acceptance, {len(REQUESTS)} gateway requests; evidence: {OUT}")


if __name__ == "__main__":
    main()
