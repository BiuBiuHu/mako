#!/usr/bin/env python3
"""Real PTY acceptance for the context usage indicator and /context; local fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_context.py --binary dist/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/context-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-context-key"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        if body["messages"][-1]["role"] == "user":
            message = {"role": "assistant", "content": None, "tool_calls": [
                harness.call("big", "read_file", {"path": "big.txt", "max_lines": 400})]}
            usage = {"prompt_tokens": 2000, "completion_tokens": 10}
        else:
            message = {"role": "assistant", "content": "COMPLETE_CONTEXT"}
            # 70% of the 10k budget configured below: yellow zone.
            usage = {"prompt_tokens": 7000, "completion_tokens": 10}
        payload = {"choices": [{"message": message, "finish_reason": "stop"}], "usage": usage}
        data = json.dumps(payload, ensure_ascii=False).encode()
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
    config.write_text(f'''default_provider = "context-fixture"
max_context_tokens = 10000
[providers.context-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "context-fixture"
api_key_env = "MAKO_CONTEXT_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "big.txt").write_text("line of text\n" * 300)
    session = workspace / "context.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_CONTEXT_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text and "上下文 " in terminal.rows[2])
        terminal.snapshot("01-idle")
        submit("read-big")
        terminal.wait(lambda: "COMPLETE_CONTEXT" in terminal.text)
        # Provider-reported 7000 plus the final reply estimate, out of 10k.
        terminal.wait(lambda: "上下文 70% · 7k/10k" in terminal.rows[2])
        terminal.snapshot("02-after-run")
        submit("/context")
        terminal.wait(lambda: "上下文占用" in terminal.text and "最大的工具结果" in terminal.text)
        assert "read_file" in terminal.text and "big.txt" in terminal.text
        assert "厂商上次报告的 prompt token：7000" in terminal.text
        terminal.snapshot("03-context-popup")
        terminal.send(b"\x1b")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "requests": len(REQUESTS), "checks": ["status bar when idle", "status bar uses provider tokens",
            "/context popup breakdown", "largest tool result named"]}, ensure_ascii=False, indent=2))
        print(f"PASS: context usage PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_CONTEXT_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
