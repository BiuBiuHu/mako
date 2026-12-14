//! Goal mode (docs/goal-mode/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, GoalLimits, GoalStatus, RuntimeCommand, RuntimeHandle, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus,
};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

type Requests = Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>;

/// Scripted replies; records every request; optionally pauses the goal on a call.
#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Requests,
    tokens: u64,
    pause_on: Option<usize>,
    runtime: Arc<OnceLock<RuntimeHandle>>,
}
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        let names = tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let count = {
            let mut requests = self.requests.lock().unwrap();
            requests.push((messages.to_vec(), names));
            requests.len()
        };
        if self.pause_on == Some(count) {
            self.runtime.get().unwrap().pause_goal().unwrap();
        }
        Ok(Completion {
            message: self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("script ran out"),
            usage: json!({"total_tokens": self.tokens}),
        })
    }
}
impl Recorder {
    fn new(replies: Vec<Value>) -> Self {
        let recorder = Self::default();
        recorder.push(replies);
        recorder
    }
    fn push(&self, replies: Vec<Value>) {
        self.replies.lock().unwrap().extend(
            replies
                .into_iter()
                .map(|v| serde_json::from_value::<Message>(v).unwrap()),
        );
    }
    fn requests(&self) -> Vec<(Vec<Message>, Vec<String>)> {
        self.requests.lock().unwrap().clone()
    }
    fn left(&self) -> usize {
        self.replies.lock().unwrap().len()
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}
fn write(id: &str, path: &str) -> Value {
    call(id, "write_file", json!({"path":path,"content":id}))
}
fn answer(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

fn runtime(dir: &std::path::Path, recorder: &Recorder) -> RuntimeHandle {
    let tools = WorkspaceTools::new(
        dir,
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let agent = Agent::new(
        Box::new(recorder.clone()),
        tools,
        "test",
        "test",
        8,
        1 << 24,
    );
    let runtime = RuntimeHandle::new(agent);
    let _ = recorder.runtime.set(runtime.clone());
    runtime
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

fn last_user(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .and_then(|m| m.content.clone())
        .unwrap()
}

#[tokio::test]
async fn goal_runs_turn_after_turn_until_the_model_reports_completion() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        write("w1", "a.txt"),
        answer("第一轮完成了 a"),
        write("w2", "b.txt"),
        call(
            "g1",
            "update_goal",
            json!({"status":"complete","summary":"a.txt 和 b.txt 都已存在"}),
        ),
        answer("目标完成"),
    ]);
    let runtime = runtime(temp.path(), &recorder);
    runtime
        .set_goal("创建 a.txt 和 b.txt", &GoalLimits::default())
        .unwrap();
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Completed, "{snapshot:?}");
    let result = snapshot.last_result.unwrap();
    assert_eq!(result.text, "目标完成");
    let goal = result.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Complete);
    assert_eq!((goal.turns, goal.total_turns), (2, 2));
    assert_eq!(goal.note.as_deref(), Some("a.txt 和 b.txt 都已存在"));
    assert_eq!(goal.tokens_used, 0);
    assert_eq!(snapshot.goal.unwrap().status, GoalStatus::Complete);
    assert!(temp.path().join("a.txt").exists() && temp.path().join("b.txt").exists());

    let requests = recorder.requests();
    assert_eq!(requests.len(), 5);
    let (first, tools) = &requests[0];
    let system = first[0].content.as_deref().unwrap();
    assert!(system.contains("ACTIVE GOAL") && system.contains("创建 a.txt 和 b.txt"));
    assert!(tools.contains(&"update_goal".to_owned()), "{tools:?}");
    assert!(last_user(first).starts_with("[Mako goal start]"));
    // Turn 2 begins with the runtime's continuation, not a user message.
    let continuation = last_user(&requests[2].0);
    assert!(
        continuation.starts_with("[Mako goal continuation]") && continuation.contains("Turn 2/20"),
        "{continuation}"
    );
    // The stopped goal is no longer advertised and its tool is gone.
    assert!(
        runtime
            .transcript()
            .unwrap()
            .iter()
            .any(|e| e.role == "goal")
    );
    let context = runtime.context_usage().unwrap();
    assert!(context.system_tokens > 0);
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_turn_without_tool_calls_pauses_and_resume_continues() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![answer("请问要写到哪个文件？")]);
    let runtime = runtime(temp.path(), &recorder);
    runtime
        .set_goal("写一个文件", &GoalLimits::default())
        .unwrap();
    let snapshot = finished(&runtime).await;
    let goal = snapshot.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Paused);
    assert!(goal.note.as_deref().unwrap().contains("没有执行任何操作"));
    assert_eq!(recorder.requests().len(), 1);

    // An ordinary message does not restart the paused goal.
    recorder.push(vec![answer("好的")]);
    runtime.submit("写到 c.txt").unwrap();
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.goal.unwrap().status, GoalStatus::Paused);
    let (messages, tools) = recorder.requests().pop().unwrap();
    assert!(
        !messages[0]
            .content
            .as_deref()
            .unwrap()
            .contains("ACTIVE GOAL")
    );
    assert!(!tools.contains(&"update_goal".to_owned()));

    recorder.push(vec![
        write("w1", "c.txt"),
        call(
            "g",
            "update_goal",
            json!({"status":"complete","summary":"c.txt 已写入"}),
        ),
        answer("完成"),
    ]);
    runtime.resume_goal(&GoalLimits::default()).unwrap();
    let snapshot = finished(&runtime).await;
    let goal = snapshot.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Complete);
    assert_eq!((goal.turns, goal.total_turns), (1, 2));
    let resumed = last_user(&recorder.requests()[2].0);
    assert!(resumed.contains("The user resumed the goal."), "{resumed}");
    // A complete goal cannot be resumed.
    assert!(runtime.resume_goal(&GoalLimits::default()).is_err());
    runtime.shutdown().await;
}

