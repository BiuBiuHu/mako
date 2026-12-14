use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, CancellationToken, CompactionReport, ProgressEvent, Session};
use mako_sdk::provider::{OutputTruncated, RequestOptions};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, ToolExecutor};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Each recorded request: the messages sent and how many tools were offered.
type Requests = Arc<Mutex<Vec<(Vec<Message>, usize)>>>;

/// Scripted model that records every request.
#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Requests,
    /// Options of every `complete_with_options` call (summary requests).
    options: Arc<Mutex<Vec<RequestOptions>>>,
}
/// A scripted reply with this content fails as `finish_reason: "length"`.
const TRUNCATED: &str = "<truncated>";
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.requests
            .lock()
            .unwrap()
            .push((messages.to_vec(), tools.len()));
        Ok(Completion {
            message: self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("script ran out"),
            usage: Value::Null,
        })
        .and_then(|completion| {
            if completion.message.content.as_deref() == Some(TRUNCATED) {
                Err(OutputTruncated { streaming: false }.into())
            } else {
                Ok(completion)
            }
        })
    }
    async fn complete_with_options(
        &self,
        messages: &[Message],
        tools: &[Value],
        options: &RequestOptions,
    ) -> Result<Completion> {
        self.options.lock().unwrap().push(*options);
        self.complete(messages, tools).await
    }
}
impl Recorder {
    fn new(replies: Vec<Value>) -> Self {
        let recorder = Self::default();
        recorder.replies.lock().unwrap().extend(
            replies
                .into_iter()
                .map(|v| serde_json::from_value::<Message>(v).unwrap()),
        );
        recorder
    }
    fn summary_requests(&self) -> Vec<Vec<Message>> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, tools)| *tools == 0)
            .map(|(m, _)| m.clone())
            .collect()
    }
}

/// A single read-only tool that returns `size` bytes of output.
struct Big {
    root: PathBuf,
    size: usize,
}
#[async_trait]
impl ToolExecutor for Big {
    fn root(&self) -> &Path {
        &self.root
    }
    fn permissions(&self) -> Permissions {
        Permissions::default()
    }
    fn definitions(&self) -> Vec<Value> {
        vec![
            json!({"type":"function","function":{"name":"big","description":"returns output","parameters":{"type":"object","properties":{}}}}),
        ]
    }
    async fn execute(&self, _: &str, _: &str) -> Value {
        json!({"ok":true,"result":"o".repeat(self.size)})
    }
}

fn call(id: &str) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":"big","arguments":"{}"}}]})
}
fn text(content: &str) -> Value {
    json!({"role":"assistant","content":content})
}

fn agent(recorder: &Recorder, dir: &Path, size: usize, max_bytes: usize) -> Agent {
    let mut agent = Agent::new(
        Box::new(recorder.clone()),
        Big {
            root: dir.canonicalize().unwrap(),
            size,
        },
        "test",
        "test",
        30,
        max_bytes,
    );
    agent.set_max_context_tokens(8192);
    agent
}

async fn run(agent: &mut Agent, prompt: &str) -> (Result<String>, Vec<ProgressEvent>) {
    let events = Mutex::new(Vec::new());
    let result = agent
        .run_with_control(prompt, &CancellationToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .await
        .map(|r| r.text);
    (result, events.into_inner().unwrap())
}

fn compactions(events: &[ProgressEvent]) -> Vec<CompactionReport> {
    events
        .iter()
        .filter_map(|e| match e {
            ProgressEvent::ContextCompacted { report } => Some(report.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn pruning_old_tool_output_is_enough_and_needs_no_summary_call() {
    let dir = tempfile::tempdir().unwrap();
    let mut script: Vec<Value> = (0..14).map(|i| call(&format!("c{i}"))).collect();
    script.push(text("全部完成"));
    let recorder = Recorder::new(script);
    let mut agent = agent(&recorder, dir.path(), 1500, 10_000_000);
    // Leave room for the eight recent results plus the todo prompt/tool schema,
    // while fourteen full results still exceed the automatic compaction threshold.
    agent.set_max_context_tokens(10_000);
    let (result, events) = run(&mut agent, "读取十四次").await;
    assert_eq!(result.unwrap(), "全部完成");
    let reports = compactions(&events);
    assert!(!reports.is_empty(), "expected an automatic compaction");
    assert!(
        reports
            .iter()
            .all(|r| !r.manual && r.summarized_messages == 0)
    );
    assert!(reports.iter().any(|r| r.pruned_tool_results > 0));
    assert!(recorder.summary_requests().is_empty());
    agent.session.validate().unwrap();
    // The original request survives verbatim.
    assert_eq!(
        agent.session.messages[1].content.as_deref(),
        Some("读取十四次")
    );
}

#[tokio::test]
async fn manual_compact_summarizes_with_focus_and_archives_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("chat.session.json");
    let recorder = Recorder::new(vec![text("第一题的答案"), text("摘要：用户问了第一题")]);
    let mut agent = agent(&recorder, dir.path(), 10, 10_000_000);
    agent.set_session(&session, false).unwrap();
    assert_eq!(run(&mut agent, "任务一").await.0.unwrap(), "第一题的答案");

    let (result, events) = run(&mut agent, "/compact 数据库迁移").await;
    assert!(result.unwrap().contains("已压缩上下文"));
    let reports = compactions(&events);
    assert_eq!(reports.len(), 1);
    assert!(reports[0].manual);
    assert_eq!(reports[0].summarized_messages, 1);

    let summaries = recorder.summary_requests();
    assert_eq!(summaries.len(), 1);
    assert!(
        summaries[0][0]
            .content
            .as_deref()
            .unwrap()
            .contains("数据库迁移")
    );
    assert!(
        summaries[0][1]
            .content
            .as_deref()
            .unwrap()
            .contains("任务一")
    );

    // /compact is not recorded as a user turn; the summary replaces the old request.
    let messages = &agent.session.messages;
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1].role, "user");
    assert!(
        messages[1]
            .content
            .as_deref()
            .unwrap()
            .contains("摘要：用户问了第一题")
    );
    assert_eq!(messages[2].content.as_deref(), Some("第一题的答案"));
    assert!(!messages.iter().any(|m| {
        m.content
            .as_deref()
            .is_some_and(|c| c.starts_with("/compact"))
    }));

    // The pre-compaction conversation is archived next to the session file.
    let archive = dir.path().join("chat.session.json.compact-1.json");
    let archived: Session = serde_json::from_slice(&std::fs::read(archive).unwrap()).unwrap();
    assert_eq!(archived.messages[1].content.as_deref(), Some("任务一"));
    // The saved session is the compacted one and still loads.
    let saved = Session::load(
        &session,
        "test",
        "test",
        &dir.path().canonicalize().unwrap(),
    )
    .unwrap();
    assert_eq!(saved.messages.len(), 3);
}

#[tokio::test]
async fn automatic_compaction_stops_after_three_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1"),
        text("摘要一"),
        call("c2"),
        text("摘要二"),
        call("c3"),
        text("摘要三"),
        call("c4"),
    ]);
    // Each tool result alone is above the 80% threshold, so pruning never helps.
    let mut agent = agent(&recorder, dir.path(), 30_000, 50_000);
    let (result, events) = run(&mut agent, "不断读取大文件").await;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("/compact"), "{error}");
    assert_eq!(compactions(&events).len(), 3);
    assert_eq!(recorder.summary_requests().len(), 3);
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn short_conversation_is_left_untouched_by_manual_compact() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![]);
    let mut agent = agent(&recorder, dir.path(), 10, 10_000_000);
    let (result, events) = run(&mut agent, "/compact").await;
    assert_eq!(result.unwrap(), "上下文已经很短，无需压缩。");
    assert!(compactions(&events).is_empty());
    assert_eq!(agent.session.messages.len(), 1);
}

