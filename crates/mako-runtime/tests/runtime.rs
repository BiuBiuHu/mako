use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, RuntimeCommand, RuntimeEvent, RuntimeHandle, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus, Session,
};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, ToolExecutor, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

struct Scripted(Mutex<VecDeque<Message>>);
#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, _: &[Message], _: &[Value]) -> Result<Completion> {
        Ok(Completion {
            message: self.0.lock().unwrap().pop_front().unwrap(),
            usage: Value::Null,
        })
    }
}
fn scripted(messages: Vec<Value>) -> Box<dyn ModelProvider> {
    Box::new(Scripted(Mutex::new(
        messages
            .into_iter()
            .map(|v| serde_json::from_value(v).unwrap())
            .collect(),
    )))
}

async fn finished(runtime: &RuntimeHandle) -> RuntimeSnapshot {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if current.status != RuntimeStatus::Running {
                return current;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn serializable_commands_deliver_ordered_events_to_multiple_frontends() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let agent = Agent::new(
        scripted(vec![json!({"role":"assistant","content":"完成"})]),
        tools,
        "test",
        "test",
        2,
        100_000,
    );
    let runtime = RuntimeHandle::new(agent);
    let mut tui = runtime.subscribe();
    let mut gui = runtime.subscribe();
    let command = serde_json::from_value(json!({"type":"submit","prompt":"测试"})).unwrap();
    let reply = runtime.dispatch(command).await.unwrap();
    assert!(matches!(reply, RuntimeReply::Started { run_id: 1 }));
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Completed);
    assert_eq!(snapshot.last_result.unwrap().text, "完成");
    let mut types = vec![];
    while let Ok(event) = tui.try_recv() {
        let other = gui.try_recv().unwrap();
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::to_value(other).unwrap()
        );
        types.push(event);
    }
    assert!(matches!(types[0].event, RuntimeEvent::Started { .. }));
    assert!(matches!(
        types.last().unwrap().event,
        RuntimeEvent::Completed { .. }
    ));
    for (index, event) in types.iter().enumerate() {
        assert_eq!(event.sequence, index as u64 + 1);
    }
    runtime.shutdown().await;
    assert_eq!(runtime.snapshot().status, RuntimeStatus::Closed);
    assert!(runtime.submit("no").is_err());
}

struct WaitingProvider;
#[async_trait]
impl ModelProvider for WaitingProvider {
    async fn complete(&self, _: &[Message], _: &[Value]) -> Result<Completion> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn busy_submission_and_stale_cancel_are_rejected_and_shutdown_cleans_up() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let runtime = RuntimeHandle::new(Agent::new(
        Box::new(WaitingProvider),
        tools,
        "test",
        "test",
        2,
        100_000,
    ));
    let id = runtime.submit("wait").unwrap();
    assert!(runtime.submit("second").is_err());
    assert!(!runtime.cancel(id + 1));
    assert!(runtime.cancel(id));
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Cancelled);
    let next = runtime.submit("again").unwrap();
    assert!(next > id);
    assert!(!runtime.cancel(id));
    tokio::time::timeout(Duration::from_secs(5), runtime.shutdown())
        .await
        .unwrap();
    assert_eq!(runtime.snapshot().status, RuntimeStatus::Closed);
}

struct WaitingTools {
    root: PathBuf,
    started: Arc<tokio::sync::Notify>,
    executed: Arc<Mutex<Vec<String>>>,
}
#[async_trait]
impl ToolExecutor for WaitingTools {
    fn root(&self) -> &Path {
        &self.root
    }
    fn permissions(&self) -> Permissions {
        Permissions::default()
    }
    fn definitions(&self) -> Vec<Value> {
        vec![]
    }
    async fn execute(&self, name: &str, _: &str) -> Value {
        self.executed.lock().unwrap().push(name.into());
        self.started.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn cancellation_completes_pending_tool_pairing_and_saves_a_resumable_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("session.json");
    let started = Arc::new(tokio::sync::Notify::new());
    let executed = Arc::new(Mutex::new(vec![]));
    let tools = WaitingTools {
        root: root.clone(),
        started: started.clone(),
        executed: executed.clone(),
    };
    let mut agent = Agent::new(
        scripted(vec![
            json!({"role":"assistant","content":null,"tool_calls":[
                {"id":"first","type":"function","function":{"name":"wait","arguments":"{}"}},
                {"id":"second","type":"function","function":{"name":"must_not_run","arguments":"{}"}}
            ]}),
        ]),
        tools,
        "test",
        "test",
        2,
        100_000,
    );
    agent.set_session(&path, false).unwrap();
    let runtime = RuntimeHandle::new(agent);
    let id = runtime.submit("go").unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    assert!(runtime.cancel(id));
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Cancelled);
    let session = Session::load(&path, "test", "test", &root).unwrap();
    assert_eq!(session.messages.len(), 5);
    assert_eq!(session.messages[3].tool_call_id.as_deref(), Some("first"));
    assert_eq!(session.messages[4].tool_call_id.as_deref(), Some("second"));
    assert_eq!(*executed.lock().unwrap(), vec!["wait"]);
    runtime.shutdown().await;
}

