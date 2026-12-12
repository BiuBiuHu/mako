use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, ApprovalDecision, RuntimeHandle, RuntimeStatus};
use mako_sdk::{Completion, Message, ModelProvider, Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
type Captured = Arc<Mutex<Vec<(Vec<Message>, Vec<Value>)>>>;
struct Scripted {
    queue: Mutex<VecDeque<Value>>,
    seen: Captured,
}
#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.seen
            .lock()
            .unwrap()
            .push((messages.to_vec(), tools.to_vec()));
        Ok(Completion {
            message: serde_json::from_value(
                self.queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected model call"),
            )?,
            usage: Value::Null,
        })
    }
}
fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}
fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]})
}
fn setup(root: &Path, queue: Vec<Value>) -> (Agent, Captured) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let model = Scripted {
        queue: Mutex::new(queue.into()),
        seen: seen.clone(),
    };
    (
        Agent::new(
            Box::new(model),
            WorkspaceTools::new(root, Permissions::default()).unwrap(),
            "test",
            "test",
            8,
            500_000,
        ),
        seen,
    )
}
async fn finish(rt: &RuntimeHandle) {
    let mut watch = rt.watch();
    tokio::time::timeout(Duration::from_secs(3), async {
        while watch.borrow_and_update().status == RuntimeStatus::Running {
            watch.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn explicit_skill_and_tool_activation_load_full_body_and_project_rules() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "AGENTS.md", "ROOT_STYLE");
    write(root.path(), ".mako/rules/style.md", "FOLLOW_STYLE");
    write(
        root.path(),
        ".mako/skills/test/SKILL.md",
        "---\nname: test\ndescription: Run tests\n---\nSKILL_BODY_ONLY_ON_ACTIVATION",
    );
    let (mut agent, seen) = setup(
        root.path(),
        vec![json!({"role":"assistant","content":"done"})],
    );
    agent.run("/skill test check source").await.unwrap();
    let calls = seen.lock().unwrap().clone();
    let system = calls[0].0[0].content.as_ref().unwrap();
    assert!(
        system.contains("ROOT_STYLE")
            && system.contains("FOLLOW_STYLE")
            && !system.contains("SKILL_BODY_ONLY_ON_ACTIVATION")
    );
    assert!(
        calls[0]
            .0
            .last()
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .contains("SKILL_BODY_ONLY_ON_ACTIVATION")
    );
    let (mut agent, seen) = setup(
        root.path(),
        vec![
            call("skill", "activate_skill", json!({"name":"test"})),
            json!({"role":"assistant","content":"done"}),
        ],
    );
    agent.run("run tests").await.unwrap();
    assert!(
        seen.lock().unwrap()[1]
            .0
            .last()
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .contains("SKILL_BODY_ONLY_ON_ACTIVATION")
    );
}
#[tokio::test]
async fn delegated_agent_is_isolated_readonly_and_cannot_invent_tools() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".mako/agents/reviewer.md",
        "---\nname: reviewer\ndescription: Review source\ntools: [Read]\n---\nREVIEWER_SYSTEM",
    );
    let (agent, seen) = setup(
        root.path(),
        vec![
            call(
                "delegate",
                "run_subagent",
                json!({"name":"reviewer","task":"Review source"}),
            ),
            call(
                "malicious",
                "write_file",
                json!({"path":"forbidden","content":"bad"}),
            ),
            json!({"role":"assistant","content":"reviewed"}),
            json!({"role":"assistant","content":"parent done"}),
        ],
    );
    let rt = RuntimeHandle::new_interactive(agent);
    rt.submit("PRIVATE_PARENT_CONVERSATION").unwrap();
    finish(&rt).await;
    assert_eq!(rt.snapshot().status, RuntimeStatus::Completed);
    assert!(!root.path().join("forbidden").exists());
    assert_eq!(rt.snapshot().last_result.unwrap().steps, 4);
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls[1].0.len(), 2);
    assert!(
        calls[1].0[0]
            .content
            .as_ref()
            .unwrap()
            .contains("REVIEWER_SYSTEM")
    );
    assert!(
        !calls[1]
            .0
            .iter()
            .any(|m| m.content.as_deref() == Some("PRIVATE_PARENT_CONVERSATION"))
    );
    assert_eq!(calls[1].1.len(), 1);
    assert_eq!(calls[1].1[0]["function"]["name"], "read_file");
    assert!(
        calls[2]
            .0
            .last()
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .contains("白名单")
    );
    rt.shutdown().await;
}
#[tokio::test]
async fn direct_subagent_write_uses_parent_approval_and_cancels_cleanly() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".mako/agents/writer.md",
        "---\nname: writer\ndescription: Write source\ntools: [Write]\n---\nWRITER",
    );
    let (agent, _) = setup(
        root.path(),
        vec![
            call(
                "child-write",
                "write_file",
                json!({"path":"approved.txt","content":"yes"}),
            ),
            json!({"role":"assistant","content":"written"}),
        ],
    );
    let rt = RuntimeHandle::new_interactive(agent);
    rt.submit("/agent writer write file").unwrap();
    let mut watch = rt.watch();
    let pending = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(p) = watch.borrow_and_update().pending_approval.clone() {
                break p;
            }
            watch.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(!root.path().join("approved.txt").exists());
    assert!(rt.approve(1, pending.approval_id, ApprovalDecision::AllowOnce));
    finish(&rt).await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("approved.txt")).unwrap(),
        "yes"
    );
    rt.shutdown().await;
    let (agent, _) = setup(
        root.path(),
        vec![call(
            "cancel-write",
            "write_file",
            json!({"path":"cancelled.txt","content":"no"}),
        )],
    );
    let rt = RuntimeHandle::new_interactive(agent);
    rt.submit("/agent writer write file").unwrap();
    let mut watch = rt.watch();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if watch.borrow_and_update().pending_approval.is_some() {
                break;
            }
            watch.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    rt.cancel(1);
    finish(&rt).await;
    assert_eq!(rt.snapshot().status, RuntimeStatus::Cancelled);
    assert!(!root.path().join("cancelled.txt").exists());
    rt.shutdown().await;
}
#[tokio::test]
async fn project_reload_history_new_session_and_permission_revoke_are_real() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("initial.session.json");
    let (mut agent, _) = setup(
        root.path(),
        vec![json!({"role":"assistant","content":"answer"})],
    );
    agent.set_session(&path, false).unwrap();
    let rt = RuntimeHandle::new_interactive(agent);
    rt.submit("hello").unwrap();
    finish(&rt).await;
    assert_eq!(rt.transcript().unwrap().len(), 2);
    rt.export_history("export.md").await.unwrap();
    assert!(
        std::fs::read_to_string(root.path().join("export.md"))
            .unwrap()
            .contains("answer")
    );
    assert!(rt.export_history("../outside.md").await.is_err());
    write(
        root.path(),
        ".mako/skills/later/SKILL.md",
        "---\nname: later\ndescription: later\n---\nBODY",
    );
    assert!(rt.project().unwrap().skills.is_empty());
    rt.reload_project().unwrap();
    assert_eq!(rt.project().unwrap().skills.len(), 1);
    let original = std::fs::read(&path).unwrap();
    rt.new_session().unwrap();
    assert!(rt.transcript().unwrap().is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    rt.revoke_permissions().unwrap();
    assert!(!rt.snapshot().permissions.write && !rt.snapshot().permissions.shell);
    rt.shutdown().await;
}

