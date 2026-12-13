#!/usr/bin/env python3
"""Real PTY acceptance for image input (docs/image-input/04-engineering/technical-design.md).

A loopback OpenAI-compatible fixture records every request body. The real
`mako` binary runs in a PTY:
  A. vision model: a pasted (dragged) image path and a Ctrl+V clipboard image
     are attached, Backspace removes one, the request carries `image_url` data
     URLs whose bytes match the files, the model's `view_image` call adds the
     image as the next user message, the session stores references only.
  B. text-only model: attaching is refused with a hint; no `view_image` tool.
  C. `mako run --image`, both models.
Mock the clipboard reader on PATH so the test never reads a personal clipboard.
Run: work/qa-venv/bin/python scripts/acceptance_image_input.py --binary target/release/mako
"""
import argparse
import base64
import json
import os
import stat
import struct
import sys
import subprocess
import threading
import zlib
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/image-input-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
KEY = "fixture-image-key"
REQUESTS = []
REPLIES = []
LOCK = threading.Lock()


def png(width, height, rgb):
    """A real, decodable PNG so the bytes look like what users paste."""
    raw = b"".join(b"\0" + bytes(rgb) * width for _ in range(height))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


SHOT, CLIP, UI = png(40, 20, (200, 30, 30)), png(16, 16, (30, 200, 30)), png(64, 32, (30, 30, 200))


def data_url(data):
    return "data:image/png;base64," + base64.b64encode(data).decode()