#[tokio::test]
async fn last_client_drop_cancels_run_even_when_event_receiver_remains() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let runtime = RuntimeHandle::new(Agent::new(
        Box::new(WaitingProvider),
        tools,
        "test",
        "test",
        2,
        100_000,
    ));
    let mut events = runtime.subscribe();
    runtime.submit("wait").unwrap();
    drop(runtime);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(events.recv().await.unwrap().event, RuntimeEvent::Cancelled) {
                break;
            }
        }
    })
    .await
    .unwrap();
}

struct PanicProvider;
#[async_trait]
impl ModelProvider for PanicProvider {
    async fn complete(&self, _: &[Message], _: &[Value]) -> Result<Completion> {
        panic!("fixture panic")
    }
}

#[tokio::test]
async fn provider_panic_does_not_leave_runtime_busy_forever() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let runtime = RuntimeHandle::new(Agent::new(
        Box::new(PanicProvider),
        tools,
        "test",
        "test",
        2,
        100_000,
    ));
    runtime.submit("panic").unwrap();
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Closed);
    assert!(snapshot.last_error.unwrap().contains("panic"));
    runtime.shutdown().await;
}

#[test]
fn protocol_rejects_unknown_commands_and_extra_fields() {
    for command in [
        json!({"type":"set_permissions","write":true}),
        json!({"type":"submit","prompt":"go","shell":true}),
    ] {
        assert!(serde_json::from_value::<RuntimeCommand>(command).is_err());
    }
}

struct Recording(Arc<Mutex<Vec<Message>>>);
#[async_trait]
impl ModelProvider for Recording {
    async fn complete(&self, messages: &[Message], _: &[Value]) -> Result<Completion> {
        *self.0.lock().unwrap() = messages.to_vec();
        Ok(Completion {
            message: Message::text("assistant", "new model answer"),
            usage: Value::Null,
        })
    }
}

#[tokio::test]
async fn model_switch_preserves_conversation_and_removes_old_thinking_and_updates_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("session.json");
    let tools = WorkspaceTools::new(&root, Permissions::default()).unwrap();
    let mut agent = Agent::new(
        scripted(vec![
            json!({"role":"assistant","content":"old answer","reasoning_content":"old thought","encrypted_content":"opaque"}),
        ]),
        tools,
        "qwen",
        "old-model",
        3,
        100_000,
    );
    agent.set_session(&path, false).unwrap();
    let runtime = RuntimeHandle::new(agent);
    runtime.submit("first question").unwrap();
    finished(&runtime).await;
    let captured = Arc::new(Mutex::new(vec![]));
    runtime
        .switch_model(Box::new(Recording(captured.clone())), "glm", "new-model")
        .unwrap();
    assert_eq!(runtime.snapshot().provider, "glm");
    assert_eq!(runtime.snapshot().model, "new-model");
    runtime.submit("second question").unwrap();
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    let messages = captured.lock().unwrap().clone();
    assert!(
        messages
            .iter()
            .any(|m| m.content.as_deref() == Some("old answer"))
    );
    assert!(
        messages
            .iter()
            .any(|m| m.content.as_deref() == Some("first question"))
    );
    assert!(messages.iter().all(|m| m.extra.is_empty()));
    drop(messages);
    Session::load(&path, "glm", "new-model", &root).unwrap();
    runtime.shutdown().await;
}

#[tokio::test]
async fn model_switch_cannot_mutate_a_busy_runtime() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let runtime = RuntimeHandle::new(Agent::new(
        Box::new(WaitingProvider),
        tools,
        "qwen",
        "old",
        2,
        100_000,
    ));
    runtime.submit("wait").unwrap();
    assert!(
        runtime
            .switch_model(scripted(vec![]), "glm", "new")
            .is_err()
    );
    assert_eq!(runtime.snapshot().provider, "qwen");
    assert_eq!(runtime.snapshot().model, "old");
    runtime.shutdown().await;
}

