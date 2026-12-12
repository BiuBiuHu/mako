//! P0 interaction fixes: plain `$` text, pause at the step limit, continue
//! without resending the prompt, and empty answers that do not fail the run.
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, RuntimeHandle, RuntimeReply, RuntimeStatus};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

type Seen = Arc<Mutex<Vec<Vec<Message>>>>;

struct Scripted {
    replies: Mutex<VecDeque<Message>>,
    seen: Seen,
}
#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, messages: &[Message], _: &[Value]) -> Result<Completion> {
        self.seen.lock().unwrap().push(messages.to_vec());
        Ok(Completion {
            message: self.replies.lock().unwrap().pop_front().unwrap(),
            usage: Value::Null,
        })
    }
}

fn agent(dir: &std::path::Path, replies: Vec<Value>, max_steps: usize) -> (Agent, Seen) {
    let seen = Seen::default();
    let provider = Scripted {
        replies: Mutex::new(
            replies
                .into_iter()
                .map(|v| serde_json::from_value(v).unwrap())
                .collect(),
        ),
        seen: seen.clone(),
    };
    let tools = WorkspaceTools::new(dir, Permissions::default()).unwrap();
    let agent = Agent::new(
        Box::new(provider),
        tools,
        "test",
        "test",
        max_steps,
        1_000_000,
    );
    (agent, seen)
}

fn list_call(id: &str) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":"list_files","arguments":"{\"path\":\".\"}"}}]})
}

fn users(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.role == "user")
        .filter_map(|m| m.content.clone())
        .collect()
}

#[tokio::test]
async fn dollar_prefixed_text_is_an_ordinary_message() {
    let temp = tempfile::tempdir().unwrap();
    let (mut agent, seen) = agent(
        temp.path(),
        vec![json!({"role":"assistant","content":"PATH 由 shell 设置"})],
        4,
    );
    let result = agent.run("$PATH 为什么是空的").await.unwrap();
    assert_eq!(result.text, "PATH 由 shell 设置");
    let sent = seen.lock().unwrap();
    assert_eq!(users(&sent[0]), vec!["$PATH 为什么是空的".to_owned()]);
}

#[tokio::test]
async fn step_limit_pauses_and_continue_resumes_without_a_new_user_message() {
    let temp = tempfile::tempdir().unwrap();
    let (mut agent, seen) = agent(
        temp.path(),
        vec![
            list_call("a"),
            list_call("b"),
            json!({"role":"assistant","content":"全部完成"}),
        ],
        2,
    );
    let paused = agent.run("整理项目").await.unwrap();
    assert!(paused.paused, "{}", paused.text);
    assert_eq!(paused.steps, 2);
    assert_eq!(
        agent.session.messages.last().unwrap().role,
        "tool",
        "the pause notice must not enter the transcript"
    );
    let done = agent
        .continue_with_control(&Default::default(), &|_| {})
        .await
        .unwrap();
    assert!(!done.paused);
    assert_eq!(done.text, "全部完成");
    let sent = seen.lock().unwrap();
    assert_eq!(users(sent.last().unwrap()), vec!["整理项目".to_owned()]);
}

#[tokio::test]
async fn continue_refuses_when_the_last_task_already_finished() {
    let temp = tempfile::tempdir().unwrap();
    let (mut agent, _) = agent(
        temp.path(),
        vec![json!({"role":"assistant","content":"好了"})],
        4,
    );
    agent.run("你好").await.unwrap();
    let error = agent
        .continue_with_control(&Default::default(), &|_| {})
        .await
        .unwrap_err();
    assert!(error.to_string().contains("没有可继续的任务"), "{error}");
}

#[tokio::test]
async fn empty_answer_is_retried_once_then_ends_without_failing() {
    let temp = tempfile::tempdir().unwrap();
    let (mut agent, seen) = agent(
        temp.path(),
        vec![
            json!({"role":"assistant","content":""}),
            json!({"role":"assistant","content":"第二次给出了答案"}),
        ],
        4,
    );
    assert_eq!(agent.run("问题").await.unwrap().text, "第二次给出了答案");
    // The retry re-sent the same transcript: no empty assistant message was stored.
    {
        let sent = seen.lock().unwrap();
        assert_eq!(sent[0].len(), sent[1].len());
    }

    let (mut agent, _) = agent_pair_empty(temp.path());
    let result = agent.run("问题").await.unwrap();
    assert!(result.text.contains("没有给出正文"), "{}", result.text);
    assert_eq!(agent.session.messages.last().unwrap().role, "user");
}

fn agent_pair_empty(dir: &std::path::Path) -> (Agent, Seen) {
    agent(
        dir,
        vec![
            json!({"role":"assistant","content":""}),
            json!({"role":"assistant","content":"  "}),
        ],
        4,
    )
}

#[tokio::test]
async fn runtime_continue_command_starts_a_run_from_current_state() {
    let temp = tempfile::tempdir().unwrap();
    let (agent, seen) = agent(
        temp.path(),
        vec![
            list_call("a"),
            json!({"role":"assistant","content":"继续完成"}),
        ],
        1,
    );
    let runtime = RuntimeHandle::new(agent);
    runtime.submit("开始").unwrap();
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Completed);
    assert!(snapshot.last_result.unwrap().paused);

    let command = serde_json::from_value(json!({"type":"continue"})).unwrap();
    let reply = runtime.dispatch(command).await.unwrap();
    assert!(matches!(reply, RuntimeReply::Started { run_id: 2 }));
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.last_result.unwrap().text, "继续完成");
    assert_eq!(
        users(seen.lock().unwrap().last().unwrap()),
        vec!["开始".to_owned()]
    );
}

async fn finished(runtime: &RuntimeHandle) -> mako_runtime::RuntimeSnapshot {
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