def text(content):
    return {"role": "assistant", "content": content}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        with LOCK:
            REQUESTS.append(body)
            reply = REPLIES.pop(0) if REPLIES else text("FIXTURE_DEFAULT")
        finish = "tool_calls" if reply.get("tool_calls") else "stop"
        payload = json.dumps({"choices": [{"message": reply, "finish_reason": finish}],
                              "usage": {"prompt_tokens": 50, "completion_tokens": 5}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def images_of(message):
    content = message.get("content")
    if not isinstance(content, list):
        return []
    return [part["image_url"]["url"] for part in content if part["type"] == "image_url"]


def tool_names(body):
    return [t["function"]["name"] for t in body.get("tools") or []]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    binary = str(Path(args.binary).resolve())
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    url = f"http://127.0.0.1:{server.server_port}/v1"
    config.write_text(f'''default_provider = "vision"
[providers.vision]
base_url = "{url}"
model = "qwen4-max"
streaming = false
api_key_env = "MAKO_IMAGE_FIXTURE_KEY"
[providers.textonly]
base_url = "{url}"
model = "text-only-model"
streaming = false
api_key_env = "MAKO_IMAGE_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    (workspace / "docs").mkdir(parents=True)
    (workspace / "docs/ui.png").write_bytes(UI)
    outside = OUT / f"drop-{harness.RUN}"
    outside.mkdir()
    shot = outside / "my shot.png"  # a space, as in real screenshot names
    shot.write_bytes(SHOT)
    fakebin = OUT / f"bin-{harness.RUN}"
    fakebin.mkdir()
    (fakebin / "clip.png").write_bytes(CLIP)
    xclip = fakebin / "xclip"
    xclip.write_text(f'#!/bin/sh\ncase "$*" in *image/png*) cat "{fakebin}/clip.png";; *) exit 1;; esac\n')
    xclip.chmod(xclip.stat().st_mode | stat.S_IEXEC)
    if sys.platform == "darwin":
        osascript = fakebin / "osascript"
        osascript.write_text(f'''#!{sys.executable}
import sys
from pathlib import Path
target = Path(sys.argv[2].split('"')[1])
assert target.suffix == ".png" and target.is_file() and target.stat().st_size == 0
target.write_bytes(Path(__file__).with_name("clip.png").read_bytes())
''')
        osascript.chmod(0o700)
    os.environ["MAKO_IMAGE_FIXTURE_KEY"] = KEY
    os.environ.pop("WAYLAND_DISPLAY", None)
    session = workspace / ".mako/sessions/img.session.json"

    def tui(provider, session_args):
        return ["/usr/bin/env", f"PATH={fakebin}:/usr/bin:/bin", binary, "--config", str(config), "tui",
                "--provider", provider, "--workspace", str(workspace), *session_args]

    checks = []
    terminal = None
    try:
        # ---- A. vision model in the TUI ------------------------------------
        terminal = harness.Terminal(tui("vision", ["--session", str(session)]))
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        # Dragging a file into a terminal pastes its escaped path.
        terminal.paste(str(shot).replace(" ", "\\ "))
        terminal.wait(lambda: "[1] my shot.png 1 KB" in terminal.text)
        assert str(shot) not in terminal.text, "path was inserted as text"
        terminal.send(b"\x16")  # Ctrl+V
        terminal.wait(lambda: "[2] clipboard.png 1 KB" in terminal.text)
        terminal.send(b"\x7f")  # Backspace on an empty input removes the last image
        terminal.wait(lambda: "[2]" not in terminal.text)
        terminal.send(b"\x1bv")  # Alt+V, the Windows Terminal friendly binding
        terminal.wait(lambda: "[2] clipboard.png" in terminal.text)
        terminal.snapshot("01-attached")
        checks.append("dragged path and Ctrl+V/Alt+V attach; Backspace removes the last image")

        REPLIES.extend([
            {"role": "assistant", "content": None, "tool_calls": [harness.call("c1", "view_image", {"path": "docs/ui.png"})]},
            text("IMAGE_DONE 红色截图、绿色剪贴板图和蓝色设计稿都看到了"),
        ])
        terminal.paste("这几张图里是什么")
        terminal.send(b"\r")
        terminal.wait(lambda: "IMAGE_DONE" in terminal.text, 20)
        first, second = REQUESTS[0], REQUESTS[1]
        user = first["messages"][-1]
        assert user["content"][0] == {"type": "text", "text": "这几张图里是什么"}, user
        assert images_of(user) == [data_url(SHOT), data_url(CLIP)], "attached bytes differ"
        assert "mako_images" not in json.dumps(first), "internal field leaked to the API"
        assert "view_image" in tool_names(first)
        checks.append("request 1: text + 2 image_url parts, bytes identical to the files")
        tool_msg, image_msg = second["messages"][-2], second["messages"][-1]
        assert tool_msg["role"] == "tool" and "已加载图片 docs/ui.png" in tool_msg["content"], tool_msg
        assert image_msg["role"] == "user" and images_of(image_msg) == [data_url(UI)], image_msg
        assert images_of(second["messages"][-4]) == [data_url(SHOT), data_url(CLIP)], "history lost images"
        checks.append("view_image: tool result + following user message with the image")
        screen = terminal.text
        assert "[图片] my shot.png" in screen and "[图片] clipboard.png" in screen, screen
        assert "[1]" not in screen, "attachments not cleared after sending"
        terminal.snapshot("02-answered")

        # /image attaches a workspace file; quitting keeps the session.
        terminal.paste("/image docs/ui.png")
        terminal.send(b"\r")
        terminal.wait(lambda: "[1] ui.png" in terminal.text)
        checks.append("/image attaches a workspace file")
        terminal.quit()
        terminal = None

        saved = session.read_text()
        assert "mako_images" in saved and "base64" not in saved and len(saved) < 20000
        stored = sorted(p.name for p in (workspace / ".mako/images").iterdir())
        assert len(stored) == 3 and all(n.endswith(".png") for n in stored), stored
        checks.append(f"session {len(saved)} bytes holds references; 3 images in .mako/images")

        # Resume: the old images are sent again.
        before = len(REQUESTS)
        terminal = harness.Terminal(tui("vision", ["--session", str(session), "--resume"]))
        terminal.wait(lambda: "Enter 发送" in terminal.text and "[图片] my shot.png" in terminal.text)
        REPLIES.append(text("RESUMED_OK"))
        terminal.paste("还记得第一张图吗")
        terminal.send(b"\r")
        terminal.wait(lambda: "RESUMED_OK" in terminal.text, 20)
        resumed = REQUESTS[before]
        assert data_url(SHOT) in json.dumps(resumed) and data_url(UI) in json.dumps(resumed)
        checks.append("resumed session re-sends stored images")
        terminal.quit()
        terminal = None

        # ---- B. text-only model ---------------------------------------------
        before = len(REQUESTS)
        terminal = harness.Terminal(tui("textonly", []))
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.paste(str(shot))
        terminal.wait(lambda: "不支持图片输入" in terminal.text)
        terminal.snapshot("03-refused")
        terminal.send(b"\x16")
        terminal.wait(lambda: "不支持图片输入" in terminal.text)
        assert "[1]" not in terminal.text
        REPLIES.append(text("TEXT_ONLY_OK"))
        terminal.send(b"\x15")  # Ctrl+U
        terminal.paste("hi")
        terminal.send(b"\r")
        terminal.wait(lambda: "TEXT_ONLY_OK" in terminal.text, 20)
        assert "view_image" not in tool_names(REQUESTS[before])
        assert "image_url" not in json.dumps(REQUESTS[before])
        checks.append("text-only model: attach refused with hint, no view_image tool")
        terminal.quit()
        terminal = None

        # ---- C. mako run --image ------------------------------------------
        before = len(REQUESTS)
        REPLIES.append(text("RUN_IMAGE_OK"))
        env = {**os.environ, "PATH": "/usr/bin:/bin"}
        run = subprocess.run([binary, "--config", str(config), "run", "--workspace", str(workspace),
                              "--image", str(shot), "描述这张图"], capture_output=True, text=True, env=env, timeout=30)
        assert run.returncode == 0 and "RUN_IMAGE_OK" in run.stdout, run
        assert images_of(REQUESTS[before]["messages"][-1]) == [data_url(SHOT)]
        assert not (workspace / ".mako/images" / "unused").exists()
        refused = subprocess.run([binary, "--config", str(config), "run", "--provider", "textonly",
                                  "--workspace", str(workspace), "--image", str(shot), "x"],
                                 capture_output=True, text=True, env=env, timeout=30)
        assert refused.returncode != 0 and "不支持图片输入" in refused.stderr, refused
        assert len(REQUESTS) == before + 1, "refused run still called the model"
        bad = subprocess.run([binary, "--config", str(config), "run", "--workspace", str(workspace),
                              "--image", str(config), "x"], capture_output=True, text=True, env=env, timeout=30)
        assert bad.returncode != 0 and "不是支持的图片格式" in bad.stderr, bad
        checks.append("run --image sends the image; refused for text-only models and non-images")

        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "requests": len(REQUESTS),
                                                      "checks": checks}, ensure_ascii=False, indent=2))
        print(f"PASS: image input PTY acceptance, {len(REQUESTS)} requests")
        for check in checks:
            print("  -", check)
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_IMAGE_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
