//! Context usage (docs/context-usage/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeHandle, RuntimeReply,
};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Scripted {
    replies: Arc<Mutex<VecDeque<(Value, Value)>>>,
}
#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, _messages: &[Message], _tools: &[Value]) -> Result<Completion> {
        let (message, usage) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("script ran out");
        Ok(Completion {
            message: serde_json::from_value(message)?,
            usage,
        })
    }
}
fn scripted(replies: Vec<(Value, Value)>) -> Scripted {
    let s = Scripted::default();
    s.replies.lock().unwrap().extend(replies);
    s
}
fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.txt"), "b".repeat(30_000)).unwrap();
    std::fs::write(dir.path().join("small.txt"), "s").unwrap();
    dir
}
fn agent(dir: &std::path::Path, model: Scripted) -> Agent {
    let tools = WorkspaceTools::new(dir, Permissions::default()).unwrap();
    let mut agent = Agent::new(Box::new(model), tools, "test", "test", 8, 1 << 24);
    agent.set_max_context_tokens(100_000);
    agent
}

#[tokio::test]
async fn breakdown_matches_the_conversation() {
    let dir = workspace();
    let model = scripted(vec![
        (
            call("a", "read_file", json!({"path":"big.txt","max_lines":400})),
            Value::Null,
        ),
        (
            call("b", "read_file", json!({"path":"small.txt"})),
            Value::Null,
        ),
        (json!({"role":"assistant","content":"done"}), Value::Null),
    ]);
    let mut agent = agent(dir.path(), model);
    let before = agent.context_usage().unwrap();
    assert_eq!(before.max_tokens, 100_000);
    assert_eq!(before.compact_at, 80_000);
    assert_eq!(before.messages, 1);
    assert!(before.system_tokens > 0 && before.tool_definition_tokens > 0);
    assert!(before.largest_tool_results.is_empty());

    agent.run("读两个文件").await.unwrap();
    let after = agent.context_usage().unwrap();
    assert_eq!(after.messages, 7);
    assert!(after.user_tokens > 0 && after.assistant_tokens > 0);
    assert!(after.tool_result_tokens >= 10_000, "{after:?}");
    let largest = &after.largest_tool_results;
    assert_eq!(largest.len(), 2);
    assert_eq!(largest[0].name, "read_file");
    assert_eq!(largest[0].summary, "big.txt");
    assert!(largest[0].tokens > largest[1].tokens);
    // Without a provider report the total is the plain estimate of everything sent.
    assert_eq!(after.provider_prompt_tokens, None);
    let parts = after.system_tokens
        + after.tool_definition_tokens
        + after.user_tokens
        + after.assistant_tokens
        + after.tool_result_tokens;
    assert!(after.estimated_tokens.abs_diff(parts) <= 10, "{after:?}");
    assert_eq!(after.percent(), after.estimated_tokens * 100 / 100_000);
}

#[tokio::test]
async fn provider_reported_tokens_take_precedence() {
    let dir = workspace();
    let model = scripted(vec![(
        json!({"role":"assistant","content":"hi"}),
        json!({"prompt_tokens": 42_000}),
    )]);
    let mut agent = agent(dir.path(), model);
    agent.run("x").await.unwrap();
    let usage = agent.context_usage().unwrap();
    assert_eq!(usage.provider_prompt_tokens, Some(42_000));
    // Reported prompt plus a small estimate for the reply added since.
    assert!(
        usage.estimated_tokens >= 42_000 && usage.estimated_tokens < 42_100,
        "{usage:?}"
    );
    assert_eq!(usage.percent(), 42);
}