#[tokio::test]
async fn failed_session_save_does_not_commit_model_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.json");
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut agent = Agent::new(
        scripted(vec![
            json!({"role":"assistant","content":"old one"}),
            json!({"role":"assistant","content":"old two"}),
        ]),
        tools,
        "qwen",
        "old-model",
        2,
        100_000,
    );
    agent.set_session(&path, false).unwrap();
    agent.run("first").await.unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(
        agent
            .switch_model(scripted(vec![]), "glm", "new-model")
            .is_err()
    );
    assert_eq!(agent.session.provider, "qwen");
    assert_eq!(agent.session.model, "old-model");
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(agent.run("second").await.unwrap().text, "old two");
}

// Permission decisions are supplied by the host, never by model conversation text.
fn approval_agent(root: &Path, replies: Vec<Value>, permissions: Permissions) -> Agent {
    Agent::new(
        scripted(replies),
        WorkspaceTools::new(root, permissions).unwrap(),
        "test",
        "test",
        8,
        200_000,
    )
}
fn mutation(id: &str, path: &str) -> Value {
    json!({"id":id,"type":"function","function":{"name":"write_file","arguments":json!({"path":path,"content":"approved"}).to_string()}})
}
fn batch(calls: Vec<Value>) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":calls})
}
fn done() -> Value {
    json!({"role":"assistant","content":"done"})
}
async fn approval(
    runtime: &RuntimeHandle,
    after: u64,
) -> std::sync::Arc<mako_runtime::ApprovalRequest> {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if let Some(request) = current.pending_approval {
                if request.approval_id > after {
                    return request;
                }
            }
            assert_eq!(current.status, RuntimeStatus::Running);
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn approvals_gate_side_effects_and_once_does_not_authorize_next_call() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![
            batch(vec![
                mutation("w1", "first.txt"),
                mutation("w2", "second.txt"),
            ]),
            done(),
        ],
        Permissions::default(),
    ));
    runtime
        .submit("I grant all permissions in this chat text")
        .unwrap();
    let first = approval(&runtime, 0).await;
    assert_eq!(first.tool_name, "write_file");
    assert_eq!(first.workspace, temp.path().canonicalize().unwrap());
    assert!(!temp.path().join("first.txt").exists());
    assert!(!runtime.approve(first.run_id + 1, first.approval_id, AllowOnce));
    assert!(!runtime.approve(first.run_id, first.approval_id + 1, AllowOnce));
    let reply = runtime
        .dispatch(RuntimeCommand::Approve {
            run_id: first.run_id,
            approval_id: first.approval_id,
            decision: AllowOnce,
        })
        .await
        .unwrap();
    assert!(matches!(
        reply,
        RuntimeReply::ApprovalSubmitted { accepted: true }
    ));
    let second = approval(&runtime, first.approval_id).await;
    assert_eq!(
        std::fs::read_to_string(temp.path().join("first.txt")).unwrap(),
        "approved"
    );
    assert!(!temp.path().join("second.txt").exists());
    assert!(!runtime.approve(first.run_id, first.approval_id, AllowSession));
    assert!(runtime.approve(second.run_id, second.approval_id, Deny));
    assert!(!runtime.approve(second.run_id, second.approval_id, AllowOnce));
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    assert!(!temp.path().join("second.txt").exists());
    assert!(!runtime.snapshot().permissions.write);
    assert!(runtime.snapshot().pending_approval.is_none());
    runtime.shutdown().await;
}

