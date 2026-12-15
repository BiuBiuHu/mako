//! `/init` (docs/init-command/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::Agent;
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

type Requests = Arc<Mutex<Vec<Vec<Message>>>>;

#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Requests,
}
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], _tools: &[Value]) -> Result<Completion> {
        self.requests.lock().unwrap().push(messages.to_vec());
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
    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().unwrap().clone()
    }
    fn last_user(&self, request: usize) -> String {
        self.requests()[request]
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .and_then(|m| m.content.clone())
            .unwrap()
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
fn agent(dir: &Path, recorder: &Recorder, write: bool) -> Agent {
    let tools = WorkspaceTools::new(
        dir,
        Permissions {
            write,
            shell: false,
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

#[tokio::test]
async fn init_creates_agents_md_and_reloads_the_project() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    let recorder = Recorder::new(vec![
        call("g", "glob", json!({"pattern":"Cargo.toml"})),
        call(
            "w",
            "write_file",
            json!({"path":"AGENTS.md","content":"# demo\n\nRun INIT_MARKER_TEST before committing.\n"}),
        ),
        answer("已生成 AGENTS.md"),
        answer("second turn"),
    ]);
    let mut agent = agent(temp.path(), &recorder, true);
    let result = agent.run("/init 重点写测试命令").await.unwrap();
    assert!(result.text.starts_with("已生成 AGENTS.md"));
    assert!(result.text.contains("已重新加载项目配置"));
    let prompt = recorder.last_user(0);
    assert!(prompt.contains("Create AGENTS.md"), "{prompt}");
    assert!(prompt.contains("Additional focus from the user: 重点写测试命令"));
    // The new instructions are loaded without /reload.
    assert_eq!(agent.project.instructions.len(), 1);
    agent.run("next").await.unwrap();
    let system = recorder.requests().last().unwrap()[0]
        .content
        .clone()
        .unwrap();
    assert!(system.contains("INIT_MARKER_TEST"), "{system}");
    agent.session.validate().unwrap();
}

#[tokio::test]
async fn init_improves_the_file_already_in_effect() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("CLAUDE.md"), "# Existing\nKEEP_ME\n").unwrap();
    let recorder = Recorder::new(vec![answer("没有需要修改的内容")]);
    let mut agent = agent(temp.path(), &recorder, true);
    agent.run("/init").await.unwrap();
    let prompt = recorder.last_user(0);
    assert!(prompt.contains("already has CLAUDE.md"), "{prompt}");
    assert!(prompt.contains("Do not create AGENTS.md"));
    assert!(!prompt.contains("Additional focus"));
    assert!(!temp.path().join("AGENTS.md").exists());
}

#[tokio::test]
async fn init_reports_when_no_file_was_written() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![answer("我没有写文件")]);
    let mut agent = agent(temp.path(), &recorder, true);
    let result = agent.run("/init").await.unwrap();
    assert!(result.text.contains("未检测到 AGENTS.md"));
}

#[tokio::test]
async fn init_refuses_without_write_access_or_in_plan_mode() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::default();
    let mut readonly = agent(temp.path(), &recorder, false);
    let result = readonly.run("/init").await.unwrap();
    assert!(result.text.contains("--allow-write"));
    assert_eq!(result.steps, 0);

    let mut planning = agent(temp.path(), &recorder, true);
    planning.run("/plan").await.unwrap();
    let result = planning.run("/init").await.unwrap();
    assert!(result.text.contains("/plan off"));
    assert!(recorder.requests().is_empty());
    assert!(!temp.path().join("AGENTS.md").exists());
}

#[tokio::test]
async fn similar_text_is_not_the_init_command() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![answer("ordinary")]);
    let mut agent = agent(temp.path(), &recorder, false);
    assert_eq!(agent.run("/initial setup").await.unwrap().text, "ordinary");
    assert_eq!(recorder.last_user(0), "/initial setup");
}
