#!/usr/bin/env python3
"""macOS PTY acceptance using real native Keychain, tools and files, with a local model fixture.

Run: work/qa-venv/bin/python scripts/acceptance_tui.py --binary dist/mako
Requires pyte, a terminal-emulation library. No real model credentials or paid requests.
"""
import argparse
import codecs
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import socketserver
import struct
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pyte


ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/tui-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
RUN = f"{os.getpid()}-{int(time.time())}"
PROVIDER_A, PROVIDER_B = f"acceptance-a-{RUN}", f"acceptance-b-{RUN}"
KEY_A, KEY_B, KEY_UPDATED = "fixture-key-a", "fixture-key-b", "fixture-key-updated"
REQUESTS = []
HTML = '''<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Mako TUI acceptance</title>
<style>body{font:16px system-ui;background:#101b2c;color:#ecf4ff;padding:8vw}main{max-width:840px;margin:auto}h1{font-size:clamp(2rem,6vw,4rem)}article{border:1px solid #516884;border-radius:18px;padding:24px}button{background:#75dbc8;border:0;border-radius:8px;padding:14px}</style></head>
<body><main><p>MAKO · WORKSPACE ACCEPTANCE</p><h1>从终端到网页</h1><article><h2>文件已经实际创建</h2><p>此页面由真实 Rust 工具调用写入；测试模型响应来自本地 fixture。</p><button onclick="this.textContent='交互已验证'">测试交互</button></article></main></body></html>'''


def call(identifier, name, arguments):
    return {"id": identifier, "type": "function", "function": {"name": name, "arguments": json.dumps(arguments, ensure_ascii=False)}}


def completion(message):
    return {"choices": [{"message": message, "finish_reason": "tool_calls" if message.get("tool_calls") else "stop"}], "usage": {"prompt_tokens": 0, "completion_tokens": 0}}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        # Never persist raw Authorization headers in evidence.
        key = self.headers.get("Authorization")
        user = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        REQUESTS.append({"model": body["model"], "auth_ok": key in [f"Bearer {k}" for k in [KEY_A, KEY_B, KEY_UPDATED]], "messages": body["messages"]})
        assert REQUESTS[-1]["auth_ok"]
        if user == "cold-check":
            assert key == f"Bearer {KEY_UPDATED}"
            message = {"role": "assistant", "content": "RESTORED_KEY_OK"}
        elif user == "slow-operation":
            assert key == f"Bearer {KEY_UPDATED}"
            time.sleep(3)
            message = {"role": "assistant", "content": "slow response"}
        elif body["model"] == "fixture-model-a":
            assert key == f"Bearer {KEY_A}"
            if body["messages"][-1]["role"] == "user":
                command = shlex.quote(sys.executable) + " -c " + shlex.quote("from pathlib import Path; from html.parser import HTMLParser; text=Path('index.html').read_text(); HTMLParser().feed(text); assert '<title>Mako TUI acceptance</title>' in text; print('HTML_VALID')")
                tools = [call("write-html", "write_file", {"path": "index.html", "content": HTML})]
                tools += [call(f"inspect-{i}", "read_file", {"path": "index.html"}) for i in range(10)]
                tools += [call("check-html", "run_command", {"command": command})]
                message = {"role": "assistant", "content": None, "reasoning_content": "fixture summary", "encrypted_content": "fixture-opaque-a", "tool_calls": tools}
            else:
                text = "# HTML created\n\n**BOLD_RESULT** and `index.html`\n\n"
                text += "\n".join(f"- ROW_{i:03}: inspected the workspace" for i in range(90))
                text += "\n\n## Result\n\n```html\n<main>HTML_VALID</main>\n```\n\nMARKDOWN_END\n"
                message = {"role": "assistant", "content": text, "reasoning_content": "old-model-thought", "encrypted_content": "fixture-opaque-a"}
        else:
            assert body["model"] == "fixture-model-b"
            assert key == f"Bearer {KEY_B}"
            assert all("encrypted_content" not in m and "reasoning_content" not in m for m in body["messages"])
            assert any(m.get("content", "") and "MARKDOWN_END" in m["content"] for m in body["messages"])
            if body["messages"][-1]["role"] == "user":
                message = {"role": "assistant", "content": None, "tool_calls": [call("verify-after-switch", "read_file", {"path": "index.html"})]}
            else:
                message = {"role": "assistant", "content": "## Model switched\n\n**SWITCH_CONTEXT_OK**\n\n- HTML inspected\n- Previous conversation retained"}
        payload = json.dumps(completion(message), ensure_ascii=False).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass  # Cancellation closes the in-flight fixture request.


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name = "localhost"
        self.server_port = self.server_address[1]


