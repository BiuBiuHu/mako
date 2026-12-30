//! Custom providers end to end: the real `mako` binary reads
//! `$MAKO_HOME/config.toml`, talks to a mock server in the configured
//! protocol, and runs a tool loop. See docs/custom-providers.
use std::time::Duration;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

/// One captured request: lower-cased header block and JSON body.
struct Captured {
    head: String,
    body: Value,
}

/// Serves `replies` in order, one connection each. A reply is
/// `(content type, body)`.
async fn server(replies: Vec<(&'static str, String)>) -> (String, JoinHandle<Vec<Captured>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut captured = Vec::new();
        for (content_type, payload) in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let end = loop {
                let mut buffer = [0; 4096];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break index + 4;
                }
            };
            let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            while request.len() < end + len {
                let mut buffer = [0; 8192];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            captured.push(Captured {
                head,
                body: serde_json::from_slice(&request[end..end + len]).unwrap(),
            });
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
        captured
    });
    (address, task)
}

/// Anthropic SSE events, chunked as `event:` + `data:` lines like the real API.
fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect()
}

fn home_with(config: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config.toml"), config).unwrap();
    home
}

async fn captured(task: JoinHandle<Vec<Captured>>) -> Vec<Captured> {
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn anthropic_custom_provider_from_user_config_runs_a_tool_loop() {
    let first = sse(&[
        json!({"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","content":[],"usage":{"input_tokens":20,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"需要写文件"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG-1"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"write_file","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"hello.txt\","}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"content\":\"hi\"}"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}),
        json!({"type":"message_stop"}),
    ]);
    let second = sse(&[
        json!({"type":"message_start","message":{"role":"assistant","usage":{"input_tokens":5,"cache_read_input_tokens":60,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"已写好"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]);
    let (url, task) = server(vec![
        ("text/event-stream", first),
        ("text/event-stream", second),
    ])
    .await;
    let home = home_with(&format!(
        r#"
default_provider = "claude-gw"
[providers.claude-gw]
protocol = "anthropic"
base_url = "{url}/anthropic"
model = "gw-sonnet"
api_key_env = "GW_TEST_KEY"
headers = {{ "X-Title" = "mako-test" }}
extra_body = {{ max_tokens = 4096, thinking = {{ type = "enabled", budget_tokens = 1024 }} }}
"#
    ));
    let workspace = tempfile::tempdir().unwrap();
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args(["run", "--workspace"])
        .arg(workspace.path())
        .args(["--allow-write", "--json", "写 hello.txt"])
        .env("MAKO_HOME", home.path())
        .env("GW_TEST_KEY", "gw-secret")
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["text"], "已写好");
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("hello.txt")).unwrap(),
        "hi"
    );
    let requests = captured(task).await;
    for request in &requests {
        assert!(
            request
                .head
                .starts_with("post /anthropic/v1/messages http/1.1")
        );
        assert!(request.head.contains("x-api-key: gw-secret"));
        assert!(request.head.contains("anthropic-version: 2023-06-01"));
        assert!(request.head.contains("x-title: mako-test"));
        assert!(!request.head.contains("authorization"));
        assert_eq!(request.body["model"], "gw-sonnet");
        assert_eq!(request.body["stream"], true);
        assert_eq!(request.body["max_tokens"], 4096);
        assert!(
            request.body["system"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Mako")
        );
        assert!(request.body["tools"][0].get("input_schema").is_some());
    }
    // The second request replays the thinking block with its signature before
    // the tool call, and answers it with a tool_result in a user turn.
    let messages = requests[1].body["messages"].as_array().unwrap();
    let assistant = &messages[messages.len() - 2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(
        assistant["content"][0],
        json!({"type":"thinking","thinking":"需要写文件","signature":"SIG-1"})
    );
    assert_eq!(assistant["content"][1]["type"], "tool_use");
    assert_eq!(
        assistant["content"][1]["input"],
        json!({"path":"hello.txt","content":"hi"})
    );
    let results = &messages[messages.len() - 1];
    assert_eq!(results["role"], "user");
    assert_eq!(results["content"][0]["type"], "tool_result");
    assert_eq!(results["content"][0]["tool_use_id"], "toolu_1");
}

#[tokio::test]
async fn openai_custom_provider_can_put_the_key_in_another_header() {
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"网关可用"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}});
    let (url, task) = server(vec![("application/json", reply.to_string())]).await;
    let home = home_with(&format!(
        r#"
[providers.azure-like]
base_url = "{url}/openai/v1"
model = "deploy-1"
api_key_env = "AZ_TEST_KEY"
auth_header = "api-key"
streaming = false
"#
    ));
    let workspace = tempfile::tempdir().unwrap();
    let result = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"))
        .args(["run", "--provider", "azure-like", "--json", "--workspace"])
        .arg(workspace.path())
        .arg("你好")
        .env("MAKO_HOME", home.path())
        .env("AZ_TEST_KEY", "az-secret")
        .output()
        .await
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["text"], "网关可用");
    let requests = captured(task).await;
    assert!(
        requests[0]
            .head
            .starts_with("post /openai/v1/chat/completions")
    );
    assert!(requests[0].head.contains("api-key: az-secret"));
    assert!(!requests[0].head.contains("authorization"));
    assert_eq!(requests[0].body["model"], "deploy-1");
}

