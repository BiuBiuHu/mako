//! Todo list and plan mode (docs/todos-plan-mode/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, CancellationToken, ProgressEvent, Session, TodoStatus};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

/// Each recorded request: the messages sent and the tool names offered.
type Requests = Arc<Mutex<Vec<(Vec<Message>, Vec<String>)>>>;

#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Requests,
}
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        let names = tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        self.requests
            .lock()
            .unwrap()
            .push((messages.to_vec(), names));
        Ok(Completion {
            message: self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("script ran out"),
            usage: Value::Null,
        })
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
    fn requests(&self) -> Vec<(Vec<Message>, Vec<String>)> {
        self.requests.lock().unwrap().clone()
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}
fn answer(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

fn agent(dir: &std::path::Path, recorder: &Recorder) -> Agent {
    let tools = WorkspaceTools::new(
        dir,
        Permissions {
            write: true,
            shell: true,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    Agent::new(
        Box::new(recorder.clone()),
        tools,
        "test",
        "test",
        8,
        1 << 24,
    )
}

async fn run(
    agent: &mut Agent,
    prompt: &str,
) -> (Result<mako_runtime::RunResult>, Vec<ProgressEvent>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let result = agent
        .run_with_control(prompt, &CancellationToken::new(), &move |e| {
            sink.lock().unwrap().push(e)
        })
        .await;
    let events = events.lock().unwrap().clone();
    (result, events)
}

#[tokio::test]
async fn todos_are_stored_emitted_and_injected_into_the_next_request() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call(
            "t1",
            "update_todos",
            json!({"todos":[{"content":"读代码","status":"completed"},{"content":"改实现","status":"in_progress"},{"content":"跑测试","status":"pending"}]}),
        ),
        answer("进行中"),
    ]);
    let mut agent = agent(temp.path(), &recorder);
    let (result, events) = run(&mut agent, "多步骤任务").await;
    assert_eq!(result.unwrap().text, "进行中");
    assert_eq!(agent.session.todos.len(), 3);
    assert_eq!(agent.session.todos[1].status, TodoStatus::InProgress);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::TodosUpdated { todos } if todos.len() == 3))
    );
    let requests = recorder.requests();
    assert!(requests[0].1.contains(&"update_todos".to_owned()));
    // Plan-only tool is not offered outside plan mode.
    assert!(!requests[0].1.contains(&"present_plan".to_owned()));
    // The second request (after the tool result) carries the list in the system prompt.
    let system = requests[1].0[0].content.clone().unwrap();
    assert!(system.contains("[x] 读代码"), "{system}");
    assert!(system.contains("[>] 改实现"));
    assert!(system.contains("[ ] 跑测试"));
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn invalid_todos_return_a_tool_error_and_keep_the_old_list() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call(
            "t1",
            "update_todos",
            json!({"todos":[{"content":"a","status":"pending"}]}),
        ),
        call(
            "t2",
            "update_todos",
            json!({"todos":[{"content":"a","status":"in_progress"},{"content":"b","status":"in_progress"}]}),
        ),
        answer("ok"),
    ]);
    let mut agent = agent(temp.path(), &recorder);
    let (result, events) = run(&mut agent, "x").await;
    result.unwrap();
    assert_eq!(agent.session.todos.len(), 1);
    let failed = events.iter().any(|e| {
        matches!(e, ProgressEvent::ToolFinished { name, result, .. }
            if name == "update_todos" && result["ok"] == false)
    });
    assert!(failed);
}

#[tokio::test]
async fn todos_survive_resume_and_old_sessions_still_load() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("s.json");
    let recorder = Recorder::new(vec![
        call(
            "t1",
            "update_todos",
            json!({"todos":[{"content":"保存我","status":"pending"}]}),
        ),
        answer("ok"),
    ]);
    let mut first = agent(temp.path(), &recorder);
    first.set_session(&path, false).unwrap();
    run(&mut first, "x").await.0.unwrap();

    let mut resumed = agent(temp.path(), &Recorder::default());
    resumed.set_session(&path, true).unwrap();
    assert_eq!(resumed.session.todos[0].content, "保存我");

    // A session written before this feature has no "todos" field.
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    raw.as_object_mut().unwrap().remove("todos");
    let old = temp.path().join("old.json");
    std::fs::write(&old, raw.to_string()).unwrap();
    let loaded = Session::load(&old, "test", "test", &temp.path().canonicalize().unwrap()).unwrap();
    assert!(loaded.todos.is_empty());
    // And an empty list is not written at all, keeping old readers happy.
    let mut fresh = agent(temp.path(), &Recorder::new(vec![answer("hi")]));
    let fresh_path = temp.path().join("fresh.json");
    fresh.set_session(&fresh_path, false).unwrap();
    run(&mut fresh, "x").await.0.unwrap();
    assert!(
        !std::fs::read_to_string(&fresh_path)
            .unwrap()
            .contains("\"todos\":")
    );
}

