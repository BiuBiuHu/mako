#!/usr/bin/env python3
"""Real PTY acceptance for multi-line input; loopback model fixture, no paid API.

Checks, against the real binary in a pseudo terminal:
1. Startup pushes the kitty keyboard flag (CSI > 1 u) so terminals that support it
   report Shift+Enter as CSI 13;2u instead of a bare CR; quitting pops it (CSI < 1 u).
2. Every new-line key inserts a line break and does NOT send:
   Shift+Enter (CSI 13;2u), Ctrl+J (LF), Alt+Enter (ESC CR), `\\` + Enter.
3. Plain Enter sends the whole draft as ONE user message whose text keeps the breaks.
4. MAKO_DISABLE_KITTY_KEYBOARD=1 skips the protocol entirely.
Run: work/qa-venv/bin/python scripts/acceptance_multiline.py --binary target/release/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/multiline-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-multiline-key"
PUSH, POP = b"\x1b[>1u", b"\x1b[<1u"
EXPECTED = "LINE_A\nLINE_B\nLINE_C\nLINE_D\nLINE_E"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        REQUESTS.append(body)
        data = json.dumps(harness.completion({"role": "assistant", "content": "MULTILINE_OK"})).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def editor(t):
    return "\n".join(t.rows[-10:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "multiline-fixture"
[providers.multiline-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "multiline-fixture"
api_key_env = "MAKO_MULTILINE_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(workspace / "m.session.json")]
    os.environ["MAKO_MULTILINE_FIXTURE_KEY"] = KEY
    t = None
    try:
        t = harness.Terminal(command)
        t.wait(lambda: "Enter 发送" in t.text)
        assert PUSH in t.raw, "kitty keyboard flag not pushed at startup"
        t.send(b"LINE_A"); t.send(b"\x1b[13;2u")        # Shift+Enter (kitty encoding)
        t.send(b"LINE_B"); t.send(b"\n")                # Ctrl+J
        t.send(b"LINE_C\\"); t.send(b"\r")              # backslash + Enter
        t.send(b"LINE_D"); t.send(b"\x1b\r")            # Alt+Enter
        t.send(b"LINE_E")
        t.pump(.4)
        box = editor(t)
        assert all(f"LINE_{c}" in box for c in "ABCDE"), box
        assert "LINE_C\\" not in box, "backslash was kept instead of becoming a line break"
        assert not REQUESTS, "a new-line key sent the draft"
        t.snapshot("01-draft")
        t.send(b"\r")                                   # plain Enter sends
        t.wait(lambda: "MULTILINE_OK" in t.text)
        assert len(REQUESTS) == 1, len(REQUESTS)
        user = [m for m in REQUESTS[0]["messages"] if m["role"] == "user"][-1]["content"]
        assert user == EXPECTED or (isinstance(user, str) and user.endswith(EXPECTED)), repr(user)
        t.snapshot("02-sent")
        mark = len(t.raw)
        t.quit()
        assert POP in bytes(t.raw[mark:]), "kitty keyboard flag not popped on exit"
        t = None

        os.environ["MAKO_DISABLE_KITTY_KEYBOARD"] = "1"
        t = harness.Terminal(command + ["--resume"])
        t.wait(lambda: "Enter 发送" in t.text)
        t.pump(.3)
        assert PUSH not in t.raw, "MAKO_DISABLE_KITTY_KEYBOARD=1 still pushed the flag"
        t.send(b"X"); t.send(b"\n"); t.send(b"Y"); t.pump(.3)
        assert len(REQUESTS) == 1, "Ctrl+J sent the draft with the protocol disabled"
        t.send(b"\x15")
        t.quit()
        t = None
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "user_message": user, "checks": ["CSI >1u pushed", "Shift+Enter/Ctrl+J/Alt+Enter/\\+Enter insert newline",
            "Enter sends one message with newlines", "CSI <1u popped on exit", "env opt-out"]}, ensure_ascii=False, indent=2))
        print(f"PASS multiline: 4 new-line keys, one request {user!r}; protocol pushed/popped; opt-out works; evidence: {OUT}")
    except Exception:
        if t is not None:
            t.snapshot("failure")
        raise
    finally:
        if t is not None:
            t.kill()
        server.shutdown()
        os.environ.pop("MAKO_MULTILINE_FIXTURE_KEY", None)
        os.environ.pop("MAKO_DISABLE_KITTY_KEYBOARD", None)


if __name__ == "__main__":
    main()
