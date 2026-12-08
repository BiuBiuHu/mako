use anyhow::Result;
use async_trait::async_trait;
use han_agent_runtime::{
    Agent, RuntimeCommand, RuntimeEvent, RuntimeHandle, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus, Session,
};
use han_agent_sdk::{
    Completion, Message, ModelProvider, Permissions, ToolExecutor, WorkspaceTools,
};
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