#[tokio::test]
async fn unsupported_disallowed_tool_patterns_fail_before_any_model_or_side_effect() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".mako/agents/restricted.md",
        "---\nname: restricted\ntools: [Bash]\ndisallowedTools: ['Bash(git push *)']\n---\nDo work",
    );
    let (agent, seen) = setup(root.path(), vec![]);
    let rt = RuntimeHandle::new_interactive(agent);
    rt.submit("/agent restricted do work").unwrap();
    finish(&rt).await;
    assert_eq!(rt.snapshot().status, RuntimeStatus::Failed);
    assert!(seen.lock().unwrap().is_empty());
    assert!(
        rt.snapshot()
            .last_error
            .unwrap()
            .contains("disallowedTools")
    );
    rt.shutdown().await;
}

#[tokio::test]
async fn subagent_tool_aliases_map_to_grep_and_glob() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".mako/agents/finder.md",
        "---\nname: finder\ndescription: Find code\ntools: [Grep, Glob, search]\n---\nFINDER",
    );
    write(
        root.path(),
        ".mako/agents/default.md",
        "---\nname: default\ndescription: Default tools\n---\nDEFAULT",
    );
    let names = |tools: &[Value]| {
        let mut names: Vec<String> = tools
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    for (agent, expected) in [
        ("finder", vec!["glob", "grep"]),
        ("default", vec!["glob", "grep", "list_files", "read_file"]),
    ] {
        let (mut parent, seen) = setup(
            root.path(),
            vec![json!({"role":"assistant","content":"child done"})],
        );
        parent.run(&format!("/agent {agent} look")).await.unwrap();
        assert_eq!(names(&seen.lock().unwrap()[0].1), expected, "{agent}");
    }
}
