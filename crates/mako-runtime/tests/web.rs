//! web_fetch inside the runtime: host approval with the `web` capability,
//! session grants, and read-only research in plan mode (docs/web-search).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, ApprovalDecision, CancellationToken, RuntimeHandle, RuntimeStatus};
use mako_sdk::{
    Completion, Message, ModelProvider, PermissionKind, Permissions, WebConfig, WebTools,
    WorkspaceTools,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
};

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
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("script ran out");
        Ok(Completion {
            message: serde_json::from_value(reply)?,
            usage: Value::Null,
        })
    }
}

/// Serves the same small HTML page to every request; counts requests.
fn page_server() -> (String, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/docs", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(0));
    let count = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            *count.lock().unwrap() += 1;
            let body = "<html><head><title>Docs</title></head><body><h1>API v2</h1><p>Use <code>connect_v2</code>.</p></body></html>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, hits)
}

fn fetch(id: &str, url: &str) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":"web_fetch","arguments":json!({"url":url}).to_string()}}]})
}
fn done(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

fn agent(dir: &std::path::Path, recorder: &Recorder, web: bool) -> Agent {
    let workspace = WorkspaceTools::new(
        dir,
        Permissions {
            web,
            ..Default::default()
        },
    )
    .unwrap();
    let config = WebConfig {
        allow_private_hosts: true,
        ..Default::default()
    };
    let tools = WebTools::with_env(workspace, config, |_| None).unwrap();
    Agent::new(
        Box::new(recorder.clone()),
        tools,
        "test",
        "test",
        8,
        1 << 24,
    )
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
async fn web_fetch_asks_once_per_session_with_the_web_capability() {
    let dir = tempfile::tempdir().unwrap();
    let (url, hits) = page_server();
    let recorder = Recorder::default();
    recorder.replies.lock().unwrap().extend([
        fetch("a", &url),
        done("读完了"),
        fetch("b", &format!("{url}?page=2")),
        done("又读完了"),
    ]);
    let runtime = RuntimeHandle::new_interactive(agent(dir.path(), &recorder, false));
    assert!(runtime.web_search_status().is_some());

    runtime.submit("查一下文档").unwrap();
    let snapshot = wait(&runtime, true).await;
    let request = snapshot.pending_approval.unwrap();
    assert_eq!(request.permission, PermissionKind::Web);
    assert_eq!(request.tool_name, "web_fetch");
    assert_eq!(
        *hits.lock().unwrap(),
        0,
        "nothing is fetched before approval"
    );
    runtime.approve(
        snapshot.run_id,
        request.approval_id,
        ApprovalDecision::AllowSession,
    );
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);
    assert!(runtime.snapshot().permissions.web);

    // The session grant covers the next fetch without a prompt.
    runtime.submit("再查一页").unwrap();
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);
    assert_eq!(*hits.lock().unwrap(), 2);
    runtime.shutdown().await;

    let calls = recorder.calls.lock().unwrap().clone();
    assert!(
        calls[0].1.contains(&"web_fetch".to_owned()),
        "offered via approval"
    );
    let tool_result = calls[1]
        .0
        .iter()
        .rev()
        .find(|m| m.role == "tool")
        .and_then(|m| m.content.clone())
        .unwrap();
    assert!(tool_result.contains("# API v2"), "{tool_result}");
    assert!(tool_result.contains("`connect_v2`"));
}

#[tokio::test(flavor = "multi_thread")]
async fn denied_fetch_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (url, hits) = page_server();
    let recorder = Recorder::default();
    recorder
        .replies
        .lock()
        .unwrap()
        .extend([fetch("a", &url), done("好的，不联网")]);
    let runtime = RuntimeHandle::new_interactive(agent(dir.path(), &recorder, false));
    runtime.submit("查一下").unwrap();
    let snapshot = wait(&runtime, true).await;
    let request = snapshot.pending_approval.unwrap();
    runtime.approve(snapshot.run_id, request.approval_id, ApprovalDecision::Deny);
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);
    assert_eq!(*hits.lock().unwrap(), 0);
    assert!(!runtime.snapshot().permissions.web);
    runtime.shutdown().await;
}

#[tokio::test]
async fn plan_mode_keeps_web_research_available() {
    let dir = tempfile::tempdir().unwrap();
    let (url, hits) = page_server();
    let recorder = Recorder::default();
    recorder.replies.lock().unwrap().extend([
        fetch("a", &url),
        json!({"role":"assistant","content":null,"tool_calls":[{"id":"p","type":"function","function":{"name":"present_plan","arguments":json!({"plan":"1. 迁移到 connect_v2"}).to_string()}}]}),
    ]);
    // Non-interactive with --allow-web.
    let mut agent = agent(dir.path(), &recorder, true);
    let result = agent
        .run_with_control("/plan 升级 API", &CancellationToken::new(), &|_| {})
        .await
        .unwrap();
    assert!(result.text.contains("connect_v2"));
    assert_eq!(*hits.lock().unwrap(), 1, "plan mode may read the web");
    let calls = recorder.calls.lock().unwrap().clone();
    assert!(calls[0].1.contains(&"web_fetch".to_owned()));
    assert!(!calls[0].1.contains(&"write_file".to_owned()));
}
