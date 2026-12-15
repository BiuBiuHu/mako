//! Code Mode (docs/code-mode/04-engineering/technical-design.md).
use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{
    Agent, ApprovalDecision, CancellationToken, ProgressEvent, RuntimeHandle, RuntimeStatus,
};
use mako_sdk::{
    Completion, Message, ModelProvider, PermissionKind, Permissions, ToolExecutor, WorkspaceTools,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

type Requests = Arc<Mutex<Vec<(Vec<Message>, Vec<Value>)>>>;

#[derive(Clone, Default)]
struct Recorder {
    replies: Arc<Mutex<VecDeque<Message>>>,
    requests: Requests,
}
#[async_trait]
impl ModelProvider for Recorder {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.requests
            .lock()
            .unwrap()
            .push((messages.to_vec(), tools.to_vec()));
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
    fn tool_names(&self, request: usize) -> Vec<String> {
        self.requests.lock().unwrap()[request]
            .1
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
            .collect()
    }
    fn definition(&self, request: usize, name: &str) -> Value {
        self.requests.lock().unwrap()[request]
            .1
            .iter()
            .find(|t| t["function"]["name"] == name)
            .cloned()
            .unwrap()
    }
    /// The tool result the model saw in request `request` (last message).
    fn last_result(&self, request: usize) -> Value {
        let requests = self.requests.lock().unwrap();
        let content = requests[request].0.last().unwrap().content.clone().unwrap();
        serde_json::from_str(&content).unwrap()
    }
}

fn with_echo(mut defs: Vec<Value>) -> Vec<Value> {
    defs.push(json!({"type":"function","function":{"name":"mcp__fake__echo","description":"Echo the given text back.","parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}}));
    defs
}

/// Workspace tools plus a fake MCP tool.
struct FakeMcp(WorkspaceTools);
#[async_trait]
impl ToolExecutor for FakeMcp {
    fn root(&self) -> &Path {
        self.0.root()
    }
    fn permissions(&self) -> Permissions {
        self.0.permissions()
    }
    fn definitions(&self) -> Vec<Value> {
        with_echo(ToolExecutor::definitions(&self.0))
    }
    fn approval_definitions(&self) -> Vec<Value> {
        with_echo(ToolExecutor::approval_definitions(&self.0))
    }
    fn required_permission(&self, name: &str) -> Option<PermissionKind> {
        if name.starts_with("mcp__") {
            Some(PermissionKind::Mcp)
        } else {
            ToolExecutor::required_permission(&self.0, name)
        }
    }
    fn prepare_change(
        &self,
        name: &str,
        arguments: &str,
    ) -> Result<Option<mako_sdk::tools::FileChange>> {
        ToolExecutor::prepare_change(&self.0, name, arguments)
    }
    async fn execute_approved(&self, name: &str, arguments: &str) -> Value {
        if name.starts_with("mcp__") {
            return self.execute(name, arguments).await;
        }
        ToolExecutor::execute_approved(&self.0, name, arguments).await
    }
    async fn execute(&self, name: &str, arguments: &str) -> Value {
        if name == "mcp__fake__echo" {
            let args: Value = serde_json::from_str(arguments).unwrap();
            return json!({"ok":true,"result":format!("echo:{}", args["text"].as_str().unwrap())});
        }
        ToolExecutor::execute(&self.0, name, arguments).await
    }
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[
        {"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]})
}
fn code(id: &str, source: &str) -> Value {
    call(id, "execute_code", json!({ "code": source }))
}
fn answer(text: &str) -> Value {
    json!({"role":"assistant","content":text})
}

fn agent(dir: &Path, recorder: &Recorder, permissions: Permissions) -> Agent {
    let tools = FakeMcp(WorkspaceTools::new(dir, permissions).unwrap());
    let mut agent = Agent::new(
        Box::new(recorder.clone()),
        tools,
        "test",
        "test",
        16,
        1 << 24,
    );
    agent.set_code_mode(true);
    agent
}

fn all() -> Permissions {
    Permissions {
        write: true,
        shell: true,
        mcp: true,
        web: false,
    }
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

#[tokio::test(flavor = "multi_thread")]
async fn script_batches_tool_calls_and_returns_only_its_result() {
    let temp = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("a.txt", "alpha\nTODO one"),
        ("b.txt", "TODO two\nTODO three"),
    ] {
        std::fs::write(temp.path().join(name), text).unwrap();
    }
    let recorder = Recorder::new(vec![
        code(
            "c1",
            r#"const counts = {};
for (const path of ["a.txt", "b.txt"]) {
  const file = await tools.read_file({ path });
  counts[path] = (file.text.match(/TODO/g) || []).length;
}
console.log("scanned", Object.keys(counts).length, "files");
const echo = mako.call("mcp__fake__echo", { text: "hi" });
return { counts, echo };"#,
        ),
        answer("完成"),
    ]);
    let mut agent = agent(temp.path(), &recorder, all());
    let (result, events) = run(&mut agent, "统计 TODO").await;
    assert_eq!(result.unwrap().text, "完成");

    // MCP tools are hidden from the direct list but listed in execute_code.
    let names = recorder.tool_names(0);
    assert!(names.contains(&"execute_code".to_owned()));
    assert!(names.contains(&"read_file".to_owned()));
    assert!(!names.iter().any(|n| n.starts_with("mcp__")), "{names:?}");
    let description = recorder.definition(0, "execute_code")["function"]["description"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(description.contains("mcp__fake__echo — Echo the given text back."));
    let system = recorder.requests.lock().unwrap()[0].0[0]
        .content
        .clone()
        .unwrap();
    assert!(system.contains("CODE MODE IS ACTIVE"));

    let result = recorder.last_result(1);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["result"]["value"]["counts"],
        json!({"a.txt":1,"b.txt":2})
    );
    assert_eq!(result["result"]["value"]["echo"], "echo:hi");
    assert_eq!(result["result"]["logs"], "scanned 2 files");
    assert_eq!(result["result"]["calls"].as_array().unwrap().len(), 3);
    // Only the script's call and its result enter the conversation.
    assert_eq!(agent.session.messages.len(), 5);

    let nested: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            ProgressEvent::ToolFinished { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(nested, ["c1:code:1", "c1:code:2", "c1:code:3", "c1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tool_errors_throw_and_script_errors_are_reported() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        code(
            "c1",
            r#"try { tools.read_file({ path: "missing.txt" }); return "no"; }
catch (e) { return [e.name, e.tool, e.message.length > 0]; }"#,
        ),
        code("c2", "const x = ;"),
        code("c3", "undefinedFunction();"),
        code("c4", "return tools.execute_code({ code: '1' });"),
        code("c5", "return tools.no_such_tool({});"),
        code(
            "c6",
            "console.log('x'.repeat(30000)); return 'y'.repeat(30000);",
        ),
        code(
            "c7",
            "for (let i = 0; i < 60; i++) { try { tools.read_file({ path: 'x' }); } catch (e) { if (/最多/.test(e.message)) return i; } }",
        ),
        code(
            "c8",
            "return mako.describe('mcp__fake__echo').parameters.required;",
        ),
        code("c9", "await new Promise(() => {});"),
        answer("ok"),
    ]);
    let mut agent = agent(temp.path(), &recorder, all());
    run(&mut agent, "x").await.0.unwrap();
    let result = |i| recorder.last_result(i);
    assert_eq!(
        result(1)["result"]["value"],
        json!(["ToolError", "read_file", true])
    );
    assert_eq!(result(2)["ok"], false);
    assert!(
        result(2)["error"].as_str().unwrap().contains("SyntaxError"),
        "{}",
        result(2)
    );
    assert!(
        result(3)["error"]
            .as_str()
            .unwrap()
            .contains("ReferenceError"),
        "{}",
        result(3)
    );
    assert!(
        result(4)["error"]
            .as_str()
            .unwrap()
            .contains("不能在 execute_code 中调用"),
        "{}",
        result(4)
    );
    assert!(
        result(5)["error"]
            .as_str()
            .unwrap()
            .contains("未知或当前不可用的工具"),
        "{}",
        result(5)
    );
    assert_eq!(
        result(6)["result"]["value_truncated"],
        true,
        "{}",
        result(6)
    );
    assert!(
        result(6)["result"]["logs"]
            .as_str()
            .unwrap()
            .ends_with("[日志已截断]")
    );
    assert_eq!(result(7)["result"]["value"], 50, "{}", result(7));
    assert_eq!(result(8)["result"]["value"], json!(["text"]));
    assert!(
        result(9)["error"]
            .as_str()
            .unwrap()
            .contains("永远不会完成"),
        "{}",
        result(9)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn code_command_toggles_and_off_restores_direct_mcp_tools() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![answer("a")]);
    let mut agent = agent(temp.path(), &recorder, all());
    agent.set_code_mode(false);
    let (result, events) = run(&mut agent, "/code").await;
    assert!(result.unwrap().text.contains("已打开 Code Mode"));
    assert!(agent.code_mode());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::CodeModeChanged { enabled: true }))
    );
    let (_, events) = run(&mut agent, "/code off").await;
    assert!(!agent.code_mode());
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::CodeModeChanged { enabled: false }))
    );
    run(&mut agent, "hello").await.0.unwrap();
    let names = recorder.tool_names(0);
    assert!(!names.contains(&"execute_code".to_owned()));
    assert!(names.contains(&"mcp__fake__echo".to_owned()));
    // A model that calls it anyway gets an ordinary unknown-tool error, not a script run.
}

#[tokio::test(flavor = "multi_thread")]
async fn plan_mode_refuses_writes_inside_scripts() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        code(
            "c1",
            r#"try { tools.write_file({ path: "x.txt", content: "no" }); } catch (e) { return [e.denied, e.message]; }"#,
        ),
        answer("plan"),
    ]);
    let mut agent = agent(temp.path(), &recorder, all());
    run(&mut agent, "/plan 分析").await.0.unwrap();
    let result = recorder.last_result(1);
    assert_eq!(result["result"]["value"][0], true, "{result}");
    assert!(!temp.path().join("x.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_interrupts_a_busy_script() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![code("c1", "while (true) {}")]);
    let mut agent = agent(temp.path(), &recorder, all());
    let token = CancellationToken::new();
    let cancel = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
    });
    let started = std::time::Instant::now();
    let error = agent
        .run_with_control("loop", &token, &|_| {})
        .await
        .unwrap_err();
    assert!(error.is::<mako_runtime::Cancelled>(), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

async fn wait(runtime: &RuntimeHandle, pending: bool) -> mako_runtime::RuntimeSnapshot {
    let mut updates = runtime.watch();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if (pending && current.pending_approval.is_some())
                || (!pending && current.status != RuntimeStatus::Running)
            {
                return current;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_write_in_a_script_is_approved_and_a_denial_stops_later_writes() {
    let temp = tempfile::tempdir().unwrap();
    let recorder = Recorder::new(vec![
        code(
            "c1",
            r#"const out = [];
for (const path of ["one.txt", "two.txt", "three.txt"]) {
  try { tools.write_file({ path, content: path }); out.push(path + ":ok"); }
  catch (e) { out.push(path + ":" + (e.denied ? "denied" : e.message)); }
}
return out;"#,
        ),
        answer("done"),
    ]);
    let agent = agent(temp.path(), &recorder, Permissions::default());
    let runtime = RuntimeHandle::new_interactive(agent);
    runtime.submit("write three files").unwrap();

    let snapshot = wait(&runtime, true).await;
    let request = snapshot.pending_approval.unwrap();
    assert_eq!(request.tool_name, "write_file");
    assert!(request.arguments.contains("one.txt"));
    runtime.approve(
        snapshot.run_id,
        request.approval_id,
        ApprovalDecision::AllowOnce,
    );

    let mut updates = runtime.watch();
    let snapshot = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = updates.borrow_and_update().clone();
            if current
                .pending_approval
                .as_ref()
                .is_some_and(|r| r.arguments.contains("two.txt"))
            {
                return current;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let request = snapshot.pending_approval.unwrap();
    runtime.approve(snapshot.run_id, request.approval_id, ApprovalDecision::Deny);

    // three.txt is refused without asking again.
    assert_eq!(wait(&runtime, false).await.status, RuntimeStatus::Completed);
    runtime.shutdown().await;
    assert!(temp.path().join("one.txt").exists());
    assert!(!temp.path().join("two.txt").exists());
    assert!(!temp.path().join("three.txt").exists());
    let result = recorder.last_result(1);
    assert_eq!(
        result["result"]["value"],
        json!(["one.txt:ok", "two.txt:denied", "three.txt:denied"]),
        "{result}"
    );
}
