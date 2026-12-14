#!/usr/bin/env python3
"""Real PTY acceptance for the prompt-cache hit rate (status bar and /context).

The fixture streams SSE the way real providers do, and like them only reports
usage when the request asks for it with `stream_options.include_usage`:
- request 1, DeepSeek style: every chunk has "usage": null, the last content
  chunk (with finish_reason) carries prompt_cache_hit_tokens/miss_tokens;
- request 2, DashScope/Qwen style: a separate final chunk with "choices": []
  and usage.prompt_tokens_details.cached_tokens;
- request 3 (second prompt): usage without any cache field, which must show
  as "not reported" rather than 0%.
Design: docs/cache-hit-rate/04-engineering/technical-design.md
Run: work/qa-venv/bin/python scripts/acceptance_cache_hit_rate.py --binary target/release/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/cache-hit-rate-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-cache-key"


def chunk(delta, finish=None, usage=None, include_usage=True):
    event = {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 0,
             "model": "cache-fixture",
             "choices": [{"index": 0, "delta": delta, "finish_reason": finish, "logprobs": None}]}
    if include_usage:
        event["usage"] = usage
    return event


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def write(self, event):
        self.wfile.write(f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode())
        self.wfile.flush()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        assert body.get("stream") is True
        REQUESTS.append(body)
        include = (body.get("stream_options") or {}).get("include_usage") is True
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        n = len(REQUESTS)
        if n == 1:
            # DeepSeek: usage rides on the finishing chunk.
            arguments = json.dumps({"path": "notes.txt"})
            self.write(chunk({"role": "assistant", "content": ""}, include_usage=include))
            self.write(chunk({"tool_calls": [{"index": 0, "id": "call-1", "type": "function",
                "function": {"name": "read_file", "arguments": arguments}}]}, include_usage=include))
            usage = {"prompt_tokens": 2000, "completion_tokens": 20, "total_tokens": 2020,
                     "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 2000,
                     "prompt_tokens_details": {"cached_tokens": 0}}
            self.write(chunk({}, "tool_calls", usage if include else None, include_usage=include))
        elif n == 2:
            # DashScope compatible mode: a usage-only chunk with empty choices.
            for piece in ["CACHE_", "DONE ", "已读取 notes.txt"]:
                self.write(chunk({"content": piece}, include_usage=include))
            self.write(chunk({}, "stop", include_usage=include))
            if include:
                self.write({"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 0,
                            "model": "cache-fixture", "choices": [],
                            "usage": {"prompt_tokens": 3019, "completion_tokens": 104, "total_tokens": 3123,
                                      "prompt_tokens_details": {"cached_tokens": 2048}}})
        else:
            # A provider/model that reports no cache fields at all.
            self.write(chunk({"role": "assistant", "content": "PLAIN_DONE"}, include_usage=include))
            usage = {"prompt_tokens": 3200, "completion_tokens": 3, "total_tokens": 3203}
            self.write(chunk({}, "stop", usage if include else None, include_usage=include))
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "cache-fixture"
max_context_tokens = 100000
[providers.cache-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "cache-fixture"
api_key_env = "MAKO_CACHE_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "notes.txt").write_text("NOTE_BODY\n")
    session = workspace / "cache.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_CACHE_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text and "上下文 " in terminal.rows[2])
        assert "缓存" not in terminal.rows[2], terminal.rows[2]
        terminal.snapshot("01-idle-no-cache-yet")
        submit("read notes")
        terminal.wait(lambda: "CACHE_DONE" in terminal.text)
        terminal.wait(lambda: "缓存 67%" in terminal.rows[2])
        terminal.snapshot("02-status-bar-hit-rate")
        assert all(r.get("stream_options", {}).get("include_usage") is True for r in REQUESTS)
        submit("/context")
        terminal.wait(lambda: "提示词缓存" in terminal.text)
        text = terminal.text
        assert "上次请求　命中 2048 / 3019 token（67%）" in text, text
        assert "本会话累计　命中 2048 / 5019 token（40%），2 次请求" in text, text
        terminal.snapshot("03-context-popup")
        terminal.send(b"\x1b")
        submit("plain")
        terminal.wait(lambda: "PLAIN_DONE" in terminal.text)
        terminal.wait(lambda: "缓存" not in terminal.rows[2])
        terminal.snapshot("04-provider-without-cache-fields")
        submit("/context")
        terminal.wait(lambda: "提示词缓存" in terminal.text)
        text = terminal.text
        assert "上次请求　厂商未报告缓存字段" in text, text
        assert "本会话累计　命中 2048 / 5019 token（40%），2 次请求" in text, text
        terminal.snapshot("05-context-after-unreported")
        terminal.send(b"\x1b")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback SSE, no real model",
            "requests": len(REQUESTS), "checks": [
                "streaming requests send stream_options.include_usage",
                "DeepSeek prompt_cache_hit_tokens on the finishing chunk",
                "DashScope prompt_tokens_details.cached_tokens in a choices:[] chunk",
                "status bar shows last request hit rate",
                "/context shows last request and conversation totals",
                "missing cache fields hide the label instead of showing 0%"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: cache hit rate PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_CACHE_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
