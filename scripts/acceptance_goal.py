#!/usr/bin/env python3
"""Real PTY + headless acceptance for goal mode (/goal); local model fixture, no paid API.
Run: work/qa-venv/bin/python scripts/acceptance_goal.py --binary target/release/mako
"""
import argparse
import json
import os
import re
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler
from pathlib import Path

import acceptance_tui as harness

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "work/goal-acceptance"
OUT.mkdir(parents=True, exist_ok=True)
harness.OUT = OUT
REQUESTS = []
KEY = "fixture-goal-key"
WORKSPACE = OUT / f"workspace-{harness.RUN}"
# objective marker -> (file prefix, files needed before completion, seconds per request)
GOALS = {
    "GOAL_FILES": ("a", 3, 0),
    "GOAL_ASK": ("q", 1, 0),
    "GOAL_BUDGET": ("c", 9, 0),
    "GOAL_SLOW": ("s", 9, 1.5),
    "GOAL_HEADLESS": ("h", 2, 0),
}


def active_goal(system):
    match = re.search(r"ACTIVE GOAL.*?<objective>\n(.*?)\n</objective>", system, re.S)
    if not match:
        return None
    return next((name for name in GOALS if name in match.group(1)), None)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"] == f"Bearer {KEY}"
        REQUESTS.append(body)
        messages = body["messages"]
        system = messages[0]["content"]
        tools = {t["function"]["name"] for t in body.get("tools", [])}
        last = messages[-1]
        users = [m["content"] for m in messages if m["role"] == "user"]
        goal = active_goal(system)
        call = harness.call
        if users and users[-1].startswith("[Mako goal budget]"):
            # Wrap-up: no tools at all, not even an empty list with tool_choice.
            assert "tools" not in body and "tool_choice" not in body, body.keys()
            assert "ACTIVE GOAL" not in system
            message = {"role": "assistant", "content": "BUDGET_SUMMARY 已写 c1、c2，剩余 c3..c9"}
        elif goal is None:
            assert "update_goal" not in tools, tools
            message = {"role": "assistant", "content": "PLAIN_REPLY"}
        else:
            assert "update_goal" in tools, tools
            prefix, needed, delay = GOALS[goal]
            time.sleep(delay)
            if last["role"] == "user":
                assert last["content"].startswith("[Mako goal"), last["content"][:80]
                if goal == "GOAL_ASK" and not any("The user resumed the goal." in u for u in users):
                    # Turn without tools: the runtime must pause instead of spinning.
                    message = {"role": "assistant", "content": "QUESTION_WHICH_NAME？请告诉我文件名。"}
                else:
                    missing = [i for i in range(1, needed + 1) if not (WORKSPACE / f"{prefix}{i}.txt").exists()]
                    if missing:
                        name = f"{prefix}{missing[0]}.txt"
                        message = {"role": "assistant", "content": None,
                                   "tool_calls": [call(f"w-{name}-{len(REQUESTS)}", "write_file", {"path": name, "content": goal})]}
                    else:
                        message = {"role": "assistant", "content": None, "tool_calls": [call(
                            f"g-{len(REQUESTS)}", "update_goal",
                            {"status": "complete", "summary": f"EVIDENCE {prefix}1..{prefix}{needed} 均已存在"})]}
            else:
                result = json.loads(last["content"])
                assert result["ok"], result
                if "目标已标记为完成" in result.get("result", ""):
                    message = {"role": "assistant", "content": f"{goal}_DONE"}
                else:
                    message = {"role": "assistant", "content": f"WROTE_ONE_FILE {goal}"}
        data = json.dumps(harness.completion(message), ensure_ascii=False).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(ROOT / "target/release/mako"))
    args = parser.parse_args()
    binary = str(Path(args.binary).resolve())
    server = harness.Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = OUT / "config.toml"
    config.write_text(f'''default_provider = "goal-fixture"
[providers.goal-fixture]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "goal-fixture"
api_key_env = "MAKO_GOAL_FIXTURE_KEY"
streaming = false
''')
    WORKSPACE.mkdir()
    session = WORKSPACE / "goal.session.json"
    command = [binary, "--config", str(config), "tui", "--workspace", str(WORKSPACE),
               "--session", str(session), "--allow-write"]
    os.environ["MAKO_GOAL_FIXTURE_KEY"] = KEY
    terminal = None
    checks = []

    def submit(text):
        terminal.paste(text)
        terminal.send(b"\r")

    def saved_goal():
        return json.loads(session.read_text()).get("goal")

    try:
        terminal = harness.Terminal(command)
        terminal.wait(lambda: "Enter 发送" in terminal.text)

        # 1. Multi-turn goal that completes with evidence.
        submit("/goal 依次创建 a1.txt a2.txt a3.txt GOAL_FILES")
        terminal.wait(lambda: "GOAL_FILES_DONE" in terminal.text and "目标已完成" in terminal.text, 20)
        assert all((WORKSPACE / f"a{i}.txt").exists() for i in (1, 2, 3))
        assert "自动继续第 2/20 轮" in terminal.text or "自动继续第 4/20 轮" in terminal.text, terminal.text
        assert "EVIDENCE a1..a3" in terminal.text
        # Non-streamed answers of intermediate turns are shown too.
        assert "WROTE_ONE_FILE GOAL_FILES" in terminal.text
        goal = saved_goal()
        assert goal["status"] == "complete" and goal["total_turns"] == 4, goal
        goal_requests = [r for r in REQUESTS if active_goal(r["messages"][0]["content"]) == "GOAL_FILES"]
        continuations = [r for r in goal_requests if r["messages"][-1]["role"] == "user"
                         and r["messages"][-1]["content"].startswith("[Mako goal continuation]")]
        assert len(continuations) == 3, len(continuations)
        assert "Turn 4/20" in continuations[-1]["messages"][-1]["content"]
        terminal.snapshot("01-goal-complete")
        checks += ["/goal starts at once", "4 automatic turns", "continuation prompt delivered", "update_goal complete with evidence",
                   "completion shown in TUI", "goal persisted as complete"]

        # 2. A turn without tool calls pauses; /goal shows status; /goal resume continues.
        submit("/goal GOAL_ASK 写一个文件")
        terminal.wait(lambda: "QUESTION_WHICH_NAME" in terminal.text and "目标已暂停" in terminal.text)
        assert "没有执行任何操作" in terminal.text
        assert "目标已暂停" in terminal.rows[1], terminal.rows[1]
        assert saved_goal()["status"] == "paused"
        terminal.snapshot("02-idle-turn-paused")
        before = len(REQUESTS)
        submit("/goal")
        terminal.wait(lambda: "# 目标" in terminal.text or "状态：已暂停" in terminal.text)
        assert "状态：已暂停" in terminal.text and "/goal resume" in terminal.text
        assert len(REQUESTS) == before, "/goal status must not call the model"
        terminal.snapshot("03-goal-status")
        terminal.send(b"\x1b")
        submit("/goal resume")
        terminal.wait(lambda: "GOAL_ASK_DONE" in terminal.text)
        assert (WORKSPACE / "q1.txt").exists()
        assert saved_goal()["status"] == "complete"
        checks += ["idle turn auto-pauses", "status bar shows paused goal", "/goal status popup (no model call)", "/goal resume"]

        # 3. Turn budget: wrap-up without tools, then budget_limited.
        submit("/goal --turns 2 GOAL_BUDGET 写 c1..c9")
        terminal.wait(lambda: "BUDGET_SUMMARY" in terminal.text and "目标预算用尽" in terminal.text, 20)
        assert (WORKSPACE / "c2.txt").exists() and not (WORKSPACE / "c3.txt").exists()
        goal = saved_goal()
        assert goal["status"] == "budget_limited" and goal["turns"] == 2, goal
        terminal.snapshot("04-budget-wrap-up")
        checks += ["--turns budget", "toolless wrap-up request", "budget_limited persisted"]

        # 4. /goal pause while running stops after the current turn.
        submit("/goal GOAL_SLOW 慢慢写 s 文件")
        terminal.wait(lambda: "目标 1/20 轮" in terminal.rows[1], 8)
        terminal.snapshot("05-running-status-bar")
        submit("/goal pause")
        terminal.wait(lambda: "本轮结束后暂停" in terminal.text)
        terminal.wait(lambda: "按你的要求暂停" in terminal.text, 15)
        assert (WORKSPACE / "s1.txt").exists() and not (WORKSPACE / "s2.txt").exists()
        assert saved_goal()["status"] == "paused"
        terminal.snapshot("06-paused-after-turn")
        checks += ["status bar turn counter while running", "/goal pause accepted while running", "pause after current turn"]

        # 5. Esc interrupts a resumed goal at once and pauses it.
        submit("/goal resume")
        terminal.wait(lambda: "目标 1/20 轮" in terminal.rows[1], 8)
        time.sleep(0.3)
        terminal.send(b"\x1b")
        terminal.wait(lambda: "已中断" in terminal.text and "目标已暂停" in terminal.rows[1], 10)
        assert not (WORKSPACE / "s2.txt").exists()
        goal = saved_goal()
        assert goal["status"] == "paused" and "已中断" in goal["note"], goal
        terminal.snapshot("07-esc-interrupt")
        checks += ["Esc interrupts goal", "interrupted goal saved as paused"]
        terminal.quit()

        # 6. --resume restores the goal without running it.
        before = len(REQUESTS)
        terminal = harness.Terminal(command + ["--resume"])
        terminal.wait(lambda: "Enter 发送" in terminal.text)
        terminal.pump(1)
        assert "目标已暂停" in terminal.rows[1], terminal.rows[1]
        assert "目标模式（自动）" in terminal.text
        assert len(REQUESTS) == before, "a resumed session must not start the goal by itself"
        submit("/goal clear")
        terminal.wait(lambda: "目标已清除" in terminal.text)
        assert "目标" not in terminal.rows[1]
        assert "goal" not in json.loads(session.read_text())
        terminal.snapshot("08-resume-and-clear")
        terminal.quit()
        checks += ["--resume keeps paused goal, no auto-run", "history labels goal messages", "/goal clear"]

        # 7. Headless: mako run --goal.
        env = dict(os.environ, PATH="/usr/bin:/bin")
        run = subprocess.run([binary, "--config", str(config), "run", "--workspace", str(WORKSPACE),
                              "--allow-write", "--json", "--goal", "GOAL_HEADLESS 写 h1 h2"],
                             capture_output=True, text=True, env=env, timeout=60)
        assert run.returncode == 0, run.stderr
        output = json.loads(run.stdout)
        assert output["goal"]["status"] == "complete" and output["text"] == "GOAL_HEADLESS_DONE", output
        assert "[目标] 第 2/20 轮" in run.stderr, run.stderr
        (OUT / "headless.json").write_text(run.stdout)
        failed = subprocess.run([binary, "--config", str(config), "run", "--workspace", str(WORKSPACE),
                                 "--allow-write", "--goal", "--goal-turns", "1", "GOAL_BUDGET 写 c1..c9"],
                                capture_output=True, text=True, env=env, timeout=60)
        assert failed.returncode == 1 and "目标未完成" in failed.stderr, failed.stderr
        (OUT / "headless-budget.txt").write_text(failed.stdout + "\n---\n" + failed.stderr)
        checks += ["run --goal --json completes", "run --goal exits non-zero when not achieved"]

        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        (OUT / "result.json").write_text(json.dumps({"result": "PASS", "fixture": "loopback HTTP, no real model",
            "binary": binary, "requests": len(REQUESTS), "checks": checks}, ensure_ascii=False, indent=2))
        print(f"PASS: goal mode acceptance, {len(checks)} checks, {len(REQUESTS)} fixture requests; evidence: {OUT}")
    except Exception:
        if terminal is not None:
            terminal.snapshot("failure")
        (OUT / "requests.json").write_text(json.dumps(REQUESTS, ensure_ascii=False, indent=2))
        raise
    finally:
        if terminal is not None:
            terminal.kill()
        server.shutdown()
        os.environ.pop("MAKO_GOAL_FIXTURE_KEY", None)


if __name__ == "__main__":
    main()