#[tokio::test]
async fn turn_budget_ends_with_a_toolless_wrap_up_that_cannot_act() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        write("w1", "1.txt"),
        answer("轮 1"),
        write("w2", "2.txt"),
        answer("轮 2"),
        // The wrap-up offers no tools; a hallucinated call is refused.
        write("w3", "3.txt"),
        answer("总结：完成了 1 和 2，还剩 3"),
    ]);
    let runtime = runtime(temp.path(), &recorder);
    let limits = GoalLimits {
        max_turns: Some(2),
        token_budget: None,
    };
    runtime.set_goal("写 1..3", &limits).unwrap();
    let snapshot = finished(&runtime).await;
    let result = snapshot.last_result.unwrap();
    assert_eq!(result.text, "总结：完成了 1 和 2，还剩 3");
    let goal = result.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::BudgetLimited);
    assert_eq!(goal.turns, 2);
    assert!(goal.note.as_deref().unwrap().contains("2 轮上限"));
    assert!(temp.path().join("2.txt").exists());
    assert!(!temp.path().join("3.txt").exists(), "wrap-up must not act");
    let requests = recorder.requests();
    let (wrap, tools) = &requests[4];
    assert!(tools.is_empty(), "{tools:?}");
    assert!(last_user(wrap).starts_with("[Mako goal budget]"));
    assert!(!wrap[0].content.as_deref().unwrap().contains("ACTIVE GOAL"));
    // Resuming grants a fresh turn allowance.
    recorder.push(vec![
        call(
            "g",
            "update_goal",
            json!({"status":"blocked","summary":"需要你确认 3.txt 内容"}),
        ),
        answer("受阻"),
    ]);
    runtime.resume_goal(&GoalLimits::default()).unwrap();
    let goal = finished(&runtime).await.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Blocked);
    assert_eq!((goal.turns, goal.total_turns), (1, 3));
    runtime.shutdown().await;
}

#[tokio::test]
async fn token_budget_is_cumulative_and_must_be_raised_to_resume() {
    let temp = tempfile::tempdir().unwrap();
    let mut recorder = Recorder::new(vec![
        write("w1", "1.txt"),
        answer("轮 1"),
        answer("预算用完的总结"),
    ]);
    recorder.tokens = 100;
    let runtime = runtime(temp.path(), &recorder);
    let limits = GoalLimits {
        max_turns: None,
        token_budget: Some(150),
    };
    runtime.set_goal("大任务", &limits).unwrap();
    let goal = finished(&runtime).await.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::BudgetLimited);
    assert_eq!(goal.tokens_used, 300);
    let error = runtime
        .resume_goal(&GoalLimits::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("token 预算已用完"), "{error}");
    assert_eq!(
        runtime.snapshot().goal.unwrap().status,
        GoalStatus::BudgetLimited
    );
    recorder.push(vec![
        call(
            "g",
            "update_goal",
            json!({"status":"complete","summary":"done"}),
        ),
        answer("完成"),
    ]);
    runtime
        .resume_goal(&GoalLimits {
            max_turns: None,
            token_budget: Some(1000),
        })
        .unwrap();
    let goal = finished(&runtime).await.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Complete);
    assert_eq!(goal.tokens_used, 500);
    runtime.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_takes_effect_after_the_current_turn() {
    let temp = tempfile::tempdir().unwrap();
    let mut recorder = Recorder::new(vec![write("w1", "1.txt"), answer("轮 1")]);
    recorder.pause_on = Some(2);
    let runtime = runtime(temp.path(), &recorder);
    runtime
        .set_goal("持续工作", &GoalLimits::default())
        .unwrap();
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Completed);
    let goal = snapshot.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Paused);
    assert!(goal.note.as_deref().unwrap().contains("按你的要求暂停"));
    // The turn finished (its answer arrived) and no further turn started.
    assert_eq!(recorder.requests().len(), 2);
    assert_eq!(recorder.left(), 0);
    // Pausing an idle goal is refused with a clear message.
    assert!(runtime.pause_goal().is_err());
    runtime.shutdown().await;
}