#[tokio::test]
async fn plan_toggle_is_local_and_does_not_call_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::default();
    let mut agent = agent(temp.path(), &recorder);
    let (result, events) = run(&mut agent, "/plan").await;
    assert!(result.unwrap().text.contains("计划模式"));
    assert!(agent.plan_mode());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::PlanModeChanged { enabled: true }))
    );
    let (result, _) = run(&mut agent, "/plan off").await;
    assert!(result.unwrap().text.contains("退出"));
    assert!(!agent.plan_mode());
    let (result, _) = run(&mut agent, "/approve").await;
    assert!(result.unwrap().text.contains("不在计划模式"));
    assert!(recorder.requests().is_empty());
    // Toggles leave no trace in the transcript.
    assert_eq!(agent.session.messages.len(), 1);
    // "/planner" is not the plan command.
    let recorder = Recorder::new(vec![answer("普通任务")]);
    let mut other = self::agent(temp.path(), &recorder);
    run(&mut other, "/planner").await.0.unwrap();
    assert!(!other.plan_mode());
}

#[tokio::test]
async fn plan_mode_hides_and_blocks_side_effects_then_approve_implements() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        // Read-only investigation is allowed.
        call("r1", "list_files", json!({"path":"."})),
        // A hallucinated write must be refused even though it was not offered.
        call("w1", "write_file", json!({"path":"x.txt","content":"nope"})),
        call(
            "p1",
            "present_plan",
            json!({"plan":"1. 新建 x.txt\n2. 验证"}),
        ),
        // After /approve:
        call("w2", "write_file", json!({"path":"x.txt","content":"yes"})),
        answer("已完成"),
    ]);
    let mut agent = agent(temp.path(), &recorder);
    let (result, events) = run(&mut agent, "/plan 新建 x.txt").await;
    let result = result.unwrap();
    assert_eq!(result.text, "1. 新建 x.txt\n2. 验证");
    assert!(agent.plan_mode());
    assert!(!temp.path().join("x.txt").exists());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::PlanProposed { plan } if plan.contains("新建")))
    );
    let denied = events.iter().any(|e| {
        matches!(e, ProgressEvent::ToolFinished { name, result, .. }
            if name == "write_file" && result["denied"] == true)
    });
    assert!(denied);
    let requests = recorder.requests();
    let offered = &requests[0].1;
    for hidden in ["write_file", "edit_file", "run_command"] {
        assert!(!offered.contains(&hidden.to_owned()), "{hidden} offered");
    }
    assert!(offered.contains(&"present_plan".to_owned()));
    assert!(offered.contains(&"read_file".to_owned()));
    let system = requests[0].0[0].content.clone().unwrap();
    assert!(system.contains("PLAN MODE IS ACTIVE"));
    // The user task (not "/plan ...") is what the model sees.
    let last_user = requests[0]
        .0
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .unwrap();
    assert_eq!(last_user.content.as_deref(), Some("新建 x.txt"));
    agent.session.validate().unwrap();
    assert_eq!(agent.session.messages.last().unwrap().role, "assistant");

    let (result, events) = run(&mut agent, "/approve 内容写 yes").await;
    assert_eq!(result.unwrap().text, "已完成");
    assert!(!agent.plan_mode());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::PlanModeChanged { enabled: false }))
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("x.txt")).unwrap(),
        "yes"
    );
    let requests = recorder.requests();
    let after = requests.last().unwrap();
    assert!(after.1.contains(&"write_file".to_owned()));
    assert!(!after.1.contains(&"present_plan".to_owned()));
    let approve = after.0.iter().rev().find(|m| m.role == "user").unwrap();
    let approve = approve.content.as_deref().unwrap();
    assert!(approve.contains("approved the plan"));
    assert!(approve.contains("内容写 yes"));
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn present_plan_outside_plan_mode_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("p1", "present_plan", json!({"plan":"x"})),
        answer("done"),
    ]);
    let mut agent = agent(temp.path(), &recorder);
    let (result, events) = run(&mut agent, "x").await;
    assert_eq!(result.unwrap().text, "done");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ProgressEvent::PlanProposed { .. }))
    );
}

#[tokio::test]
async fn new_conversation_clears_todos() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call(
            "t1",
            "update_todos",
            json!({"todos":[{"content":"旧任务","status":"pending"}]}),
        ),
        answer("ok"),
        answer("新会话"),
    ]);
    let runtime = mako_runtime::RuntimeHandle::new(agent(temp.path(), &recorder));
    let mut events = runtime.subscribe();
    let wait = async |events: &mut tokio::sync::broadcast::Receiver<
        mako_runtime::EventEnvelope,
    >| loop {
        if let mako_runtime::RuntimeEvent::Completed { .. } = events.recv().await.unwrap().event {
            break;
        }
    };
    runtime.submit("x").unwrap();
    wait(&mut events).await;
    let mut reset = runtime.new_session();
    for _ in 0..100 {
        if reset.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        reset = runtime.new_session();
    }
    reset.unwrap();
    runtime.submit("y").unwrap();
    wait(&mut events).await;
    let requests = recorder.requests();
    let system = requests.last().unwrap().0[0].content.clone().unwrap();
    assert!(!system.contains("旧任务"), "{system}");
    assert!(
        requests[1].0[0]
            .content
            .as_deref()
            .unwrap()
            .contains("旧任务")
    );
    runtime.shutdown().await;
}
