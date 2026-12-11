//! Mid-run steering (docs/mid-run-steering/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeHandle, RuntimeReply,
    RuntimeStatus,
};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{broadcast, mpsc};

/// A model whose every reply is released by the test, so steering can be timed exactly.
struct Gated {
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
    replies: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
}
#[async_trait]
impl ModelProvider for Gated {
    async fn complete(&self, messages: &[Message], _tools: &[Value]) -> Result<Completion> {
        self.requests.lock().unwrap().push(messages.to_vec());
        let reply = self.replies.lock().await.recv().await.expect("no reply");
        Ok(Completion {
            message: serde_json::from_value(reply)?,
            usage: Value::Null,
        })
    }
}

struct Harness {
    runtime: RuntimeHandle,
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
    replies: mpsc::UnboundedSender<Value>,
    events: broadcast::Receiver<EventEnvelope>,
    _dir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (replies, receiver) = mpsc::unbounded_channel();
        let model = Gated {
            requests: requests.clone(),
            replies: tokio::sync::Mutex::new(receiver),
        };
        let tools = WorkspaceTools::new(dir.path(), Permissions::default()).unwrap();
        let runtime = RuntimeHandle::new(Agent::new(
            Box::new(model),
            tools,
            "test",
            "test",
            8,
            1 << 24,
        ));
        let events = runtime.subscribe();
        Self {
            runtime,
            requests,
            replies,
            events,
            _dir: dir,
        }
    }
    async fn wait_requests(&self, count: usize) {
        for _ in 0..500 {
            if self.requests.lock().unwrap().len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("model was not called {count} times");
    }
    fn reply(&self, value: Value) {
        self.replies.send(value).unwrap();
    }
    fn request(&self, index: usize) -> Vec<Message> {
        self.requests.lock().unwrap()[index].clone()
    }
    /// Collect events until the run ends.
    async fn finish(&mut self) -> Vec<RuntimeEvent> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(5), self.events.recv())
                .await
                .expect("run did not finish")
                .unwrap()
                .event;
            let done = matches!(
                event,
                RuntimeEvent::Completed { .. }
                    | RuntimeEvent::Failed { .. }
                    | RuntimeEvent::Cancelled
            );
            seen.push(event);
            if done {
                return seen;
            }
        }
    }
}