struct Stuck;
#[async_trait]
impl ModelProvider for Stuck {
    async fn complete(&self, _: &[Message], _: &[Value]) -> Result<Completion> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn cancel_pauses_the_goal_and_saves_it_in_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("goal.session.json");
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut agent = Agent::new(Box::new(Stuck), tools, "test", "test", 8, 1 << 24);
    agent.set_session(&path, false).unwrap();
    let runtime = RuntimeHandle::new(agent);
    let run = runtime
        .set_goal("永远做不完", &GoalLimits::default())
        .unwrap();
    assert!(runtime.clear_goal().is_err(), "clear needs an idle runtime");
    assert!(runtime.set_goal("另一个", &GoalLimits::default()).is_err());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(runtime.snapshot().goal.unwrap().status, GoalStatus::Active);
    runtime.cancel(run);
    let snapshot = finished(&runtime).await;
    assert_eq!(snapshot.status, RuntimeStatus::Cancelled);
    let goal = snapshot.goal.unwrap();
    assert_eq!(goal.status, GoalStatus::Paused);
    assert!(goal.note.as_deref().unwrap().contains("已中断"));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["goal"]["status"], "paused");
    assert_eq!(saved["goal"]["objective"], "永远做不完");
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_goal_saved_as_active_is_paused_when_the_session_is_resumed() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("s.session.json");
    let session = json!({
        "version": 1, "provider": "test", "model": "test",
        "workspace": temp.path().canonicalize().unwrap(),
        "messages": [{"role":"system","content":"x"}],
        "goal": {"objective":"做完它","status":"active","turns":3,"total_turns":3,
                 "max_turns":20,"tokens_used":10,"elapsed_secs":5}
    });
    std::fs::write(&path, session.to_string()).unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut agent = Agent::new(
        Box::new(Recorder::default()),
        tools,
        "test",
        "test",
        8,
        1 << 24,
    );
    agent.set_session(&path, true).unwrap();
    let goal = agent.goal().unwrap();
    assert_eq!(goal.status, GoalStatus::Paused);
    assert!(goal.note.as_deref().unwrap().contains("会话恢复"));
    let runtime = RuntimeHandle::new(agent);
    assert_eq!(runtime.snapshot().goal.unwrap().objective, "做完它");
    // Clearing removes it from the session file as well.
    assert_eq!(runtime.clear_goal().unwrap().unwrap().objective, "做完它");
    assert!(runtime.snapshot().goal.is_none());
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved.get("goal").is_none());
    runtime.shutdown().await;
}

#[tokio::test]
async fn goals_are_typed_protocol_commands_and_respect_plan_mode() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![answer("已进入")]);
    let runtime = runtime(temp.path(), &recorder);
    let status: RuntimeCommand =
        serde_json::from_value(json!({"type":"goal","action":{"kind":"status"}})).unwrap();
    assert!(matches!(
        runtime.dispatch(status.clone()).await.unwrap(),
        RuntimeReply::Goal { goal: None }
    ));
    // Plan mode and goal mode exclude each other.
    runtime.submit("/plan").unwrap();
    finished(&runtime).await;
    let set: RuntimeCommand = serde_json::from_value(
        json!({"type":"goal","action":{"kind":"set","objective":"x","limits":{"max_turns":3}}}),
    )
    .unwrap();
    let error = runtime.dispatch(set.clone()).await.unwrap_err().to_string();
    assert!(error.contains("计划模式"), "{error}");
    assert!(runtime.snapshot().goal.is_none());
    // A `/goal` prompt is never parsed by the model loop.
    recorder.push(vec![answer("普通回答")]);
    runtime.submit("/plan off").unwrap();
    finished(&runtime).await;
    runtime.submit("/goal 这只是文本").unwrap();
    finished(&runtime).await;
    assert!(runtime.snapshot().goal.is_none());
    assert!(
        recorder
            .requests()
            .last()
            .unwrap()
            .0
            .iter()
            .any(|m| m.content.as_deref() == Some("/goal 这只是文本"))
    );
    // Invalid limits are rejected before anything starts.
    let bad: RuntimeCommand = serde_json::from_value(
        json!({"type":"goal","action":{"kind":"set","objective":"x","limits":{"max_turns":0}}}),
    )
    .unwrap();
    assert!(runtime.dispatch(bad).await.is_err());
    assert!(runtime.snapshot().goal.is_none());
    runtime.shutdown().await;
}