#[tokio::test]
async fn summary_request_turns_thinking_off_and_sets_its_own_output_limit() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![text("答案"), text("摘要")]);
    let mut agent = agent(&recorder, dir.path(), 10, 10_000_000);
    run(&mut agent, "任务一").await.0.unwrap();
    run(&mut agent, "/compact").await.0.unwrap();
    let options = recorder.options.lock().unwrap().clone();
    assert_eq!(options.len(), 1);
    assert!(options[0].disable_thinking);
    assert_eq!(options[0].max_output_tokens, Some(32_768));
}

#[tokio::test]
async fn truncated_summary_is_retried_once_over_less_history() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1"),
        text("答一"),
        call("c2"),
        text("答二"),
        call("c3"),
        text("答三"),
        text(TRUNCATED),
        text("较短的摘要"),
    ]);
    let mut agent = agent(&recorder, dir.path(), 3000, 10_000_000);
    for task in ["任务一", "任务二", "任务三"] {
        run(&mut agent, task).await.0.unwrap();
    }
    let (result, events) = run(&mut agent, "/compact").await;
    assert!(result.unwrap().contains("已压缩上下文"));
    let summaries = recorder.summary_requests();
    assert_eq!(summaries.len(), 2);
    let first = summaries[0][1].content.clone().unwrap();
    let second = summaries[1][1].content.clone().unwrap();
    // The retry covers a strict prefix of the first attempt's history and
    // asks for a shorter summary.
    assert!(second.len() < first.len(), "{second}\n---\n{first}");
    assert!(second.contains("任务一"));
    assert!(
        summaries[1][0]
            .content
            .as_deref()
            .unwrap()
            .contains("cut off")
    );
    let report = &compactions(&events)[0];
    assert!(report.summarized_messages >= 1);
    // Messages after the smaller cut stay verbatim.
    let kept = &agent.session.messages;
    assert!(kept[1].content.as_deref().unwrap().contains("较短的摘要"));
    assert!(kept.iter().any(|m| m.content.as_deref() == Some("答三")));
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn summary_truncated_twice_leaves_the_session_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1"),
        text("答一"),
        call("c2"),
        text("答二"),
        call("c3"),
        text("答三"),
        text(TRUNCATED),
        text(TRUNCATED),
    ]);
    let mut agent = agent(&recorder, dir.path(), 3000, 10_000_000);
    for task in ["任务一", "任务二", "任务三"] {
        run(&mut agent, task).await.0.unwrap();
    }
    let before = agent.session.messages.len();
    let error = format!("{:#}", run(&mut agent, "/compact").await.0.unwrap_err());
    assert!(error.contains("缩小范围重试后摘要仍未完成"), "{error}");
    assert!(error.contains("length"), "{error}");
    assert_eq!(recorder.summary_requests().len(), 2);
    assert_eq!(agent.session.messages.len(), before);
}

#[tokio::test]
async fn single_turn_summary_that_is_truncated_is_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![text("答案"), text(TRUNCATED)]);
    let mut agent = agent(&recorder, dir.path(), 10, 10_000_000);
    run(&mut agent, "任务一").await.0.unwrap();
    let error = format!("{:#}", run(&mut agent, "/compact").await.0.unwrap_err());
    assert!(error.contains("生成摘要失败"), "{error}");
    assert_eq!(recorder.summary_requests().len(), 1);
    assert_eq!(agent.session.messages.len(), 3);
}