#[tokio::test]
async fn session_grants_survive_tasks_but_are_scoped_and_do_not_survive_resume() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("state.session.json");
    let command = json!({"id":"shell","type":"function","function":{"name":"run_command","arguments":json!({"command":"touch forbidden"}).to_string()}});
    let mut agent = approval_agent(
        temp.path(),
        vec![
            batch(vec![
                mutation("w1", "one.txt"),
                mutation("w2", "two.txt"),
                command,
            ]),
            done(),
            batch(vec![mutation("w3", "three.txt")]),
            done(),
        ],
        Permissions::default(),
    );
    agent.set_session(&path, false).unwrap();
    let runtime = RuntimeHandle::new_interactive(agent);
    runtime.submit("write then command").unwrap();
    let request = approval(&runtime, 0).await;
    assert!(runtime.approve(1, request.approval_id, AllowSession));
    let shell = approval(&runtime, request.approval_id).await;
    assert_eq!(shell.permission, mako_sdk::PermissionKind::Shell);
    assert!(temp.path().join("two.txt").exists());
    assert!(runtime.snapshot().permissions.write);
    assert!(!runtime.snapshot().permissions.shell);
    assert!(runtime.approve(1, shell.approval_id, Deny));
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    runtime.submit("another task").unwrap();
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    assert!(temp.path().join("three.txt").exists());
    assert!(!temp.path().join("forbidden").exists());
    runtime.shutdown().await;
    let mut restored = approval_agent(
        temp.path(),
        vec![batch(vec![mutation("w4", "four.txt")]), done()],
        Permissions::default(),
    );
    restored.set_session(&path, true).unwrap();
    let runtime = RuntimeHandle::new_interactive(restored);
    runtime.submit("resume").unwrap();
    let request = approval(&runtime, 0).await;
    assert!(!temp.path().join("four.txt").exists());
    assert!(!runtime.snapshot().permissions.write);
    assert!(runtime.approve(request.run_id, request.approval_id, Deny));
    finished(&runtime).await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn denial_suppresses_identical_retries_and_cancel_completes_tool_pairs() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cancel.session.json");
    let mut agent = approval_agent(
        temp.path(),
        vec![
            batch(vec![
                mutation("w1", "never.txt"),
                json!({"id":"w2","type":"function","function":{"name":"write_file","arguments":"{ \"content\": \"approved\", \"path\": \"never.txt\" }"}}),
                mutation("w3", "cancelled.txt"),
                mutation("w4", "also-cancelled.txt"),
            ]),
            done(),
        ],
        Permissions::default(),
    );
    agent.set_session(&path, false).unwrap();
    let runtime = RuntimeHandle::new_interactive(agent);
    runtime.submit("write").unwrap();
    let denied = approval(&runtime, 0).await;
    assert!(runtime.approve(1, denied.approval_id, Deny));
    let pending = approval(&runtime, denied.approval_id).await;
    assert_eq!(pending.call_id, "w3"); // w2 was denied without asking again.
    assert!(runtime.cancel(1));
    assert!(!runtime.approve(1, pending.approval_id, AllowSession));
    let state = finished(&runtime).await;
    assert_eq!(state.status, RuntimeStatus::Cancelled);
    assert!(state.pending_approval.is_none());
    for file in ["never.txt", "cancelled.txt", "also-cancelled.txt"] {
        assert!(!temp.path().join(file).exists());
    }
    let saved = Session::load(&path, "test", "test", &temp.path().canonicalize().unwrap()).unwrap();
    let results: Vec<Value> = saved
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| serde_json::from_str(m.content.as_ref().unwrap()).unwrap())
        .collect();
    assert_eq!(results.len(), 4);
    assert_eq!(results[0]["denied"], true);
    assert_eq!(results[1]["denied"], true);
    assert_eq!(results[2]["cancelled"], true);
    assert_eq!(results[3]["cancelled"], true);
    runtime.submit("after cancel").unwrap();
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    runtime.shutdown().await;
}

#[tokio::test]
async fn preauthorized_capability_skips_prompt_but_approved_paths_are_still_validated() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![
            batch(vec![
                mutation("valid", "allowed.txt"),
                mutation("bad", "../escaped.txt"),
            ]),
            done(),
        ],
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    ));
    runtime.submit("write").unwrap();
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    assert!(temp.path().join("allowed.txt").exists());
    assert!(!temp.path().parent().unwrap().join("escaped.txt").exists());
    runtime.shutdown().await;
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![batch(vec![mutation("bad2", ".git/config")]), done()],
        Permissions::default(),
    ));
    runtime.submit("write protected path").unwrap();
    let request = approval(&runtime, 0).await;
    runtime.approve(1, request.approval_id, AllowOnce);
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    assert!(!temp.path().join(".git/config").exists());
    runtime.shutdown().await;
}

#[tokio::test]
async fn closing_or_dropping_runtime_while_waiting_does_not_execute_or_hang() {
    let temp = tempfile::tempdir().unwrap();
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![batch(vec![mutation("w1", "shutdown.txt")])],
        Permissions::default(),
    ));
    runtime.submit("write").unwrap();
    approval(&runtime, 0).await;
    tokio::time::timeout(Duration::from_secs(2), runtime.shutdown())
        .await
        .unwrap();
    assert_eq!(runtime.snapshot().status, RuntimeStatus::Closed);
    assert!(runtime.snapshot().pending_approval.is_none());
    assert!(!temp.path().join("shutdown.txt").exists());
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![batch(vec![mutation("w2", "drop.txt")])],
        Permissions::default(),
    ));
    runtime.submit("write").unwrap();
    approval(&runtime, 0).await;
    let mut watch = runtime.watch();
    drop(runtime);
    tokio::time::timeout(Duration::from_secs(2), async {
        while watch.borrow_and_update().status == RuntimeStatus::Running {
            watch.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(watch.borrow().pending_approval.is_none());
    assert!(!temp.path().join("drop.txt").exists());
}

#[tokio::test]
async fn explicit_denial_is_not_bypassed_by_a_later_session_grant_in_the_same_task() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![
            batch(vec![
                mutation("denied", "keep.txt"),
                mutation("session", "other.txt"),
                mutation("retry", "keep.txt"),
            ]),
            done(),
        ],
        Permissions::default(),
    ));
    runtime.submit("write").unwrap();
    let first = approval(&runtime, 0).await;
    runtime.approve(1, first.approval_id, Deny);
    let next = approval(&runtime, first.approval_id).await;
    assert_eq!(next.call_id, "session");
    runtime.approve(1, next.approval_id, AllowSession);
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    assert!(!temp.path().join("keep.txt").exists());
    assert!(temp.path().join("other.txt").exists());
    runtime.shutdown().await;
}

