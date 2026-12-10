#!/usr/bin/env python3
"""Real PTY acceptance for the todo list and plan mode; local model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_planning.py --binary dist/mako
"""
import argparse
import json
import os
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/planning-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-planning-key"
WRITERS = {"write_file", "edit_file", "run_command"}
PLAN = "PLAN_STEP_1 新建 plan.txt\nPLAN_STEP_2 验证内容"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        tools = {t["function"]["name"] for t in body.get("tools", [])}
        system = body["messages"][0]["content"]
        user = next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")
        results = [json.loads(m["content"]) for m in body["messages"] if m["role"] == "tool"]
        last = body["messages"][-1]
        call = harness.call
        if user == "plan-task":
            # Plan mode: read-only tool surface and an explicit contract.
            assert "PLAN MODE IS ACTIVE" in system
            assert not tools & WRITERS and "run_subagent" not in tools, tools
            assert {"present_plan", "update_todos", "read_file"} <= tools, tools
            if last["role"] == "user":
                # Investigation through the read-only finders.
                assert {"grep", "glob"} <= tools and "search" not in tools, tools
                message = {"role": "assistant", "content": None, "tool_calls": [
                    call("find-1", "glob", {"pattern": "*.rs"}),
                    call("find-2", "grep", {"pattern": r"fn \w+_marker\(", "glob": "src/**/*.rs", "context": 1}),
                ]}
            elif results[-1].get("result", {}).get("matches") is not None and len(results) == 2:
                found = results[-2]["result"]["files"]
                assert sorted(found) == ["src/deep/b.rs", "src/main.rs"], found
                hits = [(m["path"], m["line"], m["match"]) for m in results[-1]["result"]["matches"]]
                assert ("src/deep/b.rs", 2, True) in hits and ("src/deep/b.rs", 1, False) in hits, hits
                assert all(p != "src/main.rs" or not m for p, _, m in hits), hits
                message = {"role": "assistant", "content": None, "tool_calls": [
                    call("todo-1", "update_todos", {"todos": [
                        {"content": "TODO_INVESTIGATE", "status": "in_progress"},
                        {"content": "TODO_WRITE", "status": "pending"}]}),
                    # Not offered, but a model may still try: must be refused, not executed.
                    call("sneaky", "write_file", {"path": "sneaky.txt", "content": "x"}),
                ]}
            else:
                assert results[-1]["denied"] and results[-2]["ok"], results
                message = {"role": "assistant", "content": None,
                           "tool_calls": [call("plan-1", "present_plan", {"plan": PLAN})]}
        else:
            assert "approved the plan" in user, user
            assert "EXTRA_NOTE" in user
            assert "PLAN MODE IS ACTIVE" not in system
            assert WRITERS <= tools and "present_plan" not in tools, tools
            # The todo list from the planning turn is still in the system prompt.
            assert "TODO_INVESTIGATE" in system
            if last["role"] == "user":
                message = {"role": "assistant", "content": None, "tool_calls": [
                    call("write-1", "write_file", {"path": "plan.txt", "content": "implemented"}),
                    call("todo-2", "update_todos", {"todos": [
                        {"content": "TODO_INVESTIGATE", "status": "completed"},
                        {"content": "TODO_WRITE", "status": "completed"}]}),
                ]}
            else:
                assert results[-2]["ok"] and results[-1]["ok"], results
                message = {"role": "assistant", "content": "COMPLETE_IMPLEMENTATION"}
        data = json.dumps(harness.completion(message), ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "dist/mako"))
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "planning-fixture"
[providers.planning-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "planning-fixture"
api_key_env = "MAKO_PLANNING_FIXTURE_KEY"
''')
    workspace = OUT / f"workspace-{harness.RUN}"
    workspace.mkdir()
    (workspace / "src/deep").mkdir(parents=True)
    (workspace / "src/main.rs").write_text("fn main() {}\n")
    (workspace / "src/deep/b.rs").write_text("// context\nfn found_marker() {}\n")
    session = workspace / "planning.session.json"
    command = [str(Path(args.binary).resolve()), "--config", str(config), "tui",
               "--workspace", str(workspace), "--session", str(session)]
    os.environ["MAKO_PLANNING_FIXTURE_KEY"] = KEY
    terminal = None

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("/plan")
        terminal.wait(lambda: "已进入计划模式" in terminal.text and "计划模式" in terminal.rows[1])
        assert not REQUESTS, "/plan must not call the model"
        terminal.snapshot("01-plan-on")
        submit("plan-task")
        terminal.wait(lambda: "PLAN_STEP_2" in terminal.text and "/approve" in terminal.text)
        assert "权限审批" not in terminal.text
        assert "▶ TODO_INVESTIGATE" in terminal.text and "☐ TODO_WRITE" in terminal.text
        assert not (workspace / "sneaky.txt").exists()
        terminal.snapshot("02-plan-proposed")
        submit("/approve EXTRA_NOTE")
        terminal.wait(lambda: "权限审批" in terminal.text and "工具：write_file" in terminal.text)
        assert "计划模式" not in terminal.rows[1]
        terminal.send(b"1\r")
        terminal.wait(lambda: "COMPLETE_IMPLEMENTATION" in terminal.text)
        assert (workspace / "plan.txt").read_text() == "implemented"
        assert "☑ TODO_WRITE" in terminal.text and "待办 2/2" in terminal.text
        terminal.snapshot("03-implemented")
        saved = json.loads(session.read_text())
        assert [t["status"] for t in saved["todos"]] == ["completed", "completed"]
        terminal.quit()
        # Plan mode is runtime-only; todos survive --resume.
        terminal = harness.Terminal(command + ["--resume"])
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        assert "计划模式" not in terminal.rows[1]
        terminal.quit()
        assert not (workspace / "sneaky.txt").exists()
        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "binary": str(Path(args.binary).resolve()), "requests": len(REQUESTS),
            "checks": ["grep/glob in plan mode", "/plan local toggle", "status bar indicator", "read-only tool surface", "hidden write refused",
                       "todo checklist rendering", "present_plan ends turn", "approve hint", "/approve with note",
                       "write tools restored with approval gate", "todos persisted", "plan mode not persisted"]},
            ensure_ascii=False, indent=2))
        print(f"PASS: plan mode PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_PLANNING_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