fn tool_call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}
fn answer(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}
fn delivered(events: &[RuntimeEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            RuntimeEvent::Progress {
                event: ProgressEvent::SteeringDelivered { text },
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn steering_during_a_tool_step_arrives_after_the_tool_results() {
    let mut h = Harness::new();
    let run_id = h.runtime.submit("task").unwrap();
    h.wait_requests(1).await;
    // Through the protocol entry point, as `serve` hosts would.
    let reply = h
        .runtime
        .dispatch(RuntimeCommand::Steer {
            run_id,
            prompt: "也检查 README".into(),
        })
        .await
        .unwrap();
    assert!(matches!(reply, RuntimeReply::SteeringQueued));
    h.reply(tool_call("c1", "list_files", json!({"path":"."})));
    h.wait_requests(2).await;
    let second = h.request(1);
    let n = second.len();
    assert_eq!(
        second[n - 2].role,
        "tool",
        "tool result stays paired with its call"
    );
    assert_eq!(second[n - 1].role, "user");
    let text = second[n - 1].content.clone().unwrap();
    assert!(text.contains("while you were working") && text.ends_with("也检查 README"));
    h.reply(answer("done"));
    let events = h.finish().await;
    assert_eq!(delivered(&events), ["也检查 README"]);
    assert!(events.iter().any(|e| matches!(e, RuntimeEvent::Progress {
        event: ProgressEvent::SteeringQueued { text }} if text == "也检查 README")));
    assert_eq!(h.runtime.snapshot().last_result.unwrap().text, "done");
}

#[tokio::test]
async fn steering_during_the_final_answer_extends_the_run() {
    let mut h = Harness::new();
    let run_id = h.runtime.submit("task").unwrap();
    h.wait_requests(1).await;
    h.runtime.steer(run_id, "再加一个测试").unwrap();
    h.reply(answer("first answer"));
    h.wait_requests(2).await;
    let second = h.request(1);
    let n = second.len();
    assert_eq!(second[n - 2].content.as_deref(), Some("first answer"));
    assert!(
        second[n - 1]
            .content
            .clone()
            .unwrap()
            .ends_with("再加一个测试")
    );
    h.reply(answer("second answer"));
    h.finish().await;
    let result = h.runtime.snapshot().last_result.unwrap();
    assert_eq!(result.text, "second answer");
    assert_eq!(result.steps, 2);
}

#[tokio::test]
async fn steering_is_validated() {
    let mut h = Harness::new();
    assert!(h.runtime.steer(1, "idle").is_err(), "no active run");
    let run_id = h.runtime.submit("task").unwrap();
    h.wait_requests(1).await;
    assert!(
        h.runtime.steer(run_id + 1, "stale").is_err(),
        "wrong run id"
    );
    assert!(h.runtime.steer(run_id, "  ").is_err(), "empty");
    assert!(
        h.runtime.steer(run_id, "x".repeat(16 * 1024 + 1)).is_err(),
        "too long"
    );
    for i in 0..8 {
        h.runtime.steer(run_id, format!("m{i}")).unwrap();
    }
    assert!(h.runtime.steer(run_id, "m8").is_err(), "queue limit");
    h.reply(answer("a"));
    h.wait_requests(2).await;
    let users = h.request(1).iter().filter(|m| m.role == "user").count();
    assert_eq!(users, 9, "original task plus 8 steering messages");
    h.reply(answer("b"));
    h.finish().await;
}

#[tokio::test]
async fn undelivered_steering_is_returned_and_never_leaks_into_the_next_run() {
    let mut h = Harness::new();
    let run_id = h.runtime.submit("task").unwrap();
    h.wait_requests(1).await;
    h.runtime.steer(run_id, "LATE_MESSAGE").unwrap();
    h.runtime.cancel(run_id);
    let events = h.finish().await;
    // Dropped is emitted before the terminal event.
    let dropped = events.iter().find_map(|e| match e {
        RuntimeEvent::Progress {
            event: ProgressEvent::SteeringDropped { texts },
        } => Some(texts.clone()),
        _ => None,
    });
    assert_eq!(dropped, Some(vec!["LATE_MESSAGE".to_owned()]));
    assert_eq!(h.runtime.snapshot().status, RuntimeStatus::Cancelled);
    h.runtime.submit("next").unwrap();
    h.wait_requests(2).await;
    assert!(!h.request(1).iter().any(|m| {
        m.content
            .as_deref()
            .is_some_and(|c| c.contains("LATE_MESSAGE"))
    }));
    h.reply(answer("ok"));
    h.finish().await;
}

#[tokio::test]
async fn steering_while_planning_revises_the_plan() {
    let mut h = Harness::new();
    let run_id = h.runtime.submit("/plan 重构").unwrap();
    h.wait_requests(1).await;
    h.runtime.steer(run_id, "不要改公共接口").unwrap();
    h.reply(tool_call("p1", "present_plan", json!({"plan":"PLAN_V1"})));
    h.wait_requests(2).await;
    assert!(
        h.request(1)
            .last()
            .unwrap()
            .content
            .clone()
            .unwrap()
            .ends_with("不要改公共接口")
    );
    h.reply(tool_call("p2", "present_plan", json!({"plan":"PLAN_V2"})));
    let events = h.finish().await;
    let proposed: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            RuntimeEvent::Progress {
                event: ProgressEvent::PlanProposed { plan },
            } => Some(plan.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(proposed, ["PLAN_V2"]);
    assert_eq!(h.runtime.snapshot().last_result.unwrap().text, "PLAN_V2");
}