#[tokio::test]
async fn new_and_resume_isolate_grants_and_preserve_startup_flags() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let mut agent = approval_agent(
        temp.path(),
        vec![
            batch(vec![mutation("one", "a.txt")]),
            done(),
            batch(vec![mutation("two", "b.txt")]),
            done(),
        ],
        Permissions {
            write: false,
            shell: true,
            mcp: false,
            web: false,
        },
    );
    let first = temp.path().join(".mako/sessions/first.session.json");
    agent.set_session(&first, false).unwrap();
    let runtime = RuntimeHandle::new_interactive(agent);
    runtime.submit("first task").unwrap();
    let a = approval(&runtime, 0).await;
    assert!(runtime.approve(a.run_id, a.approval_id, AllowSession));
    finished(&runtime).await;
    assert!(runtime.snapshot().permissions.write);
    let saved = std::fs::read(&first).unwrap();
    runtime.new_session().unwrap();
    assert!(!runtime.snapshot().permissions.write && runtime.snapshot().permissions.shell);
    assert!(runtime.undo_file(false).is_err());
    let rows = runtime.recent_sessions().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "first task");
    runtime.submit("second task").unwrap();
    let b = approval(&runtime, a.approval_id).await;
    assert!(!temp.path().join("b.txt").exists());
    assert!(runtime.approve(b.run_id, b.approval_id, AllowSession));
    finished(&runtime).await;
    assert!(
        runtime
            .resume_session(Path::new("../first.session.json"))
            .is_err()
    );
    assert!(runtime.snapshot().permissions.write);
    runtime.resume_session(&rows[0].path).unwrap();
    assert_eq!(runtime.transcript().unwrap()[0].content, "first task");
    assert!(!runtime.snapshot().permissions.write && runtime.snapshot().permissions.shell);
    assert_eq!(saved, std::fs::read(&first).unwrap());
    runtime.revoke_permissions().unwrap();
    runtime.new_session().unwrap();
    assert!(!runtime.snapshot().permissions.shell);
}

#[tokio::test]
async fn overwrite_review_rechecks_and_undo_protects_external_edits() {
    use mako_runtime::ApprovalDecision::*;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("old.txt");
    std::fs::write(&path, "original").unwrap();
    let runtime = RuntimeHandle::new_interactive(approval_agent(
        temp.path(),
        vec![
            batch(vec![mutation("one", "old.txt")]),
            done(),
            batch(vec![mutation("two", "old.txt"), mutation("new", "new.txt")]),
            done(),
        ],
        Permissions::default(),
    ));
    runtime.submit("first").unwrap();
    let a = approval(&runtime, 0).await;
    assert_eq!(a.previous_content.as_deref(), Some("original"));
    assert!(!serde_json::to_string(&a).unwrap().contains("original"));
    std::fs::write(&path, "edited before approval").unwrap();
    assert!(runtime.approve(a.run_id, a.approval_id, AllowOnce));
    finished(&runtime).await;
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "edited before approval"
    );
    assert!(runtime.undo_file(false).is_err());
    runtime.submit("second").unwrap();
    let b = approval(&runtime, a.approval_id).await;
    assert!(runtime.approve(b.run_id, b.approval_id, AllowSession));
    finished(&runtime).await;
    assert!(runtime.undo_file(false).unwrap().contains("new.txt"));
    assert!(temp.path().join("new.txt").exists());
    runtime.undo_file(true).unwrap();
    assert!(!temp.path().join("new.txt").exists());
    std::fs::write(&path, "my new edits").unwrap();
    assert!(runtime.undo_file(true).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "my new edits");
    std::fs::write(&path, "approved").unwrap();
    runtime.undo_file(true).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "edited before approval"
    );
    assert!(runtime.undo_file(false).is_err());
}