#[tokio::test]
async fn providers_command_lists_merged_configuration_and_init_writes_user_template() {
    let home = tempfile::tempdir().unwrap();
    let mako = || {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mako"));
        command.env("MAKO_HOME", home.path());
        command
    };
    let init = mako().args(["init", "--user"]).output().unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let template = std::fs::read_to_string(home.path().join("config.toml")).unwrap();
    assert!(template.contains("protocol = \"anthropic\""));
    // Refuses to overwrite.
    assert!(
        !mako()
            .args(["init", "--user"])
            .output()
            .unwrap()
            .status
            .success()
    );
    // The all-comment template behaves like the built-in configuration.
    let listed = mako().arg("providers").output().unwrap();
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    assert!(text.contains("config.toml"), "{text}");
    assert!(text.contains("qwen") && !text.contains("自定义"), "{text}");
    std::fs::write(
        home.path().join("config.toml"),
        "[providers.mine]\nprotocol='anthropic'\nbase_url='https://api.example.com/anthropic'\nmodel='m'\napi_key_env='MINE_KEY'\n",
    )
    .unwrap();
    let listed = mako().arg("providers").output().unwrap();
    let text = String::from_utf8_lossy(&listed.stdout);
    let line = text.lines().find(|l| l.starts_with("mine")).unwrap();
    assert!(
        line.contains("anthropic") && line.contains("MINE_KEY") && line.contains("自定义"),
        "{line}"
    );
    assert!(text.contains("deepseek"), "{text}");
    // A broken user file is an error that names the file, not a silent fallback.
    std::fs::write(
        home.path().join("config.toml"),
        "[providers.mine]\nmodel='m'\n",
    )
    .unwrap();
    let listed = mako().arg("providers").output().unwrap();
    assert!(!listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stderr).contains("config.toml"));
}

/// `mako providers add` with the key in the environment, so the test never
/// touches the credential store of the machine it runs on.
#[tokio::test]
async fn provider_added_from_the_command_line_is_used_by_the_next_run() {
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"已接通"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}});
    let (url, task) = server(vec![("application/json", reply.to_string())]).await;
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    // The directory does not exist yet either.
    let mako_home = home.path().join("new");
    let mako = |args: &[&str]| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mako"));
        command
            .args(args)
            .current_dir(workspace.path())
            .stdin(std::process::Stdio::null())
            .env("MAKO_HOME", &mako_home)
            .env("MAKO_MINE_API_KEY", "cli-secret");
        command
    };
    let base_url = format!("{url}/v1");
    let add = ["providers", "add", "mine", "--base-url", &base_url];
    // Incomplete: nothing is created.
    let failed = mako(&add).output().await.unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("--model"));
    assert!(!mako_home.exists());

    let mut full = add.to_vec();
    full.extend(["--model", "m1", "--default"]);
    let added = mako(&full).output().await.unwrap();
    let text = String::from_utf8_lossy(&added.stdout);
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    assert!(text.contains("MAKO_MINE_API_KEY") && !text.contains("cli-secret"));
    let saved = std::fs::read_to_string(mako_home.join("config.toml")).unwrap();
    assert!(!saved.contains("cli-secret"), "{saved}");

    let result = mako(&["run", "--json", "你好"]).output().await.unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = captured(task).await;
    assert!(
        requests[0]
            .head
            .contains("authorization: bearer cli-secret")
    );
    assert_eq!(requests[0].body["model"], "m1");

    // A second add does not overwrite; the file is untouched.
    assert!(!mako(&full).output().await.unwrap().status.success());
    assert_eq!(
        std::fs::read_to_string(mako_home.join("config.toml")).unwrap(),
        saved
    );
}