class Terminal:
    def __init__(self, command):
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 130, 0, 0))
        self.before = termios.tcgetattr(self.slave)
        self.screen = pyte.Screen(130, 32)
        self.stream = pyte.Stream(self.screen)
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.raw = bytearray()
        env = {k: v for k, v in os.environ.items() if not k.startswith("HAN_ACCEPTANCE_")}
        env["TERM"] = "xterm-256color"
        env["PATH"] = "/usr/bin:/bin"  # Deliberately exclude Cargo from application startup.
        env.pop("NO_COLOR",None)
        self.process = subprocess.Popen(command, stdin=self.slave, stdout=self.slave, stderr=self.slave, env=env, cwd=ROOT)

    @property
    def rows(self):
        # Crossterm may overwrite a wide-cell continuation with an empty cell;
        # consume pyte's parsed cells directly instead of its display helper.
        return ["".join(self.screen.buffer[y][x].data for x in range(self.screen.columns)).rstrip() for y in range(self.screen.lines)]

    @property
    def text(self):
        return "\n".join(self.rows)

    def pump(self, duration=.2):
        end = time.monotonic() + duration
        while time.monotonic() < end:
            if select.select([self.master], [], [], .02)[0]:
                chunk = os.read(self.master, 65536)
                self.raw.extend(chunk)
                self.stream.feed(self.decoder.decode(chunk))

    def wait(self, condition, seconds=12):
        end = time.monotonic() + seconds
        while not condition() and time.monotonic() < end:
            self.pump(.05)
        if not condition():
            self.snapshot("failure")
            raise AssertionError("TUI condition timed out; see failure snapshot")

    def send(self, value):
        os.write(self.master, value)
        self.pump(.2)

    def paste(self, text):
        self.send(b"\x1b[200~" + text.encode() + b"\x1b[201~")

    def snapshot(self, label):
        clean=bytes(self.raw)
        for key in [KEY_A,KEY_B,KEY_UPDATED]: clean=clean.replace(key.encode(),b"[REDACTED]")
        (OUT / f"{label}.ansi").write_bytes(clean)
        (OUT / f"{label}.txt").write_text(self.text.rstrip()+"\n")
        cells = [[{"text": cell.data, "fg": cell.fg, "bg": cell.bg, "bold": cell.bold} for _, cell in sorted(row.items())] for _, row in sorted(self.screen.buffer.items())]
        (OUT / f"{label}.cells.json").write_text(json.dumps(cells, ensure_ascii=False))

    def quit(self):
        self.send(b"\x11")
        self.wait(lambda: self.process.poll() is not None)
        assert self.process.returncode == 0
        assert termios.tcgetattr(self.slave) == self.before
        assert all(key.encode() not in self.raw for key in [KEY_A, KEY_B, KEY_UPDATED])
        os.close(self.master)
        os.close(self.slave)

    def kill(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    parser.add_argument("--restart-binary", type=Path, help="Use another signed build for the cold Keychain read")
    args = parser.parse_args()
    server = Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    endpoint = f"http://127.0.0.1:{server.server_port}/v1"
    config = OUT / "acceptance.toml"
    config.write_text(f'''default_provider = "{PROVIDER_A}"
[providers.{PROVIDER_A}]
base_url = "{endpoint}"
model = "fixture-model-a"
api_key_env = "HAN_ACCEPTANCE_A"
[providers.{PROVIDER_B}]
base_url = "{endpoint}"
model = "fixture-model-b"
api_key_env = "HAN_ACCEPTANCE_B"
''')
    workspace = OUT / "workspace"
    workspace.mkdir(exist_ok=True)
    session = OUT / f"{RUN}.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui", "--workspace", str(workspace), "--allow-write", "--allow-shell", "--session", str(session)]
    terminal = None
    try:
        terminal = Terminal(command)
        terminal.wait(lambda: "隐藏输入" in terminal.text)
        terminal.paste(KEY_A)
        terminal.snapshot("01-key-masked")
        terminal.send(b"\r")
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste("Create a responsive HTML page in index.html and validate it")
        terminal.send(b"\r")
        terminal.wait(lambda: "MARKDOWN_END" in terminal.text)
        assert (workspace / "index.html").read_text() == HTML
        terminal.snapshot("02-markdown-bottom")
        assert "```" not in terminal.text and "**" not in terminal.text
        assert any(cell.bold for row in terminal.screen.buffer.values() for cell in row.values())
        # Transcript wheel -> keyboard -> End; the fixed composer must remain visible.
        for _ in range(5):
            terminal.send(b"\x1b[<64;8;12M")
        assert "MARKDOWN_END" not in terminal.text
        assert "阅读历史" in terminal.text
        assert "Enter 发送" in terminal.text
        terminal.snapshot("03-mouse-scroll")
        before = terminal.text
        terminal.send(b"\x1b[5~")
        assert terminal.text != before
        terminal.snapshot("04-keyboard-scroll")
        terminal.send(b"\x1b[F")
        terminal.wait(lambda: "MARKDOWN_END" in terminal.text)
        terminal.send(b"\x1bOS")  # F4: expand the optional tool sidebar.
        # Independent tool history scrolling must not move the conversation.
        conversation = [[terminal.screen.buffer[y][x].data for x in range(90)] for y in range(3,26)]
        for _ in range(5):
            terminal.send(b"\x1b[<64;110;12M")
        assert [[terminal.screen.buffer[y][x].data for x in range(90)] for y in range(3,26)] == conversation
        terminal.snapshot("05-tools-scroll")
        terminal.paste("/model")
        terminal.send(b"\r")
        terminal.wait(lambda: "模型 ID" in terminal.text)
        terminal.snapshot("06-model-picker")
        terminal.send(b"\x1b[B")
        terminal.send(b"\r")
        terminal.wait(lambda: "隐藏输入" in terminal.text)
        terminal.paste(KEY_B)
        terminal.send(b"\r")
        terminal.wait(lambda: "fixture-model-b" in terminal.text and "Enter 发送" in terminal.text)
        terminal.send(b"\x1b[F")
        terminal.paste("Verify the HTML created by the previous model")
        terminal.send(b"\r")
        terminal.wait(lambda: "SWITCH_CONTEXT_OK" in terminal.text)
        terminal.snapshot("07-switched-context")
        terminal.paste("/key")
        terminal.send(b"\r")
        terminal.wait(lambda: "隐藏输入" in terminal.text)
        terminal.paste(KEY_UPDATED)
        terminal.send(b"\r")
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste("slow-operation")
        terminal.send(b"\r")
        terminal.wait(lambda: any(r["messages"][-1].get("content") == "slow-operation" for r in REQUESTS))
        terminal.send(b"\x1bOQ")
        terminal.wait(lambda: "请先完成或取消" in terminal.text)
        terminal.snapshot("08-busy-switch-rejected")
        terminal.send(b"\x1b")
        terminal.wait(lambda: "任务已取消" in terminal.text)
        terminal.quit()
        # Process restart + --resume reads the updated B credential from real Keychain.
        if args.restart_binary:
            command[0] = str(args.restart_binary.resolve())
        terminal = Terminal(command + ["--provider", PROVIDER_B, "--model", "fixture-model-b", "--resume", "--select-model"])
        terminal.wait(lambda: "模型 ID" in terminal.text)
        terminal.send(b"\r")
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        assert "隐藏输入" not in terminal.text
        before_help=len(REQUESTS)
        terminal.paste("/help")
        terminal.send(b"\r")
        terminal.wait(lambda: "命令与快捷键" in terminal.text)
        assert len(REQUESTS)==before_help
        terminal.send(b"\x1b")  # Close local help overlay.
        terminal.paste("cold-check")
        terminal.send(b"\r")
        terminal.wait(lambda: "RESTORED_KEY_OK" in terminal.text)
        terminal.snapshot("09-cold-start-restored")
        terminal.quit()
        saved = session.read_text()
        assert all(key not in saved for key in [KEY_A, KEY_B, KEY_UPDATED])
        assert json.loads(saved)["model"] == "fixture-model-b"
        (OUT / "requests.redacted.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "summary.json").write_text(json.dumps({"passed": True, "workspace": str(workspace), "requests": len(REQUESTS), "model_source": "local fixture, not a real model", "checks": ["masked-key", "native-keychain-cold-start", "key-update", "html-file", "markdown-style", "mouse-scroll", "keyboard-scroll", "tools-scroll", "model-switch-context", "busy-rejection", "cancel", "terminal-restoration"]}, indent=2))
        print("TUI acceptance passed: HTML written/validated, scroll/Markdown/model switch, native Keychain update and cold restart.")
    finally:
        if terminal:
            terminal.kill()
        server.shutdown()
        server.server_close()
        if sys.platform == "darwin":
            for provider in [PROVIDER_A, PROVIDER_B]:
                subprocess.run(["security", "delete-generic-password", "-s", "han-agent.api-key", "-a", f"{provider}|{endpoint}"], capture_output=True, check=False)


if __name__ == "__main__":
    main()
