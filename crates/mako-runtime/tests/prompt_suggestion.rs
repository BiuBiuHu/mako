//! Next-prompt suggestions (docs/prompt-suggestion): the request reuses the
//! main request's prefix, is off by default, is filtered, and never leaks into
//! a conversation that has moved on.
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, RuntimeEvent, RuntimeHandle, RuntimeSnapshot, RuntimeStatus};
use mako_sdk::provider::RequestOptions;
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;

#[derive(Clone, Debug)]
struct Request {
    messages: Vec<Message>,
    tools: Vec<Value>,
    options: Option<RequestOptions>,
}

/// Answers main requests with "完成" and suggestion requests (the ones sent
/// with options) with `suggestion`, optionally waiting on `gate` first.
struct Fake {
    requests: Arc<Mutex<Vec<Request>>>,
    suggestion: String,
    gate: Option<Arc<Notify>>,
    /// Answer HTTP 400 to requests that keep the thinking-history setting.
    reject_keep: bool,
}

#[async_trait]
impl ModelProvider for Fake {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.requests.lock().unwrap().push(Request {
            messages: messages.to_vec(),
            tools: tools.to_vec(),
            options: None,
        });
        Ok(Completion {
            message: Message::text("assistant", "完成"),
            usage: json!({"prompt_tokens": 1000}),
        })
    }

    async fn complete_with_options(
        &self,
        messages: &[Message],
        tools: &[Value],
        options: &RequestOptions,
    ) -> Result<Completion> {
        self.requests.lock().unwrap().push(Request {
            messages: messages.to_vec(),
            tools: tools.to_vec(),
            options: Some(*options),
        });
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        if self.reject_keep && options.keep_thinking_history {
            anyhow::bail!("模型 API HTTP 400: preserve_thinking requires enable_thinking");
        }
        Ok(Completion {
            message: Message::text("assistant", self.suggestion.clone()),
            usage: json!({"prompt_tokens": 1010, "completion_tokens": 6,
                "prompt_tokens_details": {"cached_tokens": 1000}}),
        })
    }
}

fn runtime(
    suggestion: &str,
    gate: Option<Arc<Notify>>,
) -> (RuntimeHandle, Arc<Mutex<Vec<Request>>>, tempfile::TempDir) {
    runtime_with(suggestion, gate, false)
}

fn runtime_with(
    suggestion: &str,
    gate: Option<Arc<Notify>>,
    reject_keep: bool,
) -> (RuntimeHandle, Arc<Mutex<Vec<Request>>>, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let agent = Agent::new(
        Box::new(Fake {
            requests: requests.clone(),
            suggestion: suggestion.into(),
            gate,
            reject_keep,
        }),
        tools,
        "test",
        "test",
        3,
        100_000,
    );
    (RuntimeHandle::new(agent), requests, temp)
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

/// The next PromptSuggestion within `wait`, skipping other events.
async fn next_suggestion(
    events: &mut tokio::sync::broadcast::Receiver<mako_runtime::EventEnvelope>,
    wait: Duration,
) -> Option<(String, Value)> {
    tokio::time::timeout(wait, async {
        loop {
            match events.recv().await.unwrap().event {
                RuntimeEvent::PromptSuggestion { text, usage } => return (text, usage),
                _ => continue,
            }
        }
    })
    .await
    .ok()
}

#[tokio::test]
async fn suggestion_reuses_the_main_request_prefix_and_is_emitted() {
    let (runtime, requests, _temp) = runtime("运行测试看看", None);
    runtime.set_prompt_suggestions(true);
    assert!(runtime.snapshot().prompt_suggestions);
    let mut events = runtime.subscribe();
    runtime.submit("修一下登录 bug").unwrap();
    assert_eq!(finished(&runtime).await.status, RuntimeStatus::Completed);
    let (text, usage) = next_suggestion(&mut events, Duration::from_secs(5))
        .await
        .expect("suggestion event");
    assert_eq!(text, "运行测试看看");
    assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], 1000);

    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    let (main, suggestion) = (&requests[0], &requests[1]);
    assert!(main.options.is_none());
    // Byte-identical prefix: every message the main request sent, then the
    // answer, then the suggestion instruction. Same tool definitions.
    let prefix = serde_json::to_value(&suggestion.messages[..main.messages.len()]).unwrap();
    assert_eq!(prefix, serde_json::to_value(&main.messages).unwrap());
    assert_eq!(suggestion.messages.len(), main.messages.len() + 2);
    assert_eq!(
        suggestion.messages[main.messages.len()].content.as_deref(),
        Some("完成")
    );
    let last = suggestion.messages.last().unwrap();
    assert_eq!(last.role, "user");
    assert!(last.content.as_deref().unwrap().contains("SUGGESTION MODE"));
    assert_eq!(suggestion.tools, main.tools);
    let options = suggestion.options.unwrap();
    assert!(options.disable_thinking && options.keep_thinking_history);
    assert!(options.max_output_tokens.is_some());
    runtime.shutdown().await;
}