#[tokio::test]
async fn runtime_events_and_snapshot_track_usage() {
    let dir = workspace();
    let model = scripted(vec![
        (
            call("a", "read_file", json!({"path":"big.txt","max_lines":400})),
            json!({"prompt_tokens": 1_000}),
        ),
        (
            json!({"role":"assistant","content":"done"}),
            json!({"prompt_tokens": 11_000}),
        ),
    ]);
    let runtime = RuntimeHandle::new(agent(dir.path(), model));
    let initial = runtime.snapshot().context.expect("initial usage");
    assert_eq!(initial.messages, 1);
    let mut events = runtime.subscribe();
    runtime.submit("x").unwrap();
    let mut reported = Vec::new();
    loop {
        match events.recv().await.unwrap().event {
            RuntimeEvent::Progress {
                event: ProgressEvent::ContextUsage { usage },
            } => reported.push(usage.provider_prompt_tokens),
            RuntimeEvent::Completed { .. } => break,
            _ => {}
        }
    }
    assert_eq!(reported, [Some(1_000), Some(11_000)]);
    let snapshot = runtime.snapshot().context.unwrap();
    assert_eq!(snapshot.provider_prompt_tokens, Some(11_000));
    // Idle: computed fresh, also through the protocol.
    let mut reply = runtime.dispatch(RuntimeCommand::Context).await;
    for _ in 0..100 {
        if reply.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        reply = runtime.dispatch(RuntimeCommand::Context).await;
    }
    let reply = reply.unwrap();
    let RuntimeReply::Context { usage } = reply else {
        panic!("unexpected reply")
    };
    assert_eq!(usage, *snapshot);
    // A new conversation drops back to just the system prompt.
    // The run task may still be releasing the agent right after `Completed`.
    let mut reset = runtime.new_session();
    for _ in 0..100 {
        if reset.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        reset = runtime.new_session();
    }
    reset.unwrap();
    let reset = runtime.snapshot().context.unwrap();
    assert_eq!(reset.messages, 1);
    assert!(reset.estimated_tokens < snapshot.estimated_tokens);
    runtime.shutdown().await;
}

/// docs/cache-hit-rate: per-request and conversation hit rates, reset by /new.
#[tokio::test]
async fn cache_hits_accumulate_and_reset_with_the_conversation() {
    let dir = workspace();
    let model = scripted(vec![
        (
            call("a", "read_file", json!({"path":"small.txt"})),
            // DeepSeek style; first request of a conversation mostly misses.
            json!({"prompt_tokens": 1000, "prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 1000}),
        ),
        (
            call("b", "read_file", json!({"path":"small.txt"})),
            // A request without cache fields: unknown, not 0%.
            json!({"prompt_tokens": 1100}),
        ),
        (
            json!({"role":"assistant","content":"done"}),
            // OpenAI-compatible style (DashScope/GLM/Kimi).
            json!({"prompt_tokens": 1200, "prompt_tokens_details": {"cached_tokens": 1024}}),
        ),
    ]);
    let runtime = RuntimeHandle::new(agent(dir.path(), model));
    assert_eq!(
        runtime.snapshot().context.unwrap().cache.session_percent(),
        None
    );
    let mut events = runtime.subscribe();
    runtime.submit("x").unwrap();
    let mut reported = Vec::new();
    loop {
        match events.recv().await.unwrap().event {
            RuntimeEvent::Progress {
                event: ProgressEvent::ContextUsage { usage },
            } => reported.push(usage.cache.last.map(|c| c.hit_percent())),
            RuntimeEvent::Completed { .. } => break,
            _ => {}
        }
    }
    assert_eq!(reported, [Some(0), None, Some(85)]);
    let cache = runtime.snapshot().context.unwrap().cache;
    assert_eq!(cache.requests, 2);
    assert_eq!((cache.cached_tokens, cache.prompt_tokens), (1024, 2200));
    assert_eq!(cache.session_percent(), Some(46));
    let mut reset = runtime.new_session();
    for _ in 0..100 {
        if reset.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        reset = runtime.new_session();
    }
    reset.unwrap();
    let cache = runtime.snapshot().context.unwrap().cache;
    assert_eq!(cache, mako_runtime::CacheStats::default());
    runtime.shutdown().await;
}

#[tokio::test]
async fn model_switch_drops_old_prompt_baseline_but_keeps_session_cache_totals() {
    let dir = workspace();
    let model = scripted(vec![(
        json!({"role":"assistant","content":"hi"}),
        json!({"prompt_tokens":42000,"prompt_cache_hit_tokens":21000,"prompt_cache_miss_tokens":21000}),
    )]);
    let mut agent = agent(dir.path(), model);
    agent.run("x").await.unwrap();
    let before = agent.context_usage().unwrap();
    assert_eq!(before.provider_prompt_tokens, Some(42_000));
    assert_eq!(before.cache.last.unwrap().hit_percent(), 50);
    agent
        .switch_model(Box::new(Scripted::default()), "next", "small")
        .unwrap();
    let after = agent.context_usage().unwrap();
    assert_eq!(after.provider_prompt_tokens, None);
    assert!(after.estimated_tokens < 42_000);
    assert!(after.cache.last.is_none());
    assert_eq!(after.cache.session_percent(), Some(50));
}
