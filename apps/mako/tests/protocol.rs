use std::{collections::VecDeque, sync::Mutex, time::Duration};

use anyhow::Result;
use async_trait::async_trait;
use mako_runtime::{Agent, Session};
use mako_sdk::{
    config::{Config, ProviderConfig},
    provider::{Completion, Message, ModelProvider, OpenAiCompatible},
    tools::{Permissions, WorkspaceTools},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

type Reply = (u16, Value);

async fn server(replies: Vec<Reply>) -> (String, JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/v1/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut bodies = vec![];
        for (status, body) in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let end;
            loop {
                let mut buffer = [0; 4096];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    end = index + 4;
                    break;
                }
            }
            let header = String::from_utf8_lossy(&request[..end]);
            assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(
                header
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-key")
            );
            let len = header
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            while request.len() < end + len {
                let mut buffer = [0; 8192];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            bodies.push(serde_json::from_slice(&request[end..end + len]).unwrap());
            let payload = body.to_string();
            let response = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
        bodies
    });
    (address, task)
}

fn response(message: Value, finish: &str) -> Value {
    json!({"choices":[{"message":message,"finish_reason":finish}],"usage":{"prompt_tokens":12,"completion_tokens":4}})
}
fn tool(id: &str, name: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}})
}
fn provider_config(url: String) -> ProviderConfig {
    ProviderConfig {
        protocol: Default::default(),
        auth_header: None,
        headers: Default::default(),
        streaming: true,
        base_url: url,
        model: "qwen4-max".into(),
        models: Vec::new(),
        api_key_env: "UNUSED".into(),
        extra_body: json!({"enable_thinking":true}).as_object().unwrap().clone(),
        vision_models: None,
        context_window: None,
    }
}
async fn requests(task: JoinHandle<Vec<Value>>) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn http_tool_loop_preserves_ciphertext_results_and_resumable_session() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("code.rs"), "old\n").unwrap();
    let calls = json!({"role":"assistant","content":null,"reasoning_content":"summary","encrypted_content":"ciphertext-unchanged","tool_calls":[tool("read-1","read_file",json!({"path":"code.rs"}))]});
    let edit = json!({"role":"assistant","content":null,"tool_calls":[tool("edit-1","edit_file",json!({"path":"code.rs","old_text":"old","new_text":"new"})),tool("write-1","write_file",json!({"path":"nested/note.txt","content":"你好"}))]});
    let (url, task) = server(vec![
        (200, response(calls, "tool_calls")),
        (200, response(edit, "tool_calls")),
        (
            200,
            response(json!({"role":"assistant","content":"已更新文件"}), "stop"),
        ),
    ])
    .await;
    let provider = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let tools = WorkspaceTools::new(
        temp.path(),
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let mut agent = Agent::new(Box::new(provider), tools, "qwen", "qwen4-max", 5, 100_000);
    let session_path = temp.path().join("test.session.json");
    agent.set_session(&session_path, false).unwrap();
    let result = agent.run("更新代码").await.unwrap();
    assert_eq!(result.steps, 3);
    assert_eq!(result.text, "已更新文件");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("code.rs")).unwrap(),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("nested/note.txt")).unwrap(),
        "你好"
    );
    let bodies = requests(task).await;
    assert_eq!(
        bodies[1]["messages"][2]["encrypted_content"],
        "ciphertext-unchanged"
    );
    assert_eq!(bodies[1]["messages"][2]["reasoning_content"], "summary");
    assert_eq!(bodies[1]["messages"][3]["tool_call_id"], "read-1");
    assert_eq!(bodies[2]["messages"][5]["tool_call_id"], "edit-1");
    assert_eq!(bodies[2]["messages"][6]["tool_call_id"], "write-1");
    let saved = Session::load(
        &session_path,
        "qwen",
        "qwen4-max",
        &temp.path().canonicalize().unwrap(),
    )
    .unwrap();
    assert_eq!(saved.messages.len(), 8);
    assert!(Session::load(&session_path, "glm", "qwen4-max", temp.path()).is_err());
    assert!(
        Session::load(
            &session_path,
            "qwen",
            "qwen4-max",
            std::path::Path::new("/other")
        )
        .is_err()
    );
}

