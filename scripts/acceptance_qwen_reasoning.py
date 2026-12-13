#!/usr/bin/env python3
"""Real PTY acceptance against a Qwen-style SSE stream (DashScope compatible mode).

The fixture replays what Qwen thinking models actually send: every reasoning
chunk carries `"content": ""`, reasoning arrives in tiny fragments, the switch
to the answer sets `reasoning_content` to null, tool-call arguments arrive in
pieces, and a final usage-only chunk has `"choices": []`.
Checks that the whole reasoning is kept in one block with the right size.
Run: work/qa-venv/bin/python scripts/acceptance_qwen_reasoning.py --binary dist/mako
"""
import argparse
import json
import os
import re
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/qwen-reasoning-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-qwen-key"
MIDWAY = threading.Event()
RELEASE = threading.Event()

# Round 1: under 1000 characters ("N 字"); round 2: over 1000 ("x.yk 字").
R1 = "\n".join(f"R1-L{i:02} 先确认入口文件和配置读取的位置，再决定读哪个文件。" for i in range(12))
R2 = "\n".join(f"R2-L{i:02} 已经读到 notes.txt 的内容，整理成回答，并核对每个要点是否有依据。" for i in range(40))
ANSWER = "QWEN_DONE notes.txt 里写的是 NOTE_BODY，已经核对。"
SPLIT_AT = R1.index("R1-L06")  # pause here to look at the live view


def pieces(text, size=3):
    return [text[i:i + size] for i in range(0, len(text), size)]


def chunk(delta, finish=None):
    return {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "created": 0,
            "model": "qwen-fixture", "system_fingerprint": None, "usage": None,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish, "logprobs": None}]}


def reasoning_stream(text):
    events = [chunk({"role": "assistant", "content": None, "reasoning_content": ""})]
    events += [chunk({"content": "", "reasoning_content": p}) for p in pieces(text)]
    return events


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
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if len(REQUESTS) == 1:
            sent = 0
            for event in reasoning_stream(R1):
                self.write(event)
                sent += len(event["choices"][0]["delta"].get("reasoning_content") or "")
                if sent >= SPLIT_AT and not MIDWAY.is_set():
                    MIDWAY.set()
                    assert RELEASE.wait(20), "test never released the stream"
                time.sleep(.003)
            arguments = json.dumps({"path": "notes.txt"})
            self.write(chunk({"content": "", "reasoning_content": None, "tool_calls": [
                {"index": 0, "id": "call_qwen_1", "type": "function",
                 "function": {"name": "read_file", "arguments": ""}}]}))
            for part in pieces(arguments, 4):
                self.write(chunk({"content": "", "tool_calls": [
                    {"index": 0, "id": "", "type": "function", "function": {"arguments": part}}]}))
            self.write(chunk({"content": ""}, "tool_calls"))
        elif len(REQUESTS) == 2:
            assert body["messages"][-1]["role"] == "tool"
            # The previous turn's reasoning is replayed to the same provider.
            replayed = [m for m in body["messages"] if m["role"] == "assistant"][-1]
            assert replayed.get("reasoning_content") == R1, "round-1 reasoning not replayed intact"
            for event in reasoning_stream(R2):
                self.write(event)
                time.sleep(.001)
            for index, part in enumerate(pieces(ANSWER, 2)):
                delta = {"content": part}
                if index == 0:
                    delta["reasoning_content"] = None
                self.write(chunk(delta))
            self.write(chunk({"content": ""}, "stop"))
        else:
            raise AssertionError(f"unexpected request {len(REQUESTS)}")
        usage = {"id": "chatcmpl-fixture", "object": "chat.completion.chunk", "choices": [],
                 "usage": {"prompt_tokens": 120, "completion_tokens": 300, "total_tokens": 420}}
        self.write(usage)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def size_label(text):
    n = len(text)
    return f"{n / 1000:.1f}k 字" if n >= 1000 else f"{n} 字"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "qwen-fixture"
[providers.qwen-fixture]
base_url = "http://127.0.0.1:{server.server_port}/compatible-mode/v1"
model = "qwen-fixture"
api_key_env = "MAKO_QWEN_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "notes.txt").write_text("NOTE_BODY\n")
    session = workspace / "q.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_QWEN_FIXTURE_KEY"] = KEY
    terminal = None
    checks = []
    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste("qwen-task")
        terminal.send(b"\r")

        # Midway: one live block, its size counts everything streamed so far.
        assert MIDWAY.wait(15), "stream never reached the midpoint"
        # The fixture has stopped sending but the visible frame can lag behind.
        # Wait for the midpoint to render before sampling the counter.
        terminal.wait(lambda: "R1-L05" in terminal.text and
                      f"思考中 · {SPLIT_AT} 字" in terminal.text)
        live = re.findall(r"思考中 · (\d+) 字", terminal.text)
        assert len(live) == 1, terminal.text
        assert int(live[0]) >= SPLIT_AT - 3, (live, SPLIT_AT)
        assert "▸ 思考" not in terminal.text, "reasoning was split into folded fragments"
        assert "正在思考" in terminal.text
        terminal.snapshot("01-live")
        checks.append(f"live: single block, {live[0]} chars counted at the midpoint")
        RELEASE.set()

        terminal.wait(lambda: "QWEN_DONE" in terminal.text and "已经核对" in terminal.text, 20)
        text = terminal.text
        folded = re.findall(r"▸ 思考 · ([\d.]+k? 字)", text)
        assert folded == [size_label(R1), size_label(R2)], (folded, size_label(R1), size_label(R2))
        assert text.count("▸ ✓ read_file · notes.txt") == 1, text
        assert ANSWER in text.replace("\n", ""), "answer text incomplete"
        terminal.snapshot("02-folded")
        checks.append(f"folded: exactly two blocks, {folded[0]} and {folded[1]}")

        # Expanded: every reasoning line is reachable.
        terminal.send(b"\x0f")
        terminal.wait(lambda: "R2-L39" in terminal.text)
        for marker in ["R1-L00", "R1-L11", "R2-L00"]:
            terminal.paste(f"/search {marker}")
            terminal.send(b"\r")
            terminal.wait(lambda: marker in terminal.text)
            if marker == "R1-L00":
                # The expanded block's header sits right above its first line.
                assert f"▾ 思考 · {size_label(R1)}" in terminal.text, terminal.text
        terminal.snapshot("03-expanded")
        checks.append("expanded: first and last lines of both rounds reachable")

        saved = json.loads(session.read_text())
        replies = [m for m in saved["messages"] if m["role"] == "assistant"]
        assert replies[0]["reasoning_content"] == R1 and replies[-1]["reasoning_content"] == R2
        assert replies[-1]["content"] == ANSWER
        checks.append("session keeps full reasoning for replay; answer intact")
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback Qwen-style SSE",
            "requests": len(REQUESTS), "reasoning_chars": [len(R1), len(R2)], "checks": checks},
            ensure_ascii=False, indent=2))
        print(f"PASS: Qwen reasoning PTY acceptance, {len(REQUESTS)} requests; " + "; ".join(checks))
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        RELEASE.set()
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_QWEN_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
