#!/usr/bin/env python3
"""Real PTY acceptance for next-prompt suggestions (grey text, Tab to accept).

A loopback fixture plays the provider:
- main requests are streamed SSE (stream: true), like the real agent loop;
- suggestion requests are the non-streaming internal kind (stream: false).
Checks, against the real binary in a pseudo terminal:
1. MAKO_PROMPT_SUGGESTIONS=1 turns the feature on; after an answer the
   fixture receives a suggestion request whose messages are the previous main
   request's messages + the answer + one instruction, with identical tools;
2. the suggestion appears as grey text with a Tab hint, and its cost appears
   in the tool panel (F4);
3. Tab puts it in the input without sending; Enter then sends it as a normal
   user message;
4. typing before a slow suggestion arrives keeps it from showing;
5. /suggest off stops further suggestion requests.
Design: docs/prompt-suggestion/04-engineering/technical-design.md
Run: work/qa-venv/bin/python scripts/acceptance_prompt_suggestion.py --binary target/release/mako
"""
import argparse
import json
import os
import socket
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/prompt-suggestion-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
DROPPED = []
KEY = "fixture-suggestion-key"
SUGGESTION_1 = "运行测试确认一下"
SUGGESTION_2 = "提交代码并推送"
MAIN_ANSWERS = ["LOGIN_FIXED 登录 bug 已修复。", "TESTS_PASS 测试全部通过。", "BYE_DONE 再见。"]


def chunk(delta, finish=None, usage=None):
    return {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 0,
            "model": "suggest-fixture", "usage": usage,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        if body.get("stream"):
            answer = MAIN_ANSWERS[sum(1 for r in REQUESTS if r.get("stream")) - 1]
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for event in [chunk({"role": "assistant", "content": answer}),
                          chunk({}, "stop", {"prompt_tokens": 3000, "completion_tokens": 12,
                                             "prompt_tokens_details": {"cached_tokens": 2048}})]:
                self.wfile.write(f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            return
        suggestions = sum(1 for r in REQUESTS if not r.get("stream"))
        if suggestions == 2:
            time.sleep(1.5)  # slow enough for the user to start typing first
        text = SUGGESTION_1 if suggestions == 1 else SUGGESTION_2
        payload = {"id": "chatcmpl-fixture", "object": "chat.completion", "created": 0,
                   "model": "suggest-fixture",
                   "choices": [{"index": 0, "finish_reason": "stop",
                                "message": {"role": "assistant", "content": text}}],
                   "usage": {"prompt_tokens": 3030, "completion_tokens": 7,
                             "prompt_tokens_details": {"cached_tokens": 3000}}}
        data = json.dumps(payload, ensure_ascii=False).encode()
        try:
            # A cancelled request can close before the first write; observe
            # EOF directly instead of relying on which write sees BrokenPipe.
            if suggestions == 2:
                try:
                    if self.connection.recv(1, socket.MSG_PEEK | socket.MSG_DONTWAIT) == b"":
                        DROPPED.append(suggestions)
                        return
                except BlockingIOError:
                    pass
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            DROPPED.append(suggestions)



def check_prefix(main, suggestion):
    """The suggestion request extends the main request byte for byte."""
    n = len(main["messages"])
    assert suggestion["messages"][:n] == main["messages"], "prefix differs from the main request"
    assert len(suggestion["messages"]) == n + 2, len(suggestion["messages"])
    assert suggestion["messages"][n]["role"] == "assistant"
    assert "SUGGESTION MODE" in suggestion["messages"][n + 1]["content"]
    assert suggestion.get("tools") == main.get("tools"), "tool definitions differ"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "suggest-fixture"
max_context_tokens = 100000
[providers.suggest-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "suggest-fixture"
api_key_env = "MAKO_SUGGEST_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    session = workspace / "suggest.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_SUGGEST_FIXTURE_KEY"] = KEY
    os.environ["MAKO_PROMPT_SUGGESTIONS"] = "1"
    terminal = None

    def input_box():
        """Rows of the bordered input box at the bottom of the screen."""
        rows = terminal.rows
        top = max(i for i, row in enumerate(rows) if row.startswith(("┌ 任务", "┌ 插话")))
        return "\n".join(rows[top:top + 3])

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste("修一下登录 bug")
        terminal.send(b"\r")
        terminal.wait(lambda: "LOGIN_FIXED" in terminal.text)
        # 1-2: suggestion request with the same prefix; grey text + hint.
        terminal.wait(lambda: SUGGESTION_1 in input_box() and "Tab / → 采用建议" in terminal.text)
        assert len(REQUESTS) == 2 and REQUESTS[0]["stream"] and not REQUESTS[1]["stream"]
        check_prefix(REQUESTS[0], REQUESTS[1])
        terminal.snapshot("01-grey-suggestion")
        terminal.send(b"\x1bOS")  # F4: tool panel with the request's cost
        terminal.wait(lambda: "下一句建议：输入 3030 tokens" in terminal.text and "命中 99%" in terminal.text)
        terminal.snapshot("02-cost-in-tool-panel")
        terminal.send(b"\x1bOS")
        # 3: Tab fills the input, sends nothing; Enter sends it.
        terminal.send(b"\t")
        terminal.pump(.5)
        assert len(REQUESTS) == 2, "Tab must not send"
        assert SUGGESTION_1 in input_box() and "采用建议" not in terminal.text
        terminal.snapshot("03-accepted-with-tab")
        terminal.send(b"\r")
        terminal.wait(lambda: "TESTS_PASS" in terminal.text)
        user = REQUESTS[2]["messages"][-1]
        assert user["role"] == "user" and user["content"] == SUGGESTION_1, user
        # 4: the second suggestion is slow; typing first keeps it hidden.
        terminal.wait(lambda: sum(not r.get("stream") for r in REQUESTS) == 2)
        terminal.send(b"x")
        terminal.pump(3)
        assert SUGGESTION_2 not in terminal.text, "late suggestion shown after typing"
        assert DROPPED == [2], f"typing should cancel the slow request: {DROPPED}"
        terminal.snapshot("04-typing-suppresses-late-suggestion")
        terminal.send(b"\x15")  # Ctrl+U
        # 5: /suggest off stops suggestion requests.
        terminal.paste("/suggest off")
        terminal.send(b"\r")
        terminal.wait(lambda: "下一句建议：已关闭" in terminal.text)
        terminal.send(b"\x1b")
        before = len(REQUESTS)
        terminal.paste("再见")
        terminal.send(b"\r")
        terminal.wait(lambda: "BYE_DONE" in terminal.text)
        terminal.pump(1.5)
        assert len(REQUESTS) == before + 1 and REQUESTS[-1]["stream"], [r.get("stream") for r in REQUESTS]
        assert "采用建议" not in terminal.text
        terminal.snapshot("05-suggest-off")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback SSE + JSON, no real model",
            "requests": len(REQUESTS), "checks": [
                "MAKO_PROMPT_SUGGESTIONS=1 enables suggestions",
                "suggestion request = previous main request messages + answer + instruction, same tools",
                "grey suggestion with Tab hint in the input box",
                "suggestion cost line in the tool panel",
                "Tab fills the input without sending; Enter sends it as the user message",
                "typing before a slow suggestion arrives keeps it hidden and cancels the request",
                "/suggest off stops further suggestion requests"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: prompt suggestion PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_SUGGEST_FIXTURE_KEY", None)
        os.environ.pop("MAKO_PROMPT_SUGGESTIONS", None)


if __name__ == "__main__":
    main()
