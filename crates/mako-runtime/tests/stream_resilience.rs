//! Broken model connections (docs/stream-resilience, triage M-01/M-04): retried
//! without repeating actions, and `/retry` resumes a paused goal as a goal.
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, GoalLimits, GoalStatus, ProgressEvent, RuntimeHandle, RuntimeSnapshot, RuntimeStatus,
};
use mako_sdk::{
    Completion, Message, ModelProvider, Permissions, StreamInterrupted, WorkspaceTools,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

/// One scripted step: a reply, a broken connection, or another error.
enum Step {
    Reply(Value),
    Interrupted,
    Other,
}

#[derive(Clone, Default)]
struct Flaky {
    steps: Arc<Mutex<VecDeque<Step>>>,
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
}

#[async_trait]
impl ModelProvider for Flaky {
    async fn complete(&self, messages: &[Message], _: &[Value]) -> Result<Completion> {
        self.requests.lock().unwrap().push(messages.to_vec());
        match self.steps.lock().unwrap().pop_front().expect("script ran out") {
            Step::Reply(value) => Ok(Completion {
                message: serde_json::from_value(value).unwrap(),
                usage: Value::Null,
            }),
            Step::Interrupted => Err(StreamInterrupted {
                message: "读取模型流失败: error decoding response body: Software caused connection abort (os error 53)".into(),
            }
            .into()),
            Step::Other => anyhow::bail!("模型 API HTTP 400: bad request"),
        }
    }
}

impl Flaky {
    fn new(steps: Vec<Step>) -> Self {
        let flaky = Self::default();
        flaky.steps.lock().unwrap().extend(steps);
        flaky
    }
    fn agent(&self, dir: &std::path::Path, max_steps: usize) -> Agent {
        let tools = WorkspaceTools::new(dir, Permissions::default()).unwrap();
        Agent::new(
            Box::new(self.clone()),
            tools,
            "test",
            "test",
            max_steps,
            1_000_000,
        )
    }
    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().unwrap().clone()
    }
}

fn list_call(id: &str) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":"list_files","arguments":"{\"path\":\".\"}"}}]})
}

fn tool_results(messages: &[Message]) -> usize {
    messages.iter().filter(|m| m.role == "tool").count()
}

#[tokio::test]
async fn interrupted_stream_is_retried_with_the_same_transcript_and_no_repeated_tools() {
    let temp = tempfile::tempdir().unwrap();
    let flaky = Flaky::new(vec![
        Step::Reply(list_call("a")),
        Step::Interrupted,
        Step::Interrupted,
        Step::Reply(json!({"role":"assistant","content":"完成"})),
    ]);
    let mut agent = flaky.agent(temp.path(), 10);
    let events = Mutex::new(Vec::new());
    let emit = |event: ProgressEvent| {
        if let ProgressEvent::ModelRetry {
            attempt,
            max_attempts,
            ..
        } = event
        {
            events.lock().unwrap().push((attempt, max_attempts));
        }
    };
    let result = agent
        .run_with_control("看看项目", &Default::default(), &emit)
        .await
        .unwrap();
    assert_eq!(result.text, "完成");
    assert_eq!(*events.lock().unwrap(), vec![(1, 2), (2, 2)]);
    let requests = flaky.requests();
    assert_eq!(requests.len(), 4);
    // The retries resend exactly the transcript of the broken request.
    let json = |m: &[Message]| serde_json::to_string(m).unwrap();
    assert_eq!(json(&requests[1]), json(&requests[2]));
    assert_eq!(json(&requests[1]), json(&requests[3]));
    // The tool from the first step ran once; nothing of the broken replies was kept.
    assert_eq!(tool_results(&agent.session.messages), 1);
    assert_eq!(
        agent.session.messages.last().unwrap().content.as_deref(),
        Some("完成")
    );
}

#[tokio::test]
async fn persistent_interruption_fails_after_the_retries_and_retry_continues() {
    let temp = tempfile::tempdir().unwrap();
    let flaky = Flaky::new(vec![
        Step::Reply(list_call("a")),
        Step::Interrupted,
        Step::Interrupted,
        Step::Interrupted,
        Step::Reply(json!({"role":"assistant","content":"接着做完了"})),
    ]);
    let mut agent = flaky.agent(temp.path(), 10);
    let error = agent.run("看看项目").await.unwrap_err();
    let text = format!("{error:#}");
    assert!(
        text.contains("连续中断 3 次") && text.contains("os error 53"),
        "{text}"
    );
    assert_eq!(agent.session.messages.last().unwrap().role, "tool");
    // /retry continues from the saved tool result; the tool is not run again.
    let done = agent
        .continue_with_control(&Default::default(), &|_| {})
        .await
        .unwrap();
    assert_eq!(done.text, "接着做完了");
    assert_eq!(tool_results(&agent.session.messages), 1);
}

#[tokio::test]
async fn other_errors_are_not_retried() {
    let temp = tempfile::tempdir().unwrap();
    let flaky = Flaky::new(vec![Step::Other]);
    let mut agent = flaky.agent(temp.path(), 10);
    assert!(agent.run("你好").await.is_err());
    assert_eq!(flaky.requests().len(), 1);
}

#[tokio::test]
async fn cancel_during_the_retry_wait_stops_at_once() {
    let temp = tempfile::tempdir().unwrap();
    let flaky = Flaky::new(vec![Step::Interrupted, Step::Interrupted]);
    let mut agent = flaky.agent(temp.path(), 10);
    let token = mako_runtime::CancellationToken::new();
    let cancel = token.clone();
    let emit = move |event: ProgressEvent| {
        if matches!(event, ProgressEvent::ModelRetry { .. }) {
            cancel.cancel();
        }
    };
    let started = std::time::Instant::now();
    let error = agent
        .run_with_control("你好", &token, &emit)
        .await
        .unwrap_err();
    assert!(
        error.downcast_ref::<mako_runtime::Cancelled>().is_some(),
        "{error:#}"
    );
    assert!(started.elapsed() < Duration::from_millis(900));
    assert_eq!(flaky.requests().len(), 1);
}

async fn finished(runtime: &RuntimeHandle) -> RuntimeSnapshot {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(15), async {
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

/// The screenshot case: a goal paused by a broken stream. `/retry` (and Enter)
/// must resume the goal, not run one plain step outside it.
#[tokio::test]
async fn retry_resumes_a_goal_paused_by_a_broken_stream() {
    let temp = tempfile::tempdir().unwrap();
    let flaky = Flaky::new(vec![
        Step::Interrupted,
        Step::Interrupted,
        Step::Interrupted,
        Step::Reply(
            json!({"role":"assistant","content":null,"tool_calls":[{"id":"g","type":"function","function":{"name":"update_goal","arguments":"{\"status\":\"complete\",\"summary\":\"好了\"}"}}]}),
        ),
        Step::Reply(json!({"role":"assistant","content":"目标完成"})),
    ]);
    let runtime = RuntimeHandle::new(flaky.agent(temp.path(), 10));
    runtime
        .set_goal("整理项目", &GoalLimits::default())
        .unwrap();
    let failed = finished(&runtime).await;
    assert_eq!(failed.status, RuntimeStatus::Failed, "{failed:?}");
    let goal = failed.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Paused);
    assert!(goal.note.as_deref().unwrap().contains("/goal resume"));

    runtime.continue_run().unwrap();
    let done = finished(&runtime).await;
    assert_eq!(done.status, RuntimeStatus::Completed, "{done:?}");
    assert_eq!(done.goal.unwrap().status, GoalStatus::Complete);
    assert_eq!(done.last_result.unwrap().text, "目标完成");
}