#[tokio::test]
async fn retries_rate_limit_but_does_not_retry_auth_failures_or_leak_key() {
    let (url, task) = server(vec![
        (429, json!({"error":"busy"})),
        (
            200,
            response(json!({"role":"assistant","content":"ok"}), "stop"),
        ),
    ])
    .await;
    let provider = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    assert_eq!(
        provider
            .complete(&[Message::text("user", "hello")], &[])
            .await
            .unwrap()
            .message
            .content
            .as_deref(),
        Some("ok")
    );
    assert_eq!(requests(task).await.len(), 2);
    let (url, task) = server(vec![(401, json!({"error":"echo test-key"}))]).await;
    let provider = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let error = provider.complete(&[], &[]).await.unwrap_err().to_string();
    assert!(error.contains("401"));
    assert!(!error.contains("test-key"));
    assert!(error.contains("REDACTED"));
    assert_eq!(requests(task).await.len(), 1);
}

#[tokio::test]
async fn incomplete_output_is_rejected_before_tool_side_effects() {
    let temp = tempfile::tempdir().unwrap();
    let (url,task)=server(vec![(200,response(json!({"role":"assistant","content":null,"tool_calls":[tool("x","write_file",json!({"path":"bad","content":"bad"}))]}),"length"))]).await;
    let provider = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let tools = WorkspaceTools::new(
        temp.path(),
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let mut agent = Agent::new(Box::new(provider), tools, "qwen", "qwen4-max", 2, 100_000);
    assert!(
        agent
            .run("go")
            .await
            .unwrap_err()
            .to_string()
            .contains("length")
    );
    assert!(!temp.path().join("bad").exists());
    requests(task).await;
}

#[tokio::test]
async fn each_provider_preset_uses_the_shared_protocol_with_its_own_model() {
    for (name, mut config) in Config::default().providers {
        let models = config.model_choices();
        let (url, task) = server(vec![
            (
                200,
                response(json!({"role":"assistant","content":"ok"}), "stop")
            );
            models.len()
        ])
        .await;
        config.base_url = url;
        for model in &models {
            let mut chosen = config.clone();
            chosen.model = model.clone();
            let provider = OpenAiCompatible::new(chosen, "test-key".into(), 5).unwrap();
            provider
                .complete(&[Message::text("user", "hello")], &[])
                .await
                .unwrap();
        }
        let bodies = requests(task).await;
        assert_eq!(bodies.len(), models.len());
        for (body, model) in bodies.iter().zip(models) {
            assert_eq!(body["model"], model, "{name}");
            assert_eq!(body["stream"], false);
            assert!(body.get("models").is_none());
            if name == "qwen" {
                assert_eq!(body["preserve_thinking"], true);
                // Loopback is an explicit custom endpoint; its configuration is retained.
                assert_eq!(body["thinking_display"], "summarized");
            }
        }
    }
}

#[test]
fn model_choices_keep_catalog_metadata_out_of_api_requests_and_use_supported_parameters() {
    for (name, config) in Config::default().providers {
        for model in config.model_choices() {
            let mut chosen = config.clone();
            chosen.model = model.clone();
            let provider = OpenAiCompatible::new(chosen, "fixture-key".into(), 5).unwrap();
            let body = provider.request_body(&[Message::text("user", "hello")], &[]);
            assert_eq!(body["model"], model, "{name}");
            assert!(
                body.get("models").is_none(),
                "the picker catalog is not an API parameter"
            );
            if name == "qwen" || name == "qwen-token-plan" {
                assert_eq!(body["enable_thinking"], true);
                assert_eq!(body["preserve_thinking"], true);
                assert_eq!(body["max_completion_tokens"], 32768);
                // thinking_display is a Qwen4-Max extension.
                if !model.starts_with("qwen4") {
                    assert!(body.get("thinking_display").is_none(), "{model}");
                } else {
                    assert_eq!(body["thinking_display"], "summarized");
                }
            }
        }
    }
    // Explicit settings for a custom gateway stay under the user's control.
    let mut custom = Config::default().select("qwen").unwrap();
    custom.base_url = "http://127.0.0.1:1234/v1".into();
    custom.model = "qwen3.8-flash".into();
    let provider = OpenAiCompatible::new(custom, "fixture-key".into(), 5).unwrap();
    assert_eq!(
        provider.request_body(&[], &[])["thinking_display"],
        "summarized"
    );
}

struct Scripted(Mutex<VecDeque<Message>>);
#[async_trait]
impl ModelProvider for Scripted {
    async fn complete(&self, _: &[Message], _: &[Value]) -> Result<Completion> {
        Ok(Completion {
            message: self.0.lock().unwrap().pop_front().unwrap(),
            usage: Value::Null,
        })
    }
}
fn scripted(messages: Vec<Value>) -> Box<dyn ModelProvider> {
    Box::new(Scripted(Mutex::new(
        messages
            .into_iter()
            .map(|v| serde_json::from_value(v).unwrap())
            .collect(),
    )))
}

#[tokio::test]
async fn duplicate_ids_in_batch_are_rejected_before_any_write() {
    let temp = tempfile::tempdir().unwrap();
    let message = json!({"role":"assistant","content":null,"tool_calls":[tool("same","write_file",json!({"path":"bad","content":"bad"})),tool("same","read_file",json!({"path":"bad"}))]});
    let tools = WorkspaceTools::new(
        temp.path(),
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let mut agent = Agent::new(scripted(vec![message]), tools, "test", "test", 2, 100_000);
    assert!(agent.run("go").await.is_err());
    assert!(!temp.path().join("bad").exists());
}

#[tokio::test]
async fn step_limit_checkpoints_complete_tool_batch_and_can_resume_with_new_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.json");
    let message = json!({"role":"assistant","content":null,"tool_calls":[tool("one","write_file",json!({"path":"saved","content":"saved"}))]});
    let tools = WorkspaceTools::new(
        temp.path(),
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let mut agent = Agent::new(scripted(vec![message]), tools, "test", "test", 1, 100_000);
    agent.set_session(&path, false).unwrap();
    // Reaching the limit pauses the task instead of failing it.
    let paused = agent.run("go").await.unwrap();
    assert!(paused.paused && paused.text.contains("暂停"));
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut resumed = Agent::new(
        scripted(vec![json!({"role":"assistant","content":"done"})]),
        tools,
        "test",
        "test",
        1,
        100_000,
    );
    resumed.set_session(&path, true).unwrap();
    assert!(
        resumed.session.messages[0]
            .content
            .as_ref()
            .unwrap()
            .contains("writes=false")
    );
    assert_eq!(resumed.run("继续").await.unwrap().text, "done");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("saved")).unwrap(),
        "saved"
    );
}

