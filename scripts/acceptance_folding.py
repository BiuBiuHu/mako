#!/usr/bin/env python3
"""Real PTY acceptance for folded tool calls, live reasoning and copy support.
Local SSE model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_folding.py --binary dist/mako
"""
import argparse
import base64
import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/folding-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-folding-key"
THINK = threading.Event()


def chunk(delta, finish=None):
    return {"choices": [{"delta": delta, "finish_reason": finish}]}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_events(self, events, pause_after_first=False):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for index, event in enumerate(events):
            self.wfile.write(f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode())
            self.wfile.flush()
            if pause_after_first and index == 1:
                # Keep the reasoning on screen until the test has looked at it.
                assert THINK.wait(20), "test never released the reasoning"
            time.sleep(.02)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        assert body.get("stream") is True
        REQUESTS.append(body)
        if len(REQUESTS) == 1:
            call = harness.call("read", "read_file", {"path": "notes.txt"})
            call["index"] = 0
            self.send_events([
                chunk({"role": "assistant", "reasoning_content": "REASON_ONE 先读 notes.txt\n"}),
                chunk({"reasoning_content": "REASON_TWO 再回答"}),
                chunk({"tool_calls": [call]}, "tool_calls"),
            ], pause_after_first=True)
        elif len(REQUESTS) == 2:
            assert body["messages"][-1]["role"] == "tool"
            self.send_events([
                chunk({"role": "assistant", "reasoning_content": "REASON_THREE 已读到"}),
                chunk({"content": "FOLD_DONE 文件里有 NOTE_BODY"}, "stop"),
            ])
        else:
            raise AssertionError(f"unexpected request {len(REQUESTS)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "folding-fixture"
[providers.folding-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "folding-fixture"
api_key_env = "MAKO_FOLDING_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "notes.txt").write_text("NOTE_BODY_LINE\n")
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(workspace / "f.session.json")]
    os.environ["MAKO_FOLDING_FIXTURE_KEY"] = KEY
    terminal = None
    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste("fold-task")
        terminal.send(b"\r")
        # Reasoning is visible while the model is still thinking.
        terminal.wait(lambda: "思考中" in terminal.text and "REASON_TWO" in terminal.text)
        assert "正在思考" in terminal.text
        terminal.snapshot("01-live-reasoning")
        THINK.set()
        terminal.wait(lambda: "FOLD_DONE" in terminal.text)
        # Tool call and reasoning are folded to single lines.
        assert "▸ ✓ read_file · notes.txt" in terminal.text, terminal.text
        assert "▸ 思考" in terminal.text
        assert "NOTE_BODY_LINE" not in terminal.text and "REASON_ONE" not in terminal.text
        terminal.snapshot("02-folded")
        terminal.send(b"\x0f")  # Ctrl+O
        terminal.wait(lambda: "NOTE_BODY_LINE" in terminal.text and "REASON_ONE" in terminal.text)
        assert "▾ ✓ read_file" in terminal.text
        terminal.snapshot("03-expanded")
        terminal.send(b"\x0f")
        terminal.wait(lambda: "NOTE_BODY_LINE" not in terminal.text)
        # F6 releases the mouse for native selection; F6 again restores it.
        terminal.send(b"\x1b[17~")
        terminal.wait(lambda: "选择模式" in terminal.text)
        terminal.send(b"\x1b[17~")
        terminal.wait(lambda: "F6 选择复制" in terminal.text)
        # Settings restore mouse capture, so their footer must leave selection mode.
        terminal.send(b"\x1b[17~")
        terminal.wait(lambda: "选择模式" in terminal.text)
        terminal.paste("/model")
        terminal.send(b"\r")
        terminal.wait(lambda: "模型 ID" in terminal.text)
        terminal.send(b"\x1b")
        terminal.wait(lambda: "F6 选择复制" in terminal.text)
        # /copy sends the last answer to the clipboard via OSC 52.
        terminal.raw = bytearray()
        terminal.paste("/copy")
        terminal.send(b"\r")
        terminal.wait(lambda: "已把最后一条回答" in terminal.text)
        expected = base64.b64encode("FOLD_DONE 文件里有 NOTE_BODY".encode()).decode()
        assert f"\x1b]52;c;{expected}\x07".encode() in terminal.raw, "OSC 52 sequence missing"
        terminal.snapshot("04-copied")
        terminal.paste("/new")
        terminal.send(b"\r")
        terminal.wait(lambda: "已创建新会话" in terminal.text)
        terminal.send(b"\x1b")  # Close the command-result detail overlay.
        terminal.wait(lambda: "已开始新会话" in terminal.text)
        terminal.raw = bytearray()
        terminal.paste("/copy")
        terminal.send(b"\r")
        terminal.wait(lambda: "还没有可复制的回答" in terminal.text)
        assert b"\x1b]52;" not in terminal.raw, "new session copied the previous session's answer"
        terminal.quit()
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback SSE, no real model",
            "requests": len(REQUESTS), "checks": ["live reasoning tail", "activity says thinking",
            "tool call folded to one line", "reasoning folded", "Ctrl+O expands and collapses",
            "F6 selection mode toggles", "/copy emits OSC 52 with the last answer",
            "new session cannot copy a previous answer", "settings restore normal mouse mode"]}, ensure_ascii=False, indent=2))
        print(f"PASS: folding/reasoning/copy PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        THINK.set()
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_FOLDING_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
