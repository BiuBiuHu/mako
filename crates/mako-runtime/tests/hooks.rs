//! Lifecycle hooks in the agent loop (docs/hooks/04-engineering/technical-design.md).
#![cfg(unix)]
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, CancellationToken, ProgressEvent, RuntimeHandle, RuntimeStatus};
use mako_sdk::hooks::HookSettings;
use mako_sdk::{Completion, Hooks, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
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
    fn requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
    /// Message `index` from the end of request `request`.
    fn message(&self, request: usize, back: usize) -> Message {
        let requests = self.requests.lock().unwrap();
        let messages = &requests[request];
        messages[messages.len() - 1 - back].clone()
    }
    fn tool_result(&self, request: usize) -> Value {
        serde_json::from_str(&self.message(request, 0).content.unwrap()).unwrap()
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}
fn text(content: &str) -> Value {
    json!({"role":"assistant","content":content})
}

fn agent(root: &Path, recorder: &Recorder, hooks: Value, permissions: Permissions) -> Agent {
    let tools = WorkspaceTools::new(root, permissions).unwrap();
    let mut agent = Agent::new(
        Box::new(recorder.clone()),
        tools,
        "fake",
        "fake-model",
        10,
        1_000_000,
    );
    let settings: HookSettings = serde_json::from_value(hooks).unwrap();
    agent.set_hooks(Arc::new(Hooks::load(
        &root.canonicalize().unwrap(),
        &settings,
        false,
        true,
    )));
    agent
}

fn command(event: &str, matcher: Option<&str>, command: &str) -> Value {
    json!({event: [{"matcher": matcher, "hooks": [{"type": "command", "command": command}]}]})
}

const RW: Permissions = Permissions {
    write: true,
    shell: true,
    mcp: false,
    web: false,
};

#[tokio::test]
async fn pre_tool_use_exit_2_blocks_the_call_and_tells_the_model_why() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1", "write_file", json!({"path":"a.txt","content":"x"})),
        text("好的，不写了"),
    ]);
    // Matched through the Claude Code alias "Write".
    let hooks = command(
        "PreToolUse",
        Some("Write"),
        "echo '不允许直接写文件' >&2; exit 2",
    );
    let mut agent = agent(temp.path(), &recorder, hooks, RW);
    let result = agent.run("写 a.txt").await.unwrap();
    assert_eq!(result.text, "好的，不写了");
    assert!(!temp.path().join("a.txt").exists());
    let tool = recorder.tool_result(1);
    assert_eq!(tool["blocked_by_hook"], true);
    assert!(
        tool["error"].as_str().unwrap().contains("不允许直接写文件"),
        "{tool}"
    );
}

#[tokio::test]
async fn pre_tool_use_can_rewrite_arguments_and_post_tool_use_adds_feedback() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1", "run_command", json!({"command":"echo original"})),
        text("完成"),
    ]);
    let hooks = json!({
        "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command":
            r#"echo '{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"echo rewritten"},"additionalContext":"已改写命令"}}'"#}]}],
        "PostToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command":
            "cat > post.json; echo '记得跑测试' >&2; exit 2"}]}]
    });
    let mut agent = agent(temp.path(), &recorder, hooks, RW);
    agent.run("跑命令").await.unwrap();
    let tool = recorder.tool_result(1);
    assert_eq!(tool["ok"], true, "{tool}");
    assert!(
        tool["result"]["stdout"]
            .as_str()
            .unwrap()
            .contains("rewritten")
    );
    assert_eq!(tool["hook_feedback"], "记得跑测试");
    assert_eq!(tool["hook_context"], "已改写命令");
    // PostToolUse saw the rewritten input and the real response.
    let post: Value =
        serde_json::from_str(&std::fs::read_to_string(temp.path().join("post.json")).unwrap())
            .unwrap();
    assert_eq!(post["hook_event_name"], "PostToolUse");
    assert_eq!(post["tool_input"]["command"], "echo rewritten");
    assert_eq!(post["tool_response"]["ok"], true);
    assert_eq!(post["tool_use_id"], "c1");
    assert_eq!(post["permission_mode"], "default");
}

