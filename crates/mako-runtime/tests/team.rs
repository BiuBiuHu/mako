//! Agent team end to end with a routing fake model: parallel teammates, file
//! ownership, messages, automatic waiting, task auto-claim and cancellation.
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, MemberStatus, ProgressEvent, RuntimeEvent, RuntimeHandle, RuntimeSnapshot,
    RuntimeStatus, TodoStatus,
};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type CallLog = Arc<Mutex<Vec<(String, Instant, Instant)>>>;
type Script = dyn Fn(&str, &[Message]) -> (u64, Value) + Send + Sync;

/// Routes each request by the agent it comes from (lead or `teammate "x"`).
struct Router {
    script: Box<Script>,
    calls: CallLog,
}

fn who(messages: &[Message]) -> String {
    let system = messages[0].content.as_deref().unwrap_or_default();
    system
        .split("You are teammate \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("lead")
        .to_owned()
}

#[async_trait]
impl ModelProvider for Router {
    async fn complete(&self, messages: &[Message], _: &[Value]) -> Result<Completion> {
        let name = who(messages);
        let (delay, message) = (self.script)(&name, messages);
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(delay)).await;
        self.calls
            .lock()
            .unwrap()
            .push((name, start, Instant::now()));
        Ok(Completion {
            message: serde_json::from_value(message)?,
            usage: Value::Null,
        })
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}})
}
fn tools(calls: Vec<Value>) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":calls})
}
fn text(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}
fn last_user(messages: &[Message]) -> &str {
    messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .and_then(|m| m.content.as_deref())
        .unwrap_or_default()
}
fn tool_results(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| serde_json::from_str(m.content.as_deref().unwrap()).unwrap())
        .collect()
}
fn transcript(messages: &[Message]) -> String {
    messages
        .iter()
        .filter_map(|m| m.content.as_deref())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn finished(runtime: &RuntimeHandle, secs: u64) -> RuntimeSnapshot {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(secs), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if current.status != RuntimeStatus::Running && current.run_id > 0 {
                return current;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .expect("run did not finish in time")
}

fn runtime(dir: &std::path::Path, script: Box<Script>) -> (RuntimeHandle, CallLog) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = Router {
        script,
        calls: calls.clone(),
    };
    let tools = WorkspaceTools::new(
        dir,
        Permissions {
            write: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut agent = Agent::new(Box::new(provider), tools, "test", "test", 20, 1_000_000);
    agent.set_team_mode(true);
    (RuntimeHandle::new(agent), calls)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn teammates_work_in_parallel_and_the_lead_waits_for_them() {
    let temp = tempfile::tempdir().unwrap();
    let script = |name: &str, messages: &[Message]| -> (u64, Value) {
        let results = tool_results(messages);
        let all = transcript(messages);
        match name {
            "lead" => {
                if results.is_empty() {
                    assert!(
                        messages[0]
                            .content
                            .as_deref()
                            .unwrap()
                            .contains("TEAM MODE IS ON")
                    );
                    return (
                        0,
                        tools(vec![
                            call(
                                "s1",
                                "team_spawn",
                                json!({"name":"alpha","prompt":"ALPHA_JOB"}),
                            ),
                            call(
                                "s2",
                                "team_spawn",
                                json!({"name":"beta","prompt":"BETA_JOB"}),
                            ),
                        ]),
                    );
                }
                if all.contains("ALPHA_DONE") && all.contains("BETA_GOT_ALPHA") {
                    return (0, text("ALL_DONE"));
                }
                // Not done yet: the runtime must wait instead of ending the run.
                (0, text("LEAD_INTERIM"))
            }
            "alpha" => match results.len() {
                0 => (
                    300,
                    tools(vec![call(
                        "a1",
                        "write_file",
                        json!({"path":"a.txt","content":"alpha"}),
                    )]),
                ),
                // beta owns b.txt and is still working: refused without executing.
                1 => (
                    300,
                    tools(vec![call(
                        "a2",
                        "write_file",
                        json!({"path":"./B.txt","content":"clobber"}),
                    )]),
                ),
                2 => {
                    let refused = &results[1];
                    assert_eq!(refused["ok"], false, "{refused}");
                    assert!(
                        refused["error"].as_str().unwrap().contains("beta"),
                        "{refused}"
                    );
                    (
                        0,
                        tools(vec![call(
                            "a3",
                            "team_message",
                            json!({"to":"beta","text":"HELLO_FROM_ALPHA"}),
                        )]),
                    )
                }
                _ => (0, text("ALPHA_DONE")),
            },
            "beta" => match results.len() {
                0 => (
                    300,
                    tools(vec![call(
                        "b1",
                        "write_file",
                        json!({"path":"b.txt","content":"beta"}),
                    )]),
                ),
                1 => (600, tools(vec![call("b2", "team_status", json!({}))])),
                _ if all.contains("HELLO_FROM_ALPHA") => (0, text("BETA_GOT_ALPHA")),
                _ => (0, text("BETA_DONE")),
            },
            other => panic!("unexpected agent {other}"),
        }
    };
    let (runtime, calls) = runtime(temp.path(), Box::new(script));
    let mut events = runtime.subscribe();
    runtime.submit("build it").unwrap();
    let snapshot = finished(&runtime, 20).await;
    assert_eq!(
        snapshot.status,
        RuntimeStatus::Completed,
        "{:?}",
        snapshot.last_error
    );
    assert_eq!(snapshot.last_result.unwrap().text, "ALL_DONE");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "alpha"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("b.txt")).unwrap(),
        "beta"
    );

    // The two teammates' first model calls overlapped in time.
    let calls = calls.lock().unwrap();
    let first = |n: &str| calls.iter().find(|c| c.0 == n).unwrap().clone();
    let (a, b) = (first("alpha"), first("beta"));
    assert!(a.1 < b.2 && b.1 < a.2, "teammates ran sequentially");

    // Every teammate is idle once the run ended, and the frontends saw the team.
    let team = snapshot.team.expect("team snapshot");
    assert!(team.members.iter().all(|m| m.status == MemberStatus::Idle));
    let mut seen_messages = Vec::new();
    let mut activity = false;
    while let Ok(envelope) = events.try_recv() {
        if let RuntimeEvent::Progress { event } = envelope.event {
            match event {
                ProgressEvent::TeamMessage { from, to, .. } => seen_messages.push((from, to)),
                ProgressEvent::TeammateActivity { .. } => activity = true,
                _ => {}
            }
        }
    }
    assert!(activity);
    for pair in [
        ("lead", "alpha"),
        ("alpha", "beta"),
        ("alpha", "lead"),
        ("beta", "lead"),
    ] {
        assert!(
            seen_messages
                .iter()
                .any(|(f, t)| f == pair.0 && t == pair.1),
            "{pair:?} missing in {seen_messages:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_teammates_claim_unblocked_tasks_in_order() {
    let temp = tempfile::tempdir().unwrap();
    let fed = Arc::new(Mutex::new(Vec::new()));
    let fed_in_script = fed.clone();
    let script = move |name: &str, messages: &[Message]| -> (u64, Value) {
        let results = tool_results(messages);
        if name == "lead" {
            if results.is_empty() {
                return (
                    0,
                    tools(vec![
                        call("t1", "team_task_create", json!({"title":"one"})),
                        call(
                            "t2",
                            "team_task_create",
                            json!({"title":"two","depends_on":[1]}),
                        ),
                        call("t3", "team_task_create", json!({"title":"three"})),
                        call("s", "team_spawn", json!({"name":"w","prompt":"WARMUP"})),
                    ]),
                );
            }
            let reports = transcript(messages).matches("TASK_DONE").count();
            return (0, text(if reports == 3 { "LEAD_DONE" } else { "WAITING" }));
        }
        let user = last_user(messages);
        if user.contains("WARMUP") {
            return (0, text("warm"));
        }
        let id: u64 = user
            .split("Team task #")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("unexpected prompt {user}"));
        let last = messages.last().unwrap();
        if last.role == "user" {
            fed_in_script.lock().unwrap().push(id);
            (
                0,
                tools(vec![call(
                    &format!("u{id}"),
                    "team_task_update",
                    json!({"id":id,"status":"completed"}),
                )]),
            )
        } else {
            assert_eq!(results.last().unwrap()["ok"], true);
            (0, text(&format!("TASK_DONE {id}")))
        }
    };
    let (runtime, _) = runtime(temp.path(), Box::new(script));
    runtime.submit("work").unwrap();
    let snapshot = finished(&runtime, 20).await;
    assert_eq!(
        snapshot.status,
        RuntimeStatus::Completed,
        "{:?}",
        snapshot.last_error
    );
    assert_eq!(snapshot.last_result.unwrap().text, "LEAD_DONE");
    // #2 waited for #1; nothing was handed out twice.
    assert_eq!(*fed.lock().unwrap(), vec![1, 2, 3]);
    let team = snapshot.team.unwrap();
    assert!(team.tasks.iter().all(|t| t.status == TodoStatus::Completed));
    assert!(
        team.tasks
            .iter()
            .all(|t| t.assignee.as_deref() == Some("w"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_the_lead_stops_teammates_and_keeps_them_for_later() {
    let temp = tempfile::tempdir().unwrap();
    let script = |name: &str, messages: &[Message]| -> (u64, Value) {
        if name == "lead" {
            if tool_results(messages).is_empty() && last_user(messages) == "start" {
                return (
                    0,
                    tools(vec![call(
                        "s",
                        "team_spawn",
                        json!({"name":"slow","prompt":"SLOW"}),
                    )]),
                );
            }
            let all = transcript(messages);
            if all.contains("again") && !all.contains("已发送给 slow") {
                // The interruption report from the cancelled run arrives first.
                assert!(all.contains("本轮被中断"), "{all}");
                return (
                    0,
                    tools(vec![call(
                        "m",
                        "team_message",
                        json!({"to":"slow","text":"FAST"}),
                    )]),
                );
            }
            if transcript(messages).contains("FAST_OK") {
                return (0, text("RESUMED"));
            }
            return (0, text("waiting"));
        }
        if last_user(messages).contains("FAST") {
            // The teammate kept its conversation from the interrupted run.
            assert!(transcript(messages).contains("SLOW"));
            return (0, text("FAST_OK"));
        }
        (30_000, text("never"))
    };
    let (runtime, _) = runtime(temp.path(), Box::new(script));
    let run = runtime.submit("start").unwrap();
    // Let the teammate start its long model call.
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if updates
                .borrow_and_update()
                .team
                .as_ref()
                .is_some_and(|t| t.working() == 1)
            {
                break;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = Instant::now();
    assert!(runtime.cancel(run));
    let snapshot = finished(&runtime, 5).await;
    assert_eq!(snapshot.status, RuntimeStatus::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3));
    let team = snapshot.team.unwrap();
    assert_eq!(team.members[0].status, MemberStatus::Idle);

    // The interrupted teammate is still there and can be given new work.
    runtime.submit("again").unwrap();
    let snapshot = finished(&runtime, 10).await;
    assert_eq!(
        snapshot.status,
        RuntimeStatus::Completed,
        "{:?}",
        snapshot.last_error
    );
    assert_eq!(snapshot.last_result.unwrap().text, "RESUMED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_tools_are_hidden_until_team_mode_and_off_dissolves() {
    let temp = tempfile::tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Vec::<bool>::new()));
    let seen_in_script = seen.clone();
    struct Spy(Arc<Mutex<Vec<bool>>>);
    #[async_trait]
    impl ModelProvider for Spy {
        async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
            let has_team = tools
                .iter()
                .any(|t| t["function"]["name"].as_str().unwrap().starts_with("team_"));
            assert_eq!(
                has_team,
                messages[0]
                    .content
                    .as_deref()
                    .unwrap()
                    .contains("TEAM MODE IS ON")
            );
            self.0.lock().unwrap().push(has_team);
            Ok(Completion {
                message: serde_json::from_value(text("ok"))?,
                usage: Value::Null,
            })
        }
    }
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let agent = Agent::new(Box::new(Spy(seen_in_script)), tools, "t", "t", 4, 1_000_000);
    let runtime = RuntimeHandle::new(agent);
    for prompt in [
        "plain",
        "/team",
        "with team",
        "/team status",
        "/team off",
        "after",
    ] {
        runtime.submit(prompt).unwrap();
        let snapshot = finished(&runtime, 5).await;
        assert_eq!(snapshot.status, RuntimeStatus::Completed, "{prompt}");
        match prompt {
            "/team" => assert!(snapshot.team_mode),
            "/team status" => assert!(
                snapshot
                    .last_result
                    .unwrap()
                    .text
                    .contains("团队模式已开启")
            ),
            "/team off" => assert!(!snapshot.team_mode && snapshot.team.is_none()),
            _ => {}
        }
    }
    assert_eq!(*seen.lock().unwrap(), vec![false, true, false]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_teammate_approvals_are_queued_one_at_a_time() {
    use mako_runtime::ApprovalDecision;
    let temp = tempfile::tempdir().unwrap();
    let script = |name: &str, messages: &[Message]| -> (u64, Value) {
        let results = tool_results(messages);
        match name {
            "lead" if results.is_empty() => (
                0,
                tools(vec![
                    call("s1", "team_spawn", json!({"name":"alpha","prompt":"A"})),
                    call("s2", "team_spawn", json!({"name":"beta","prompt":"B"})),
                ]),
            ),
            "lead" => {
                let all = transcript(messages);
                (
                    0,
                    text(
                        if all.contains("WROTE_alpha") && all.contains("WROTE_beta") {
                            "DONE"
                        } else {
                            "wait"
                        },
                    ),
                )
            }
            member if results.is_empty() => (
                0,
                tools(vec![call(
                    "w",
                    "write_file",
                    json!({"path":format!("{member}.txt"),"content":member}),
                )]),
            ),
            member => {
                assert_eq!(results[0]["ok"], true, "{}", results[0]);
                (0, text(&format!("WROTE_{member}")))
            }
        }
    };
    let calls = Arc::new(Mutex::new(Vec::new()));
    let tools_exec = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut agent = Agent::new(
        Box::new(Router {
            script: Box::new(script),
            calls,
        }),
        tools_exec,
        "test",
        "test",
        20,
        1_000_000,
    );
    agent.set_team_mode(true);
    let runtime = RuntimeHandle::new_interactive(agent);
    let mut events = runtime.subscribe();
    let run = runtime.submit("go").unwrap();
    let mut actors = Vec::new();
    while actors.len() < 2 {
        let envelope = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        if let RuntimeEvent::Progress {
            event: ProgressEvent::ApprovalRequested { request },
        } = envelope.event
        {
            actors.push(request.actor.clone().unwrap());
            // While this prompt is open, the other teammate's request must wait.
            tokio::time::sleep(Duration::from_millis(300)).await;
            while let Ok(next) = events.try_recv() {
                assert!(
                    !matches!(
                        next.event,
                        RuntimeEvent::Progress {
                            event: ProgressEvent::ApprovalRequested { .. }
                        }
                    ),
                    "two approval prompts at once"
                );
            }
            assert!(runtime.approve(run, request.approval_id, ApprovalDecision::AllowOnce));
        }
    }
    actors.sort();
    assert_eq!(actors, ["alpha", "beta"]);
    let snapshot = finished(&runtime, 10).await;
    assert_eq!(snapshot.last_result.unwrap().text, "DONE");
    assert!(temp.path().join("alpha.txt").exists() && temp.path().join("beta.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn goal_waits_for_a_teammate_then_uses_code_mode_to_verify_the_result() {
    let temp = tempfile::tempdir().unwrap();
    let script = |name: &str, messages: &[Message]| {
        let results = tool_results(messages);
        let reply = match (name, results.len()) {
            ("worker", 0) => tools(vec![call(
                "write",
                "write_file",
                json!({"path":"out.txt","content":"verified"}),
            )]),
            ("worker", _) => text("WORKER_FINISHED"),
            ("lead", 0) => tools(vec![call(
                "spawn",
                "team_spawn",
                json!({"name":"worker","prompt":"write out.txt"}),
            )]),
            ("lead", 1) if !transcript(messages).contains("WORKER_FINISHED") => {
                text("Waiting for report")
            }
            ("lead", 1) => tools(vec![call(
                "read",
                "execute_code",
                json!({"code":"return tools.read_file({path:'out.txt'}).text;"}),
            )]),
            ("lead", 2) => {
                assert!(results[1].to_string().contains("verified"), "{results:?}");
                tools(vec![call(
                    "done",
                    "update_goal",
                    json!({"status":"complete","summary":"verified out.txt"}),
                )])
            }
            ("lead", _) => text("Done"),
            _ => panic!("unexpected agent {name}"),
        };
        (0, reply)
    };
    let (runtime, _) = runtime(temp.path(), Box::new(script));
    runtime.submit("/code").unwrap();
    assert!(finished(&runtime, 5).await.code_mode);
    runtime
        .set_goal("write and verify out.txt", &Default::default())
        .unwrap();
    let snapshot = finished(&runtime, 10).await;
    assert_eq!(
        snapshot.status,
        RuntimeStatus::Completed,
        "{:?}",
        snapshot.last_error
    );
    assert_eq!(
        snapshot.goal.unwrap().status,
        mako_runtime::GoalStatus::Complete
    );
    let team = snapshot.team.unwrap();
    assert_eq!(team.members.len(), 1);
    assert_eq!(team.members[0].status, MemberStatus::Idle);
}
