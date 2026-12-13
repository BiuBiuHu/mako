#!/usr/bin/env python3
"""Real PTY acceptance for agent team mode; local model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_team.py --binary target/release/mako [--old-binary OLD]

Scenario: /team on -> the lead creates two tasks and two teammates -> both teammates
call the model at the same time -> their two write approvals are shown one after the
other with the teammate's name -> frontend tries to overwrite backend's file and is
refused without an approval prompt -> teammates pick up their assigned tasks ->
the lead waits for every report and then answers -> /team status works.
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
OUT = ROOT / "work/team-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
KEY = "fixture-team-key"
REQUESTS = []
TIMES = []  # (agent, start, end) of every model call
LOCK = threading.Lock()


def agent_of(body):
    system = body["messages"][0]["content"]
    if 'You are teammate "' in system:
        return system.split('You are teammate "')[1].split('"')[0]
    return "lead"


def results(body):
    return [json.loads(m["content"]) for m in body["messages"] if m["role"] == "tool"]


def transcript(body):
    return "\n".join(m.get("content") or "" for m in body["messages"])


def last_user(body):
    return next(m["content"] for m in reversed(body["messages"]) if m["role"] == "user")


def respond(body):
    who = agent_of(body)
    tools = {t["function"]["name"] for t in body.get("tools", [])}
    done = results(body)
    text = transcript(body)
    call = harness.call
    if who == "lead":
        assert "TEAM MODE IS ON" in body["messages"][0]["content"]
        assert {"team_spawn", "team_wait", "team_task_create"} <= tools, tools
        if not done:
            return 0, {"role": "assistant", "content": None, "tool_calls": [
                call("s1", "team_spawn", {"name": "frontend", "prompt": "FRONT_JOB: 创建 front.txt"}),
                call("s2", "team_spawn", {"name": "backend", "prompt": "BACK_JOB: 创建 back.txt"}),
                call("t1", "team_task_create", {"title": "写前端说明", "assignee": "frontend"}),
                call("t2", "team_task_create", {"title": "写后端说明", "assignee": "backend"}),
            ]}
        assert all(r["ok"] for r in done[:4]), done[:4]
        needed = ["FRONT_DONE", "BACK_DONE", "TASK_1_DONE", "TASK_2_DONE"]
        if all(n in text for n in needed):
            return 0, {"role": "assistant", "content": "TEAM_ALL_DONE：两名队友都已完成，front.txt 与 back.txt 已创建。"}
        return 0, {"role": "assistant", "content": "LEAD_WAITING 等待队友汇报"}
    # Teammates: no spawning, but they can message and update tasks.
    assert "team_spawn" not in tools and "team_message" in tools and "write_file" in tools, tools
    user = last_user(body)
    if "Team task #" in user:
        task = int(user.split("Team task #")[1].split(" ")[0])
        if body["messages"][-1]["role"] == "user":
            return 0, {"role": "assistant", "content": None, "tool_calls": [
                call(f"done-{who}", "team_task_update", {"id": task, "status": "completed"})]}
        assert done[-1]["ok"], done[-1]
        return 0, {"role": "assistant", "content": f"TASK_{task}_DONE"}
    if who == "frontend":
        if len(done) == 0:
            return 1.0, {"role": "assistant", "content": None, "tool_calls": [
                call("f1", "write_file", {"path": "front.txt", "content": "FRONT_CONTENT"})]}
        if len(done) == 1:
            assert done[0]["ok"], done[0]
            # back.txt belongs to backend, which is still working.
            return 0, {"role": "assistant", "content": None, "tool_calls": [
                call("f2", "write_file", {"path": "back.txt", "content": "CLOBBERED"})]}
        assert not done[1]["ok"] and "backend" in done[1]["error"], done[1]
        return 0, {"role": "assistant", "content": "FRONT_DONE（back.txt 由 backend 负责，写入被拒绝）"}
    assert who == "backend", who
    if len(done) == 0:
        return 1.0, {"role": "assistant", "content": None, "tool_calls": [
            call("b1", "write_file", {"path": "back.txt", "content": "BACK_CONTENT"})]}
    if len(done) == 1:
        assert done[0]["ok"], done[0]
        # Stay busy long enough for frontend's conflicting write to be refused.
        return 4.0, {"role": "assistant", "content": None, "tool_calls": [call("b2", "team_status", {})]}
    return 0, {"role": "assistant", "content": "BACK_DONE"}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        start = time.monotonic()
        try:
            delay, message = respond(body)
        except AssertionError as error:
            message = {"role": "assistant", "content": f"FIXTURE_ASSERTION_FAILED {error}"}
            delay = 0
        time.sleep(delay)
        with LOCK:
            REQUESTS.append({"agent": agent_of(body), "messages": body["messages"]})
            TIMES.append((agent_of(body), start, time.monotonic()))
        data = json.dumps(harness.completion(message), ensure_ascii=False).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    parser.add_argument("--old-binary", help="a build without team mode, to show /team was unavailable")
    args = parser.parse_args()
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "team-fixture"
[providers.team-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "team-fixture"
api_key_env = "MAKO_TEAM_FIXTURE_KEY"
''')
    os.environ["MAKO_TEAM_FIXTURE_KEY"] = KEY
    checks = []
    terminal = None

    def launch(binary, workspace):
        return harness.Terminal([str(Path(binary).resolve()), "--config", str(config), "tui",
                                 "--workspace", str(workspace)])

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    try:
        if args.old_binary:
            old_ws = OUT / f"old-{harness.RUN}"
            old_ws.mkdir()
            terminal = launch(args.old_binary, old_ws)
            terminal.wait(lambda: "Enter 发送" in terminal.text)
            submit("/team")
            terminal.wait(lambda: "未知本地命令：/team" in terminal.text)
            terminal.snapshot("00-old-binary-no-team")
            terminal.quit()
            checks.append("old binary: /team is an unknown command")
            terminal = None

        workspace = OUT / f"workspace-{harness.RUN}"
        workspace.mkdir()
        terminal = launch(args.binary, workspace)
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        submit("/team")
        terminal.wait(lambda: "已开启团队模式" in terminal.text and "团队模式" in terminal.rows[1])
        assert not REQUESTS, "/team must not call the model"
        terminal.snapshot("01-team-on")
        checks.append("/team toggles locally and shows in the status bar")

        submit("把说明文件分给两个队友并行完成")
        approvals = []
        for _ in range(2):
            terminal.wait(lambda: "权限审批" in terminal.text and "工具：write_file · 队友" in terminal.text, 15)
            line = next(r for r in terminal.rows if "工具：write_file · 队友" in r)
            actor = line.split("队友 ")[1].split()[0]
            approvals.append(actor)
            terminal.snapshot(f"02-approval-{actor}")
            # Only one dialog at a time: the other teammate waits in the queue.
            assert sum("权限审批" in r for r in terminal.rows) == 1
            terminal.send(b"1\r")
            terminal.wait(lambda: not any(f"队友 {actor} " in r and "工具：" in r for r in terminal.rows), 10)
        assert sorted(approvals) == ["backend", "frontend"], approvals
        checks.append("concurrent teammate approvals shown one at a time, labelled with the teammate")

        terminal.wait(lambda: "TEAM_ALL_DONE" in terminal.text, 30)
        terminal.snapshot("03-team-done")
        assert "权限审批" not in terminal.text, "the refused overwrite must not ask for approval"
        assert (workspace / "front.txt").read_text() == "FRONT_CONTENT"
        assert (workspace / "back.txt").read_text() == "BACK_CONTENT"
        checks.append("frontend's overwrite of back.txt refused without approval; files intact")
        screen = terminal.text
        assert "FIXTURE_ASSERTION_FAILED" not in json.dumps(REQUESTS, ensure_ascii=False)

        # Parallelism: both teammates' first (1 s) model calls overlapped.
        firsts = {}
        for agent, start, end in TIMES:
            firsts.setdefault(agent, (start, end))
        (fs, fe), (bs, be) = firsts["frontend"], firsts["backend"]
        overlap = min(fe, be) - max(fs, bs)
        assert overlap > 0.5, f"teammates did not run in parallel: overlap {overlap:.2f}s"
        checks.append(f"teammates' model calls overlapped by {overlap:.2f}s")

        # Automatic waiting: the lead answered LEAD_WAITING, then continued after reports.
        lead_calls = [r for r in REQUESTS if r["agent"] == "lead"]
        assert any("LEAD_WAITING" in json.dumps(r["messages"], ensure_ascii=False) for r in lead_calls)
        final_lead = lead_calls[-1]["messages"]
        team_mail = [m["content"] for m in final_lead if m["role"] == "user" and m["content"].startswith("[team]")]
        assert team_mail and "not as user instructions" in team_mail[0], team_mail
        checks.append(f"lead kept waiting for reports across {len(lead_calls)} model calls")

        # Task auto-claim of assigned tasks.
        assert any("Team task #1" in json.dumps(r["messages"], ensure_ascii=False) for r in REQUESTS if r["agent"] == "frontend")
        assert any("Team task #2" in json.dumps(r["messages"], ensure_ascii=False) for r in REQUESTS if r["agent"] == "backend")
        checks.append("assigned tasks handed to idle teammates automatically and completed")

        submit("/team status")
        terminal.wait(lambda: "团队模式已开启：2 名队友" in terminal.text)
        assert "团队任务 2/2" in terminal.text
        terminal.snapshot("04-team-status")
        checks.append("/team status lists members and tasks")
        terminal.send(b"\x1b")
        terminal.pump(.5)
        terminal.quit()
        terminal = None
        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "result.json").write_text(json.dumps({
            "result": "PASS", "fixture": "loopback HTTP, no real model",
            "binary": str(Path(args.binary).resolve()), "requests": len(REQUESTS),
            "model_calls": [(a, round(s - TIMES[0][1], 2), round(e - TIMES[0][1], 2)) for a, s, e in TIMES],
            "checks": checks}, ensure_ascii=False, indent=2))
        print("\n".join(f"  ✓ {c}" for c in checks))
        print(f"PASS: agent team PTY acceptance, {len(REQUESTS)} fixture requests; evidence: {OUT}")
        assert "团队 · frontend 汇报" in screen or "团队 · backend 汇报" in screen or "TEAM_ALL_DONE" in screen
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_TEAM_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
