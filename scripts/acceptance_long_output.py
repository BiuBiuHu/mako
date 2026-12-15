#!/usr/bin/env python3
"""Real PTY acceptance for long model output and context-compaction summaries,
against a loopback server that sends DeepSeek's real wire format.

Three scenarios, each a fresh `mako tui` process:

  write  One streamed reply that thinks, then writes a ~250 KB game.html with
         write_file. Arguments arrive in 4-character fragments, each wrapped in
         DeepSeek's ~290-byte chunk envelope, so the stream is ~18 MiB on the
         wire while the content is ~0.3 MB. Before the fix: "模型响应超过 16 MiB".
  think  /compact. The summary request (non-streaming) answers like DeepSeek
         with thinking on and the output limit reached: long reasoning_content,
         empty content, finish_reason "length". It only answers normally when
         the request turns thinking off. Before the fix: compaction fails.
  retry  Four turns, then /compact. The first summary request is cut off by the
         output limit even with thinking off; the retry must summarize fewer
         messages, and then succeeds. Before the fix: no retry, compaction fails.

The fixture is a custom provider (loopback URL), so its config enables thinking
with `extra_body.thinking = {type = "enabled"}` like a gateway config would;
Mako flips that switch. The built-in api.deepseek.com host is covered by unit tests.

Run: work/qa-venv/bin/python scripts/acceptance_long_output.py --binary target/release/mako
     add --expect-bug with an old binary to show each scenario fails there.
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
OUT = ROOT / "work/long-output-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
KEY = "fixture-deepseek-key"
MODE = {"name": None}
REQUESTS = []
SUMMARIES = []

ROW = '<div class="tile" data-x="{i}" data-y="{j}"></div>\n'
GAME = ("<!doctype html><html><head><meta charset=\"utf-8\"><title>黎明行动</title></head><body>\n"
        + "".join(ROW.format(i=i, j=i % 37) for i in range(5600))
        + "<script>console.log('GAME_READY')</script></body></html>\n")
LONG_ANSWER = "这一轮的结论：" + "核对了配置、入口和测试，记录了每一步的结果。" * 140


def envelope(delta, finish=None):
    """One chunk exactly as api.deepseek.com sends it."""
    return {"id": "0c6a5e1f-4a1d-4b8e-9f2a-3c1d2e3f4a5b", "object": "chat.completion.chunk",
            "created": 1765720000, "model": "deepseek-flash",
            "system_fingerprint": "fp_a1b2c3d4e5_prod0820_fp8_kvcache",
            "choices": [{"index": 0, "delta": delta, "logprobs": None, "finish_reason": finish}]}


def sse(event):
    return f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode()


def pieces(text, size):
    return [text[i:i + size] for i in range(0, len(text), size)]


def thinking_off(body):
    return body.get("thinking") == {"type": "disabled"}


class Handler(BaseHTTPRequestHandler):
    wire_bytes = 0

    def log_message(self, *_):
        pass

    def stream(self, events):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        batch = bytearray()
        for event in events:
            batch += sse(event)
            if len(batch) > 256 * 1024:
                Handler.wire_bytes += len(batch)
                self.wfile.write(batch)
                batch.clear()
        batch += sse({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "deepseek-flash",
                      "choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 10, "total_tokens": 1010}})
        batch += b"data: [DONE]\n\n"
        Handler.wire_bytes += len(batch)
        try:
            self.wfile.write(batch)
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass  # the old binary hangs up at 16 MiB

    def answer(self, text, reasoning="先看看要做什么。"):
        events = [envelope({"role": "assistant", "content": None, "reasoning_content": ""})]
        events += [envelope({"content": None, "reasoning_content": p}) for p in pieces(reasoning, 3)]
        events += [envelope({"content": p}) for p in pieces(text, 4)]
        events.append(envelope({"content": ""}, "stop"))
        self.stream(events)

    def json_reply(self, message, finish):
        payload = json.dumps({"id": "x", "object": "chat.completion", "created": 0, "model": "deepseek-flash",
                              "choices": [{"index": 0, "message": message, "logprobs": None, "finish_reason": finish}],
                              "usage": {"prompt_tokens": 1000, "completion_tokens": 32768, "total_tokens": 33768}},
                             ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        if not body.get("stream"):
            return self.summary(body)
        last = body["messages"][-1]
        if MODE["name"] == "write":
            if last["role"] == "tool":
                return self.answer("GAME_DONE 已写入 game.html。")
            arguments = json.dumps({"path": "game.html", "content": GAME}, ensure_ascii=False)
            events = [envelope({"role": "assistant", "content": None, "reasoning_content": ""})]
            events += [envelope({"content": None, "reasoning_content": p})
                       for p in pieces("先规划关卡和渲染，再一次写完整个文件。" * 40, 3)]
            events.append(envelope({"content": None, "reasoning_content": None, "tool_calls": [
                {"index": 0, "id": "call_00_write", "type": "function",
                 "function": {"name": "write_file", "arguments": ""}}]}))
            events += [envelope({"tool_calls": [{"index": 0, "function": {"arguments": p}}]})
                       for p in pieces(arguments, 4)]
            events.append(envelope({"content": None}, "tool_calls"))
            return self.stream(events)
        return self.answer(LONG_ANSWER + f" ANSWER-{len(REQUESTS)}")

    def summary(self, body):
        transcript = body["messages"][1]["content"]
        SUMMARIES.append({"thinking": body.get("thinking"), "max_tokens": body.get("max_tokens"),
                          "transcript_chars": len(transcript), "retry_note": "cut off" in body["messages"][0]["content"]})
        truncated = {"role": "assistant", "content": "",
                     "reasoning_content": "我需要仔细梳理每一轮对话……" * 2000}
        if MODE["name"] == "think" and not thinking_off(body):
            return self.json_reply(truncated, "length")
        if MODE["name"] == "retry" and len(SUMMARIES) == 1:
            return self.json_reply({"role": "assistant", "content": "摘要写到一半" * 500}, "length")
        self.json_reply({"role": "assistant", "content": "SUMMARY_OK 用户先后提了几个任务，均已完成。"}, "stop")


def launch(binary, config, name):
    workspace = OUT / f"workspace-{name}-{harness.RUN}"
    workspace.mkdir()
    command = [str(Path(binary).resolve()), "--config", str(config), "tui", "--allow-write",
               "--workspace", str(workspace), "--session", str(workspace / "s.session.json")]
    terminal = harness.Terminal(command)
    terminal.wait(lambda: "Enter 发送" in terminal.text)
    return terminal, workspace


def ask(terminal, text, done, seconds=30):
    terminal.paste(text)
    terminal.send(b"\r")
    terminal.wait(done, seconds)


def scenario(binary, config, name, expect_bug):
    MODE["name"] = name
    REQUESTS.clear()
    SUMMARIES.clear()
    Handler.wire_bytes = 0
    terminal, workspace = launch(binary, config, name)
    try:
        if name == "write":
            ask(terminal, "写一个完整的游戏", lambda: "GAME_DONE" in terminal.text or "错误" in terminal.text, 90)
            terminal.snapshot(f"{name}-{'old' if expect_bug else 'new'}")
            game = workspace / "game.html"
            if expect_bug:
                assert "16 MiB" in terminal.text and not game.exists(), terminal.text
                return f"write: old binary fails with the 16 MiB error after {Handler.wire_bytes >> 20} MiB on the wire"
            assert game.read_text() == GAME, "game.html content differs"
            assert Handler.wire_bytes > 16 << 20, Handler.wire_bytes
            return (f"write: {Handler.wire_bytes / 2**20:.1f} MiB of SSE carried {len(GAME.encode()) / 1000:.0f} KB; "
                    f"game.html written byte-for-byte")
        turns = 1 if name == "think" else 4
        for turn in range(turns):
            ask(terminal, f"任务{turn + 1}", lambda: f"ANSWER-{len(REQUESTS)}" in terminal.text and len(REQUESTS) == turn + 1)
        ask(terminal, "/compact", lambda: "已压缩上下文" in terminal.text or "错误" in terminal.text, 30)
        terminal.snapshot(f"{name}-{'old' if expect_bug else 'new'}")
        if expect_bug:
            assert "生成摘要失败" in terminal.text and "length" in terminal.text, terminal.text
            return f"{name}: old binary fails, {len(SUMMARIES)} summary request(s), {SUMMARIES}"
        assert "已压缩上下文" in terminal.text, terminal.text
        assert all(s["thinking"] == {"type": "disabled"} and s["max_tokens"] == 32768 for s in SUMMARIES), SUMMARIES
        if name == "think":
            assert len(SUMMARIES) == 1
            return "think: summary sent with thinking disabled and max_tokens 32768; compaction succeeded"
        assert len(SUMMARIES) == 2 and SUMMARIES[1]["retry_note"], SUMMARIES
        first, second = SUMMARIES[0]["transcript_chars"], SUMMARIES[1]["transcript_chars"]
        assert second < first, SUMMARIES
        saved = json.loads((workspace / "s.session.json").read_text())
        assert "SUMMARY_OK" in saved["messages"][1]["content"]
        return f"retry: first summary cut off ({first} chars of history), retry over {second} chars succeeded"
    finally:
        terminal.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    parser.add_argument("--expect-bug", action="store_true", help="assert the old binary's failures")
    parser.add_argument("--only", choices=["write", "think", "retry"])
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "deepseek-fixture"
max_context_tokens = 16384
[providers.deepseek-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "deepseek-flash"
api_key_env = "MAKO_DEEPSEEK_FIXTURE_KEY"
extra_body = {{ thinking = {{ type = "enabled" }} }}
''')
    os.environ["MAKO_DEEPSEEK_FIXTURE_KEY"] = KEY
    results = []
    try:
        for name in [args.only] if args.only else ["write", "think", "retry"]:
            started = time.monotonic()
            results.append(scenario(args.binary, config, name, args.expect_bug))
            print(f"PASS {results[-1]} ({time.monotonic() - started:.1f}s)", flush=True)
    finally:
        server.shutdown()
        os.environ.pop("MAKO_DEEPSEEK_FIXTURE_KEY", None)
    label = "old" if args.expect_bug else "new"
    (OUT / f"result-{label}.json").write_text(json.dumps({"result": "PASS", "binary": label, "checks": results},
                                                         ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