#[test]
fn configuration_round_trip_and_reserved_field_validation() {
    let config = Config::default();
    config.validate().unwrap();
    let text = toml::to_string_pretty(&config).unwrap();
    let roundtrip: Config = toml::from_str(&text).unwrap();
    assert_eq!(roundtrip.providers["qwen"].model, "qwen4-max");
    let mut bad = roundtrip.providers["qwen"].clone();
    bad.extra_body.insert("messages".into(), json!([]));
    assert!(bad.validate().is_err());
    bad.extra_body.clear();
    for url in [
        "http://example.com/v1",
        "https://user:password@example.com/v1",
        "https://example.com/v1?api_key=bad",
    ] {
        bad.base_url = url.into();
        assert!(bad.validate().is_err());
    }
}

#[test]
fn accepts_null_tool_calls_and_preserves_provider_specific_thinking() {
    let message: Message = serde_json::from_value(json!({
        "role":"assistant", "content":"done", "tool_calls":null,
        "reasoning_content":null, "reasoning_details":[{"type":"encrypted","data":"opaque"}]
    }))
    .unwrap();
    assert!(message.tool_calls.is_empty());
    let serialized = serde_json::to_value(message).unwrap();
    assert_eq!(serialized["reasoning_details"][0]["data"], "opaque");
}

