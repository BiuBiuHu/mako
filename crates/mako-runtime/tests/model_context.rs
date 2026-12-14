//! Per-model context window and model name in the system prompt
//! (docs/model-context-window/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::Agent;
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// Answers "ok" and records the system prompt of every request.
#[derive(Clone, Default)]
struct Window {
    window: Option<usize>,
    systems: Arc<Mutex<Vec<String>>>,
}
#[async_trait]
impl ModelProvider for Window {
    async fn complete(&self, messages: &[Message], _tools: &[Value]) -> Result<Completion> {
        self.systems
            .lock()
            .unwrap()
            .push(messages[0].content.clone().unwrap_or_default());
        Ok(Completion {
            message: serde_json::from_value(json!({"role":"assistant","content":"ok"}))?,
            usage: Value::Null,
        })
    }
    fn context_window(&self) -> Option<usize> {
        self.window
    }
}
fn window(tokens: Option<usize>) -> Window {
    Window {
        window: tokens,
        ..Default::default()
    }
}
fn agent(dir: &std::path::Path, provider: Window, name: &str, model: &str) -> Agent {
    let tools = WorkspaceTools::new(dir, Permissions::default()).unwrap();
    Agent::new(Box::new(provider), tools, name, model, 8, 2_000_000)
}

#[test]
fn budget_follows_the_model_window_and_switches_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = agent(
        dir.path(),
        window(Some(1_000_000)),
        "deepseek",
        "deepseek-flash",
    );
    let usage = agent.context_usage().unwrap();
    assert_eq!(usage.max_tokens, 1_000_000);
    assert_eq!(usage.compact_at, 800_000);
    // Unknown window: conservative default.
    agent
        .switch_model(Box::new(window(None)), "gateway", "private-model")
        .unwrap();
    assert_eq!(
        agent.context_usage().unwrap().max_tokens,
        mako_sdk::config::DEFAULT_MAX_CONTEXT_TOKENS
    );
    agent
        .switch_model(Box::new(window(Some(200_000))), "glm", "glm-4.7")
        .unwrap();
    assert_eq!(agent.context_usage().unwrap().max_tokens, 200_000);
}

#[test]
fn explicit_budget_overrides_every_model_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = agent(
        dir.path(),
        window(Some(1_000_000)),
        "deepseek",
        "deepseek-flash",
    );
    agent.set_max_context_tokens(64_000);
    assert_eq!(agent.context_usage().unwrap().max_tokens, 64_000);
    agent
        .switch_model(Box::new(window(Some(200_000))), "glm", "glm-4.7")
        .unwrap();
    assert_eq!(agent.context_usage().unwrap().max_tokens, 64_000);
}

#[tokio::test]
async fn large_window_is_not_cut_off_by_the_default_byte_guard() {
    // 2.2 MB of history exceeds the old fixed 2 MB byte limit but is well below
    // the 1M-token budget's compaction threshold; the request must go through.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.txt"), "x").unwrap();
    let provider = window(Some(1_000_000));
    let mut agent = agent(dir.path(), provider.clone(), "deepseek", "deepseek-flash");
    agent.set_max_context_bytes(None);
    agent.run(&"字".repeat(733_000)).await.unwrap();
    assert_eq!(provider.systems.lock().unwrap().len(), 1);
    // An explicit byte limit is still honoured as configured.
    agent.set_max_context_bytes(Some(2_000_000));
    let error = agent.run("再来一次").await.unwrap_err();
    assert!(error.to_string().contains("字节预算"), "{error}");
}

#[tokio::test]
async fn system_prompt_names_the_current_model_after_a_switch() {
    let dir = tempfile::tempdir().unwrap();
    let first = window(Some(1_000_000));
    let mut agent = agent(dir.path(), first.clone(), "deepseek", "deepseek-flash");
    agent.run("你是什么模型？").await.unwrap();
    let system = first.systems.lock().unwrap()[0].clone();
    assert!(
        system.contains("Underlying model: deepseek/deepseek-flash"),
        "{system}"
    );

    let second = window(Some(1_000_000));
    agent
        .switch_model(Box::new(second.clone()), "qwen", "qwen4-max")
        .unwrap();
    agent.run("现在呢？").await.unwrap();
    let system = second.systems.lock().unwrap()[0].clone();
    assert!(
        system.contains("Underlying model: qwen/qwen4-max"),
        "{system}"
    );
    assert!(!system.contains("deepseek-flash"), "{system}");
    // /new rebuilds the prompt from the base prompt, which must be updated too.
    assert_eq!(system.matches("Underlying model:").count(), 1);
}