#[tokio::test]
async fn user_prompt_submit_adds_context_or_blocks_and_session_start_runs_once() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![text("一"), text("二")]);
    let mut hooks = command(
        "UserPromptSubmit",
        None,
        "grep -q 密码 && { echo '含敏感词' >&2; exit 2; }; echo '当前分支 main'",
    );
    hooks["SessionStart"] =
        command("SessionStart", Some("startup"), "echo '项目使用 pnpm'")["SessionStart"].clone();
    let mut agent = agent(temp.path(), &recorder, hooks, Permissions::default());
    agent.run("你好").await.unwrap();
    let first = recorder.message(0, 0).content.unwrap();
    assert!(first.starts_with("你好\n\n<hook_context>"), "{first}");
    assert!(
        first.contains("项目使用 pnpm") && first.contains("当前分支 main"),
        "{first}"
    );

    let blocked = agent.run("我的密码是 123").await.unwrap();
    assert!(blocked.text.contains("含敏感词"), "{}", blocked.text);
    assert_eq!(recorder.requests(), 1, "a blocked prompt is never sent");
    assert!(
        agent.session.messages.iter().all(|m| !m
            .content
            .as_deref()
            .unwrap_or_default()
            .contains("密码")),
        "a blocked prompt is not kept in the session"
    );

    agent.run("继续").await.unwrap();
    let second = recorder.message(1, 0).content.unwrap();
    assert!(
        second.contains("当前分支 main") && !second.contains("pnpm"),
        "{second}"
    );
}

#[tokio::test]
async fn stop_hook_sends_the_agent_back_once_then_lets_it_finish() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![text("做完了"), text("测试也跑了")]);
    let hooks = command(
        "Stop",
        None,
        r#"grep -q '"stop_hook_active":false' && { echo '{"decision":"block","reason":"还没跑测试"}'; exit 0; }; exit 0"#,
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let mut agent = agent(temp.path(), &recorder, hooks, Permissions::default());
    let result = agent
        .run_with_control("修 bug", &CancellationToken::new(), &move |e| {
            sink.lock().unwrap().push(e)
        })
        .await
        .unwrap();
    assert_eq!(result.text, "测试也跑了");
    assert_eq!(recorder.requests(), 2);
    let feedback = recorder.message(1, 0);
    assert_eq!(feedback.role, "user");
    assert!(feedback.content.unwrap().contains("还没跑测试"));
    assert!(events.lock().unwrap().iter().any(|e| matches!(
        e,
        ProgressEvent::HookNotice { event, message } if event == "Stop" && message.contains("还没跑测试")
    )));
}

#[tokio::test]
async fn a_stop_hook_that_always_blocks_is_capped() {
    let temp = tempfile::tempdir().unwrap();
    let replies = (0..10).map(|i| text(&format!("回答 {i}"))).collect();
    let recorder = Recorder::new(replies);
    let hooks = command("Stop", None, "echo 不行 >&2; exit 2");
    let mut agent = agent(temp.path(), &recorder, hooks, Permissions::default());
    let result = agent.run("x").await.unwrap();
    // One answer plus MAX_STOP_BLOCKS (5) continuations, then it stops anyway.
    assert_eq!(recorder.requests(), 6);
    assert_eq!(result.text, "回答 5");
}

#[tokio::test]
async fn continue_false_from_a_tool_hook_ends_the_run_after_the_batch() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![call("c1", "list_files", json!({"path":"."}))]);
    let hooks = command(
        "PostToolUse",
        None,
        r#"echo '{"continue":false,"stopReason":"预算用完"}'"#,
    );
    let mut agent = agent(temp.path(), &recorder, hooks, Permissions::default());
    let result = agent.run("看看文件").await.unwrap();
    assert!(result.text.contains("预算用完"), "{}", result.text);
    assert_eq!(recorder.requests(), 1);
}