#[tokio::test]
async fn suggestions_are_off_by_default() {
    let (runtime, requests, _temp) = runtime("运行测试", None);
    let mut events = runtime.subscribe();
    runtime.submit("你好").unwrap();
    finished(&runtime).await;
    assert!(
        next_suggestion(&mut events, Duration::from_millis(300))
            .await
            .is_none()
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    runtime.shutdown().await;
}

#[tokio::test]
async fn assistant_voice_replies_are_not_shown() {
    let (runtime, requests, _temp) = runtime("好的，我来运行测试", None);
    runtime.set_prompt_suggestions(true);
    let mut events = runtime.subscribe();
    runtime.submit("你好").unwrap();
    finished(&runtime).await;
    assert!(
        next_suggestion(&mut events, Duration::from_millis(500))
            .await
            .is_none()
    );
    assert_eq!(requests.lock().unwrap().len(), 2);
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_new_run_or_dismissal_drops_the_pending_suggestion() {
    let gate = Arc::new(Notify::new());
    let (runtime, requests, _temp) = runtime("运行测试", Some(gate.clone()));
    runtime.set_prompt_suggestions(true);
    let mut events = runtime.subscribe();
    runtime.submit("第一个问题").unwrap();
    finished(&runtime).await;
    // Wait until the suggestion request is in flight, then start a new run.
    tokio::time::timeout(Duration::from_secs(5), async {
        while requests.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    runtime.set_prompt_suggestions(false);
    runtime.submit("第二个问题").unwrap();
    finished(&runtime).await;
    gate.notify_waiters();
    assert!(
        next_suggestion(&mut events, Duration::from_millis(500))
            .await
            .is_none()
    );
    // Turned off: the second run did not ask for another suggestion.
    assert_eq!(requests.lock().unwrap().len(), 3);

    // dismiss_suggestion drops an in-flight request the same way.
    runtime.set_prompt_suggestions(true);
    runtime.submit("第三个问题").unwrap();
    finished(&runtime).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while requests.lock().unwrap().len() < 5 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    runtime.dismiss_suggestion();
    gate.notify_waiters();
    assert!(
        next_suggestion(&mut events, Duration::from_millis(500))
            .await
            .is_none()
    );
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_rejected_history_setting_falls_back_once_and_is_remembered() {
    let (runtime, requests, _temp) = runtime_with("运行测试", None, true);
    runtime.set_prompt_suggestions(true);
    let mut events = runtime.subscribe();
    runtime.submit("第一个问题").unwrap();
    finished(&runtime).await;
    let (text, _) = next_suggestion(&mut events, Duration::from_secs(5))
        .await
        .expect("suggestion after the fallback");
    assert_eq!(text, "运行测试");
    runtime.submit("第二个问题").unwrap();
    finished(&runtime).await;
    next_suggestion(&mut events, Duration::from_secs(5))
        .await
        .expect("second suggestion");
    let keep: Vec<Option<bool>> = requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.options.map(|o| o.keep_thinking_history))
        .collect();
    // main, rejected, plain retry, main, plain straight away
    assert_eq!(keep, [None, Some(true), Some(false), None, Some(false)]);
    runtime.shutdown().await;
}
