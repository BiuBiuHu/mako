//! MCP tools inside the runtime: discovery before the first model call,
//! host approval with the `mcp` capability, and session grants.
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, ApprovalDecision, RuntimeHandle, RuntimeStatus};
use mako_sdk::{
    Completion, McpHub, McpTools, Message, ModelProvider, PermissionKind, Permissions,
    WorkspaceTools, mcp::ServerConfig,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Messages and offered tool names of one model call.
type Call = (Vec<Message>, Vec<String>);

#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Value>>>,
    calls: Arc<Mutex<Vec<Call>>>,
}
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        let names = tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        self.calls.lock().unwrap().push((messages.to_vec(), names));
        let reply = self.replies.lock().unwrap().pop_front().unwrap();
        Ok(Completion {
            message: serde_json::from_value(reply)?,
            usage: Value::Null,
        })
    }
}

fn call(id: &str, text: &str) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":"mcp__fake__echo","arguments":json!({"text":text}).to_string()}}]})
}
fn done() -> Value {
    json!({"role":"assistant","content":"done"})
}

async fn wait(runtime: &RuntimeHandle, pending: bool) -> mako_runtime::RuntimeSnapshot {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if (pending && current.pending_approval.is_some())
                || (!pending && current.status != RuntimeStatus::Running)
            {
                return current;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_tools_are_offered_after_connecting_and_need_approval() {
    let Some(python) = ["python3", "python"].into_iter().find(|p| {
        Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }) else {
        eprintln!("skipped: python not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../mako-sdk/tests/fixtures/mcp_server.py"
    );
    let servers = BTreeMap::from([(
        "fake".to_owned(),
        ServerConfig {
            command: Some(python.into()),
            args: vec![
                fixture.into(),
                "stdio".into(),
                "modern".into(),
                dir.path().join("log.jsonl").display().to_string(),
            ],
            enabled: true,
            ..Default::default()
        },
    )]);
    let recorder = Recorder::default();
    recorder
        .replies
        .lock()
        .unwrap()
        .extend([call("a", "one"), done(), call("b", "two"), done()]);
    let hub = McpHub::new(dir.path(), &servers, false);
    let tools = McpTools::new(
        WorkspaceTools::new(dir.path(), Permissions::default()).unwrap(),
        hub,
    );
    let agent = Agent::new(
        Box::new(recorder.clone()),
        tools,
        "test",
        "test",
        8,
        200_000,
    );
    let runtime = RuntimeHandle::new_interactive(agent);
    assert!(runtime.mcp().is_some());

    // Submitted immediately: the run waits for the server, so the very first
    // model call already sees its tools.
    runtime.submit("use the echo tool").unwrap();
    let snapshot = wait(&runtime, true).await;
    let request = snapshot.pending_approval.unwrap();
    assert_eq!(request.permission, PermissionKind::Mcp);
    assert_eq!(request.tool_name, "mcp__fake__echo");
    assert_eq!(request.arguments, r#"{"text":"one"}"#);
    runtime.approve(
        snapshot.run_id,
        request.approval_id,
        ApprovalDecision::AllowSession,
    );
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);
    assert!(runtime.snapshot().permissions.mcp);

    // The session grant covers later MCP calls without a new prompt.
    runtime.submit("again").unwrap();
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);

    runtime.shutdown().await;
    let calls = recorder.calls.lock().unwrap().clone();
    assert!(
        calls[0].1.contains(&"mcp__fake__echo".to_owned()),
        "{:?}",
        calls[0].1
    );
    let result = |i: usize| calls[i].0.last().unwrap().content.clone().unwrap();
    assert!(result(1).contains("echo:one"), "{}", result(1));
    assert!(result(3).contains("echo:two"), "{}", result(3));
    let system = calls[0].0[0].content.clone().unwrap();
    assert!(system.contains("mcp__SERVER__TOOL"));
}