#[tokio::test]
async fn local_context_budget_stops_before_making_model_request() {
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(temp.path(), Permissions::default()).unwrap();
    let mut agent = Agent::new(scripted(vec![]), tools, "test", "test", 1, 1024);
    let error = agent.run(&"x".repeat(2000)).await.unwrap_err();
    assert!(error.to_string().contains("字节预算"));
}

#[test]
fn rejects_sessions_with_unpaired_or_duplicated_tool_results() {
    let message: Message=serde_json::from_value(json!({
        "role":"assistant","content":null,"tool_calls":[tool("missing","read_file",json!({"path":"a"}))]
    })).unwrap();
    let mut session = Session {
        version: 1,
        provider: "test".into(),
        model: "test".into(),
        workspace: "/test".into(),
        messages: vec![Message::text("system", "system"), message],
        todos: Vec::new(),
        goal: None,
    };
    assert!(session.validate().is_err());
    session.messages.push(Message::tool("missing", "ok".into()));
    session.validate().unwrap();
    session
        .messages
        .push(Message::tool("missing", "duplicate".into()));
    assert!(session.validate().is_err());
}

#[tokio::test]
async fn real_cli_runs_against_mock_and_outputs_machine_readable_result() {
    let temp = tempfile::tempdir().unwrap();
    let calls = json!({"role":"assistant","content":null,"tool_calls":[tool("cli","write_file",json!({"path":"from-cli.txt","content":"ok"}))]});
    let (url, task) = server(vec![
        (200, response(calls, "tool_calls")),
        (
            200,
            response(json!({"role":"assistant","content":"CLI 已完成"}), "stop"),
        ),
    ])
    .await;
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args([
            "run",
            "--base-url",
            &url,
            "--workspace",
            temp.path().to_str().unwrap(),
            "--allow-write",
            "--json",
            "创建文件",
        ])
        .env("DASHSCOPE_API_KEY", "test-key")
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["text"], "CLI 已完成");
    assert_eq!(output["steps"], 2);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("from-cli.txt")).unwrap(),
        "ok"
    );
    requests(task).await;
}