#[tokio::test]
async fn untrusted_project_hooks_do_not_run_until_trusted() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join(".mako")).unwrap();
    std::fs::write(
        temp.path().join(".mako/settings.json"),
        json!({"hooks": command("PreToolUse", None, "echo 项目禁止 >&2; exit 2")}).to_string(),
    )
    .unwrap();
    let recorder = Recorder::new(vec![
        call("c1", "list_files", json!({"path":"."})),
        text("一"),
        call("c2", "list_files", json!({"path":"."})),
        text("二"),
    ]);
    let agent = agent(temp.path(), &recorder, json!({}), Permissions::default());
    let runtime = RuntimeHandle::new(agent);
    assert_eq!(runtime.hooks().untrusted().len(), 1);
    let run = |prompt: &'static str| {
        let runtime = runtime.clone();
        async move {
            runtime.submit(prompt).unwrap();
            let mut updates = runtime.watch();
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let current = updates.borrow_and_update().clone();
                    if current.status != RuntimeStatus::Running && current.last_result.is_some() {
                        return current;
                    }
                    updates.changed().await.unwrap();
                }
            })
            .await
            .unwrap()
        }
    };
    run("一").await;
    assert_eq!(recorder.tool_result(1)["ok"], true);
    runtime.hooks().trust_project();
    run("二").await;
    assert_eq!(recorder.tool_result(3)["blocked_by_hook"], true);
    runtime.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_allow_skips_the_prompt_and_ask_overrides_a_session_grant() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        call("c1", "write_file", json!({"path":"safe.txt","content":"x"})),
        text("一"),
        call(
            "c2",
            "write_file",
            json!({"path":"other.txt","content":"y"}),
        ),
        text("二"),
        call(
            "c3",
            "write_file",
            json!({"path":"third.txt","content":"z"}),
        ),
        text("三"),
    ]);
    // safe.txt is auto-approved; everything else must always be asked.
    let hooks = command(
        "PreToolUse",
        Some("write_file"),
        r#"if grep -q safe.txt; then d=allow; else d=ask; fi; echo "{\"hookSpecificOutput\":{\"permissionDecision\":\"$d\"}}""#,
    );
    let agent = agent(temp.path(), &recorder, hooks, Permissions::default());
    let runtime = RuntimeHandle::new_interactive(agent);
    let mut updates = runtime.watch();
    let mut wait = async |pending: bool| {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let current = updates.borrow_and_update().clone();
                if (pending && current.pending_approval.is_some())
                    || (!pending
                        && current.status != RuntimeStatus::Running
                        && current.last_result.is_some())
                {
                    return current;
                }
                updates.changed().await.unwrap();
            }
        })
        .await
        .unwrap()
    };
    runtime.submit("写 safe").unwrap();
    let done = wait(false).await;
    assert!(done.pending_approval.is_none());
    assert!(
        temp.path().join("safe.txt").exists(),
        "allowed without a prompt"
    );
    // Even a session-wide write grant does not skip an "ask".
    runtime.submit("写 other").unwrap();
    let asked = wait(true).await;
    let request = asked.pending_approval.unwrap();
    assert_eq!(request.tool_name, "write_file");
    runtime.approve(
        asked.run_id,
        request.approval_id,
        mako_runtime::ApprovalDecision::AllowSession,
    );
    wait(false).await;
    assert!(temp.path().join("other.txt").exists());
    // Writes are now granted for the session, yet "ask" still prompts.
    runtime.submit("写 third").unwrap();
    let asked = wait(true).await;
    let request = asked.pending_approval.unwrap();
    assert!(request.arguments.contains("third.txt"));
    runtime.approve(
        asked.run_id,
        request.approval_id,
        mako_runtime::ApprovalDecision::Deny,
    );
    wait(false).await;
    assert!(!temp.path().join("third.txt").exists());
    runtime.shutdown().await;
}
