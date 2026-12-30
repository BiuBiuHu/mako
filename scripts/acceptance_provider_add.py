#!/usr/bin/env python3
"""Real PTY acceptance for `mako providers add` (docs/provider-add-command).

Linux only: re-runs itself in a private D-Bus session with a throwaway
gnome-keyring, so keys go through a real Secret Service and never reach the
user's own store. Checks:
  1. a key pasted at the prompt is hidden, saved, and used by the next `mako run`;
  2. --update --model keeps the key and does not ask again;
  3. --key-stdin (PowerShell-style BOM + CRLF) replaces the key;
  4. Esc and Ctrl+C change nothing and restore the terminal;
  5. without a credential store the command fails and says what to do.
Needs: apt install dbus gnome-keyring; pip install pyte.
Run: /tmp/qa/bin/python scripts/acceptance_provider_add.py --binary target/release/mako
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile
import termios
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/provider-add-acceptance"
harness.OUT = OUT
FIRST, SECOND = "sk-fixture-first-0123456789", "sk-fixture-second"
SEEN = []


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        SEEN.append((self.path, self.headers["Authorization"], body["model"]))
        data = json.dumps(harness.completion({"role": "assistant", "content": "GATEWAY_OK"})).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    binary = str(Path(parser.parse_args().binary).resolve())
    if "MAKO_ACCEPTANCE_KEYRING" not in os.environ:
        with tempfile.TemporaryDirectory() as home:
            env = {**os.environ, "MAKO_ACCEPTANCE_KEYRING": "1", "HOME": home, "XDG_DATA_HOME": home, "XDG_RUNTIME_DIR": home}
            sys.exit(subprocess.run(["dbus-run-session", "--", sys.executable, *sys.argv], env=env).returncode)
    subprocess.run(["gnome-keyring-daemon", "--unlock", "--components=secrets"], input=b"fixture", check=True, stdout=subprocess.DEVNULL)

    OUT.mkdir(parents=True, exist_ok=True)
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}/v1"
    home = Path(os.environ["HOME"]) / "mako"
    os.environ["MAKO_HOME"] = str(home)
    config = home / "config.toml"

    def run(*args, **kwargs):
        return subprocess.run([binary, *args], capture_output=True, cwd=os.environ["HOME"], timeout=20, **kwargs)

    def ask(expect_key, expect_model):
        result = run("run", "--provider", "gw", "hi", stdin=subprocess.DEVNULL)
        assert b"GATEWAY_OK" in result.stdout, result
        assert SEEN[-1] == ("/v1/chat/completions", f"Bearer {expect_key}", expect_model), SEEN[-1]

    def prompt(name, keys, code):
        terminal = harness.Terminal([binary, "providers", "add", name, "--base-url", url, "--model", "m1"])
        try:
            terminal.wait(lambda: "API Key:" in terminal.text)
            for part in keys:
                terminal.send(part)
                terminal.pump(.2)
            terminal.wait(lambda: terminal.process.poll() is not None)
            terminal.pump(.2)
            assert terminal.process.returncode == code, (terminal.process.returncode, terminal.text)
            assert termios.tcgetattr(terminal.slave) == terminal.before, "terminal mode not restored"
            assert FIRST.encode() not in terminal.raw, "key was echoed"
            terminal.snapshot(f"prompt-{name}")
            return terminal.text
        finally:
            terminal.kill()

    assert run("init", "--user").returncode == 0
    template = config.read_text()
    prompt("esc", [FIRST.encode(), b"\x1b"], 130)
    prompt("ctrl-c", [FIRST.encode(), b"\x03"], 130)
    assert config.read_text() == template, "cancelling must not change the file"

    text = prompt("gw", [b"has space\r", FIRST.encode(), b"\r"], 0)
    assert "请重新输入" in text and "Key 已保存到系统凭证库" in text, text
    assert config.read_text().startswith(template.rstrip()) and "sk-" not in config.read_text()
    ask(FIRST, "m1")

    result = run("providers", "add", "gw", "--update", "--model", "m2", stdin=subprocess.DEVNULL)
    assert result.returncode == 0 and "Key" not in result.stdout.decode(), result
    ask(FIRST, "m2")

    result = run("providers", "add", "gw", "--update", "--key-stdin", input=b"\xef\xbb\xbf" + SECOND.encode() + b"\r\n")
    assert result.returncode == 0, result
    ask(SECOND, "m2")

    env = {**os.environ, "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent"}
    result = run("providers", "add", "nostore", "--base-url", url, "--model", "m", "--key-stdin", input=FIRST.encode(), env=env)
    error = result.stderr.decode()
    assert result.returncode == 1 and "MAKO_NOSTORE_API_KEY" in error and FIRST not in error, result
    print(text)
    print(error)
    server.shutdown()
    print("PASS: provider add PTY acceptance")


if __name__ == "__main__":
    main()