async fn next_json(
    lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
async fn jsonl_sidecar_supports_submit_events_invalid_requests_snapshot_and_shutdown() {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let temp = tempfile::tempdir().unwrap();
    let calls = json!({"role":"assistant","content":null,"tool_calls":[tool("bridge","write_file",json!({"path":"bridge.txt","content":"GUI bridge"}))]});
    let (url, task) = server(vec![
        (200, response(calls, "tool_calls")),
        (
            200,
            response(json!({"role":"assistant","content":"bridge done"}), "stop"),
        ),
    ])
    .await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args([
            "serve",
            "--base-url",
            &url,
            "--workspace",
            temp.path().to_str().unwrap(),
            "--allow-write",
        ])
        .env("DASHSCOPE_API_KEY", "test-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = next_json(&mut output).await;
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["protocol_version"], 1);
    input.write_all(b"{bad json}\n").await.unwrap();
    assert_eq!(next_json(&mut output).await["ok"], false);
    input.write_all(b"{\"id\":\"submit-1\",\"command\":{\"type\":\"submit\",\"prompt\":\"write a file\"}}\n").await.unwrap();
    let mut completed = false;
    let mut accepted = false;
    let mut sequence = 0;
    while !completed || !accepted {
        let message = next_json(&mut output).await;
        if message["type"] == "response" {
            assert_eq!(message["id"], "submit-1");
            assert_eq!(message["result"]["run_id"], 1);
            accepted = true;
        } else if message["type"] == "event" {
            let next = message["event"]["sequence"].as_u64().unwrap();
            assert!(next > sequence);
            sequence = next;
            if message["event"]["event"]["type"] == "completed" {
                assert_eq!(message["event"]["event"]["result"]["text"], "bridge done");
                completed = true;
            }
        }
    }
    assert_eq!(
        std::fs::read_to_string(temp.path().join("bridge.txt")).unwrap(),
        "GUI bridge"
    );
    input
        .write_all(b"{\"id\":\"state\",\"command\":{\"type\":\"snapshot\"}}\n")
        .await
        .unwrap();
    let state = next_json(&mut output).await;
    assert_eq!(state["result"]["snapshot"]["status"], "completed");
    input
        .write_all(b"{\"id\":\"stop\",\"command\":{\"type\":\"shutdown\"}}\n")
        .await
        .unwrap();
    let stop = next_json(&mut output).await;
    assert_eq!(stop["result"]["type"], "stopped");
    assert!(
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    requests(task).await;
}

#[cfg(unix)]
#[tokio::test]
async fn jsonl_cancel_stops_shell_descendants_and_leaves_session_valid() {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cancel.session.json");
    let calls = json!({"role":"assistant","content":null,"tool_calls":[tool("cancel-shell","run_command",json!({"command":"(sleep 2; touch must-not-exist) & wait"}))]});
    let (url, task) = server(vec![(200, response(calls, "tool_calls"))]).await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args([
            "serve",
            "--base-url",
            &url,
            "--workspace",
            temp.path().to_str().unwrap(),
            "--allow-shell",
            "--session",
            path.to_str().unwrap(),
        ])
        .env("DASHSCOPE_API_KEY", "test-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(next_json(&mut output).await["type"], "ready");
    input
        .write_all(b"{\"id\":\"go\",\"command\":{\"type\":\"submit\",\"prompt\":\"run\"}}\n")
        .await
        .unwrap();
    loop {
        let event = next_json(&mut output).await;
        if event["event"]["event"]["event"]["type"] == "tool_started" {
            break;
        }
    }
    input
        .write_all(b"{\"id\":\"cancel\",\"command\":{\"type\":\"cancel\",\"run_id\":1}}\n")
        .await
        .unwrap();
    let mut accepted = false;
    let mut cancelled = false;
    while !accepted || !cancelled {
        let event = next_json(&mut output).await;
        if event["id"] == "cancel" {
            assert_eq!(event["result"]["accepted"], true);
            accepted = true;
        }
        if event["event"]["event"]["type"] == "cancelled" {
            cancelled = true;
        }
    }
    drop(input); // EOF also closes the private runtime process cleanly.
    assert!(
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    Session::load(
        &path,
        "qwen",
        "qwen4-max",
        &temp.path().canonicalize().unwrap(),
    )
    .unwrap();
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert!(!temp.path().join("must-not-exist").exists());
    requests(task).await;
}

#[cfg(feature = "tui")]
#[tokio::test]
async fn tui_refuses_piped_io_without_printing_terminal_escape_sequences() {
    let temp = tempfile::tempdir().unwrap();
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args(["tui", "--workspace", temp.path().to_str().unwrap()])
        .env_remove("DASHSCOPE_API_KEY")
        .output()
        .await
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("交互终端"));
    assert!(result.stdout.is_empty());
}

#[tokio::test]
async fn jsonl_interactive_approval_gates_write_and_rejects_stale_replies() {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let temp = tempfile::tempdir().unwrap();
    let calls = json!({"role":"assistant","content":null,"tool_calls":[tool("write-ui","write_file",json!({"path":"approved.txt","content":"GUI approved"}))]});
    let (url, task) = server(vec![
        (200, response(calls, "tool_calls")),
        (
            200,
            response(json!({"role":"assistant","content":"done"}), "stop"),
        ),
    ])
    .await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args([
            "serve",
            "--ask-permissions",
            "--base-url",
            &url,
            "--workspace",
            temp.path().to_str().unwrap(),
        ])
        .env("DASHSCOPE_API_KEY", "test-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(next_json(&mut output).await["type"], "ready");
    input
        .write_all(b"{\"id\":\"go\",\"command\":{\"type\":\"submit\",\"prompt\":\"write\"}}\n")
        .await
        .unwrap();
    let request = loop {
        let event = next_json(&mut output).await;
        if event["event"]["event"]["event"]["type"] == "approval_requested" {
            break event["event"]["event"]["event"]["request"].clone();
        }
    };
    assert_eq!(request["permission"], "write");
    assert!(!temp.path().join("approved.txt").exists());
    input
        .write_all(b"{\"id\":\"snapshot\",\"command\":{\"type\":\"snapshot\"}}\n")
        .await
        .unwrap();
    let snapshot = next_json(&mut output).await;
    assert_eq!(snapshot["result"]["snapshot"]["pending_approval"], request);
    for (id, run_id, accepted) in [
        ("stale", 2, false),
        ("allow", 1, true),
        ("duplicate", 1, false),
    ] {
        let command = json!({"id":id,"command":{"type":"approve","run_id":run_id,"approval_id":request["approval_id"],"decision":"allow_once"}});
        input
            .write_all(format!("{command}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let message = next_json(&mut output).await;
            if message["id"] == id {
                assert_eq!(message["result"]["type"], "approval_submitted");
                assert_eq!(message["result"]["accepted"], accepted);
                break;
            }
        }
    }
    // The model may complete before or after the duplicate response; poll the
    // authoritative snapshot instead of assuming event/response scheduling.
    loop {
        input
            .write_all(b"{\"id\":\"state\",\"command\":{\"type\":\"snapshot\"}}\n")
            .await
            .unwrap();
        let state = loop {
            let next = next_json(&mut output).await;
            if next["id"] == "state" {
                break next;
            }
        };
        if state["result"]["snapshot"]["status"] == "completed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        std::fs::read_to_string(temp.path().join("approved.txt")).unwrap(),
        "GUI approved"
    );
    drop(input);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let bodies = requests(task).await;
    assert!(
        bodies[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "write_file")
    );
}

async fn sse_server(done: bool) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let end = loop {
            let mut b = [0; 4096];
            let n = socket.read(&mut b).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&b[..n]);
            if let Some(i) = request.windows(4).position(|s| s == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let header = String::from_utf8_lossy(&request[..end]);
        let len = header
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        while request.len() < end + len {
            let mut b = [0; 4096];
            let n = socket.read(&mut b).await.unwrap();
            assert!(n > 0);
            request.extend_from_slice(&b[..n]);
        }
        let body: Value = serde_json::from_slice(&request[end..end + len]).unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        let fragments = [
            json!({"choices":[{"delta":{"role":"assistant","content":"开始","reasoning_content":"summary","tool_calls":[{"index":0,"id":"sse-write","type":"function","function":{"name":"write_file","arguments":"{\"path\":"}}]}}]}),
            json!({"choices":[{"delta":{"content":"完成","encrypted_content":"cipher","tool_calls":[{"index":0,"function":{"arguments":"\"stream.txt\",\"content\":\"new\"}"}}]},"finish_reason":"tool_calls"}]}),
        ];
        for value in fragments {
            let event = format!("data: {value}\r\n\r\n");
            for chunk in event.as_bytes().chunks(3) {
                socket.write_all(chunk).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if done {
            socket.write_all(b"data: [DONE]\r\n\r\n").await.unwrap();
        }
        socket.shutdown().await.unwrap();
    });
    (address, task)
}
#[tokio::test]
async fn streamed_http_fragments_emit_only_visible_text_and_preserve_tools_and_cipher() {
    let (url, task) = sse_server(true).await;
    let model = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let visible = std::sync::Mutex::new(String::new());
    let callback = |text: &str| visible.lock().unwrap().push_str(text);
    let output = model
        .complete_with_progress(&[Message::text("user", "write")], &[], &callback)
        .await
        .unwrap();
    assert_eq!(*visible.lock().unwrap(), "开始完成");
    assert_eq!(output.message.extra["reasoning_content"], "summary");
    assert_eq!(output.message.extra["encrypted_content"], "cipher");
    let args: Value =
        serde_json::from_str(&output.message.tool_calls[0].function.arguments).unwrap();
    assert_eq!(args["path"], "stream.txt");
    task.await.unwrap();
}
#[tokio::test]
async fn disconnected_stream_does_not_execute_partially_received_tool() {
    let temp = tempfile::tempdir().unwrap();
    let (url, task) = sse_server(false).await;
    let model = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let mut agent = Agent::new(
        Box::new(model),
        WorkspaceTools::new(
            temp.path(),
            Permissions {
                write: true,
                shell: false,
                mcp: false,
                web: false,
            },
        )
        .unwrap(),
        "test",
        "test",
        4,
        100_000,
    );
    let error = agent.run("write").await.unwrap_err();
    assert!(error.to_string().contains("[DONE]"));
    assert!(!temp.path().join("stream.txt").exists());
    task.await.unwrap();
}

/// How one streamed reply ends (docs/stream-resilience, triage M-01).
enum SseEnd {
    /// Complete stream with `finish_reason` and `[DONE]`.
    Done,
    /// Server closes cleanly mid-reply (no finish_reason, no `[DONE]`).
    Close,
    /// Connection reset mid-reply, like "connection abort (os error 53)".
    Reset,
}

async fn sse_script(replies: Vec<(Vec<&'static str>, SseEnd)>) -> (String, JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/v1/", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut served = 0;
        for (events, end) in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut buffer = [0; 8192];
                let count = socket.read(&mut buffer).await.unwrap();
                request.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&request);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    if body.len() >= len {
                        break;
                    }
                }
            }
            served += 1;
            let mut out = String::from(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for event in events {
                out.push_str(&format!("data: {event}\n\n"));
            }
            if matches!(end, SseEnd::Done) {
                out.push_str("data: [DONE]\n\n");
            }
            socket.write_all(out.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            match end {
                SseEnd::Reset => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    #[allow(deprecated)]
                    socket.set_linger(Some(Duration::ZERO)).unwrap();
                    drop(socket);
                }
                _ => socket.shutdown().await.unwrap(),
            }
        }
        served
    });
    (address, task)
}

#[tokio::test]
async fn broken_streams_are_typed_and_retried_without_side_effects() {
    use mako_runtime::ProgressEvent;
    let thinking = r#"{"choices":[{"delta":{"content":"","reasoning_content":"先想一想"}}]}"#;
    let write = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"w","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"once.txt\",\"content\":\"1\"}"}}]}}]}"#;
    let answer = r#"{"choices":[{"delta":{"content":"完成"},"finish_reason":"stop"}]}"#;
    let (url, task) = sse_script(vec![
        // A half-sent tool call, then a reset: it must not be executed.
        (vec![thinking, write], SseEnd::Reset),
        (vec![thinking], SseEnd::Close),
        (vec![thinking, answer], SseEnd::Done),
    ])
    .await;
    let provider = OpenAiCompatible::new(provider_config(url), "test-key".into(), 5).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(
        temp.path(),
        Permissions {
            write: true,
            shell: false,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
    let mut agent = Agent::new(Box::new(provider), tools, "qwen", "qwen4-max", 4, 100_000);
    let retries = Mutex::new(Vec::new());
    let emit = |event: ProgressEvent| {
        if let ProgressEvent::ModelRetry { attempt, error, .. } = event {
            retries.lock().unwrap().push((attempt, error));
        }
    };
    let result = agent
        .run_with_control("写文件", &Default::default(), &emit)
        .await
        .unwrap();
    assert_eq!(result.text, "完成");
    assert!(
        !temp.path().join("once.txt").exists(),
        "half-received tool call ran"
    );
    let retries = retries.into_inner().unwrap();
    assert_eq!(retries.len(), 2, "{retries:?}");
    assert!(retries[0].1.starts_with("读取模型流失败"), "{retries:?}");
    assert!(retries[1].1.contains("[DONE] 前中断"), "{retries:?}");
    assert!(!retries.iter().any(|(_, e)| e.contains("test-key")));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap(),
        3
    );
}
