#!/usr/bin/env python3
"""Real PTY acceptance for custom providers (docs/custom-providers).

No --config: the TUI must pick up $MAKO_HOME/config.toml, which defines an
Anthropic-protocol provider. The loopback fixture speaks Anthropic Messages SSE
the way the real API does (`event:` + `data:` lines, thinking with a signature,
tool_use arguments in input_json_delta pieces, ping events). Checks:
  1. the custom provider is used by default and its reasoning/answer stream in;
  2. the tool runs and the second request replays the signed thinking block;
  3. F2 lists the custom provider next to the built-in ones.
Run: /tmp/qa/bin/python scripts/acceptance_custom_provider.py --binary target/release/mako
"""
import argparse
import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/custom-provider-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
KEY = "fixture-anthropic-key"
REQUESTS = []
THINKING = "先读 notes.txt 再回答。"
ANSWER = "CUSTOM_DONE notes.txt 写的是 NOTE_BODY。"


def pieces(text, size=3):
    return [text[i:i + size] for i in range(0, len(text), size)]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def event(self, payload):
        self.wfile.write(f"event: {payload['type']}\ndata: {json.dumps(payload, ensure_ascii=False)}\n\n".encode())
        self.wfile.flush()
        time.sleep(.005)

    def do_POST(self):
        assert self.path == "/anthropic/v1/messages", self.path
        assert self.headers["x-api-key"] == KEY
        assert self.headers["anthropic-version"] == "2023-06-01"
        assert "Authorization" not in self.headers
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["stream"] is True and body["model"] == "fixture-sonnet"
        REQUESTS.append(body)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.event({"type": "message_start", "message": {"id": f"msg_{len(REQUESTS)}", "type": "message",
                    "role": "assistant", "content": [], "model": "fixture-sonnet",
                    "usage": {"input_tokens": 50, "cache_read_input_tokens": 400, "output_tokens": 1}}})
        self.event({"type": "ping"})
        if len(REQUESTS) == 1:
            self.event({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}})
            for part in pieces(THINKING):
                self.event({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": part}})
            self.event({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIG-FIXTURE"}})
            self.event({"type": "content_block_stop", "index": 0})
            self.event({"type": "content_block_start", "index": 1,
                        "content_block": {"type": "tool_use", "id": "toolu_fx", "name": "read_file", "input": {}}})
            for part in pieces(json.dumps({"path": "notes.txt"}), 4):
                self.event({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": part}})
            self.event({"type": "content_block_stop", "index": 1})
            self.event({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 30}})
        else:
            messages = body["messages"]
            assistant = messages[-2]
            assert assistant["content"][0] == {"type": "thinking", "thinking": THINKING, "signature": "SIG-FIXTURE"}, assistant
            result = messages[-1]["content"][0]
            assert result["type"] == "tool_result" and result["tool_use_id"] == "toolu_fx", result
            assert "NOTE_BODY" in result["content"], result
            self.event({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
            for part in pieces(ANSWER, 2):
                self.event({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": part}})
            self.event({"type": "content_block_stop", "index": 0})
            self.event({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 12}})
        self.event({"type": "message_stop"})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    home = OUT / f"home-{harness.RUN}"
    home.mkdir()
    (home / "config.toml").write_text(f'''default_provider = "claude-fixture"
[providers.claude-fixture]
protocol = "anthropic"
base_url = "http://127.0.0.1:{server.server_port}/anthropic"
model = "fixture-sonnet"
models = ["fixture-sonnet", "fixture-haiku"]
api_key_env = "MAKO_ANTHROPIC_FIXTURE_KEY"
extra_body = {{ max_tokens = 8000, thinking = {{ type = "enabled", budget_tokens = 2000 }} }}
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "notes.txt").write_text("NOTE_BODY\n")
    command = [str(Path(args.binary).resolve()), "tui", "--workspace", str(workspace)]
    os.environ["MAKO_HOME"] = str(home)
    os.environ["MAKO_ANTHROPIC_FIXTURE_KEY"] = KEY
    terminal = None
    checks = []
    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        assert "claude-fixture" in terminal.text, terminal.text
        terminal.paste("read notes")
        terminal.send(b"\r")
        terminal.wait(lambda: "CUSTOM_DONE" in terminal.text and "NOTE_BODY。" in terminal.text, 20)
        text = terminal.text
        assert "▸ 思考" in text, text
        assert text.count("read_file · notes.txt") == 1, text
        assert ANSWER in text.replace("\n", ""), text
        terminal.snapshot("01-answer")
        checks.append("custom Anthropic provider from MAKO_HOME used without --config; thinking folded, tool ran, answer streamed")
        assert len(REQUESTS) == 2
        checks.append("second request replayed the signed thinking block and a tool_result turn")

        terminal.send(b"\x1bOQ")  # F2
        terminal.wait(lambda: "claude-fixture · fixture-haiku" in terminal.text)
        assert "deepseek · deepseek-flash" in terminal.text, terminal.text
        terminal.snapshot("02-picker")
        checks.append("F2 lists the custom provider's models next to the built-in providers")
        terminal.send(b"\x1b")
        time.sleep(.3)
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "requests": len(REQUESTS), "checks": checks},
                                                    ensure_ascii=False, indent=2))
        print("PASS: custom provider PTY acceptance; " + "; ".join(checks))
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()


if __name__ == "__main__":
    main()
