//! End-to-end MCP tests against fake servers (tests/fixtures/mcp_server.py).
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use mako_sdk::{
    McpHub, McpTools, PermissionKind, Permissions, ToolExecutor, WorkspaceTools,
    mcp::{ServerConfig, Status},
};
use serde_json::{Value, json};

fn python() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|p| {
        Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

fn fixture() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/mcp_server.py")
        .display()
        .to_string()
}

fn stdio_server(python: &str, mode: &str, log: &Path) -> ServerConfig {
    ServerConfig {
        command: Some(python.into()),
        args: vec![
            fixture(),
            "stdio".into(),
            mode.into(),
            log.display().to_string(),
        ],
        enabled: true,
        startup_timeout_secs: Some(20),
        tool_timeout_secs: Some(2),
        ..Default::default()
    }
}

fn names(tools: &impl ToolExecutor) -> Vec<String> {
    tools
        .definitions()
        .iter()
        .filter_map(|d| d["function"]["name"].as_str().map(str::to_owned))
        .filter(|n| n.starts_with("mcp__"))
        .collect()
}

fn executor(root: &Path, hub: Arc<McpHub>, mcp: bool) -> McpTools {
    McpTools::new(
        WorkspaceTools::new(
            root,
            Permissions {
                mcp,
                ..Default::default()
            },
        )
        .unwrap(),
        hub,
    )
}

fn sent(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn modern_stdio_server_lists_pages_calls_tools_and_restarts_after_a_crash() {
    let Some(python) = python() else {
        eprintln!("skipped: python not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("sent.jsonl");
    let servers = BTreeMap::from([("fake".to_owned(), stdio_server(python, "modern", &log))]);
    let hub = McpHub::new(dir.path(), &servers, false);
    let tools = executor(dir.path(), hub.clone(), true);
    tools.prepare().await;
    let (status, warnings) = hub.status();
    assert_eq!(status[0].status, Status::Ready, "{status:?}");
    assert_eq!(status[0].protocol.as_deref(), Some("2026-07-28"));
    assert_eq!(status[0].server.as_deref(), Some("fake-modern 1.0"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let listed = names(&tools);
    assert_eq!(listed.len(), 6, "both pages are listed: {listed:?}");
    assert!(listed.contains(&"mcp__fake__echo".to_owned()));
    assert!(
        listed
            .iter()
            .any(|n| n.starts_with("mcp__fake__dotted_name_"))
    );

    assert_eq!(
        tools.required_permission("mcp__fake__echo"),
        Some(PermissionKind::Mcp)
    );
    assert_eq!(tools.required_permission("read_file"), None);
    let echo = tools.execute("mcp__fake__echo", r#"{"text":"你好"}"#).await;
    assert_eq!(echo, json!({"ok":true,"result":"echo:你好"}));
    let failed = tools.execute("mcp__fake__fail", "").await;
    assert_eq!(failed, json!({"ok":false,"error":"tool failed on purpose"}));
    let structured = tools.execute("mcp__fake__dotted_name_0", "{}").await;
    assert_eq!(structured["ok"], false, "unknown exposed name is refused");
    let bad = tools.execute("mcp__fake__echo", "[1]").await;
    assert!(bad["error"].as_str().unwrap().contains("JSON 对象"));

    // Every modern request carries the per-request metadata.
    let requests: Vec<Value> = sent(&log)
        .into_iter()
        .filter(|m| m.get("id").is_some())
        .collect();
    assert_eq!(requests[0]["method"], "server/discover");
    for request in &requests {
        let meta = &request["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        assert_eq!(meta["io.modelcontextprotocol/clientInfo"]["name"], "mako");
    }
    assert!(requests.iter().all(|m| m["method"] != "initialize"));

    // A timed-out call is cancelled on the server too.
    let slow = tools.execute("mcp__fake__slow", r#"{"secs":10}"#).await;
    assert!(slow["error"].as_str().unwrap().contains("2 秒"), "{slow}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        sent(&log)
            .iter()
            .any(|m| m["method"] == "notifications/cancelled")
    );

    // The server exits; the next call restarts it transparently.
    let crash = tools.execute("mcp__fake__crash", "{}").await;
    assert_eq!(crash["ok"], false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let again = tools.execute("mcp__fake__echo", r#"{"text":"back"}"#).await;
    assert_eq!(again, json!({"ok":true,"result":"echo:back"}));
    hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_stdio_servers_fall_back_to_the_initialize_handshake() {
    let Some(python) = python() else {
        eprintln!("skipped: python not found");
        return;
    };
    for mode in ["legacy-error", "legacy-silent", "legacy-exit"] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("sent.jsonl");
        let servers = BTreeMap::from([("old".to_owned(), stdio_server(python, mode, &log))]);
        let hub = McpHub::new(dir.path(), &servers, false);
        let tools = executor(dir.path(), hub.clone(), true);
        tools.prepare().await;
        let (status, _) = hub.status();
        assert_eq!(status[0].status, Status::Ready, "{mode}: {status:?}");
        assert_eq!(status[0].protocol.as_deref(), Some("2025-06-18"), "{mode}");
        assert_eq!(names(&tools).len(), 6, "{mode}");
        let echo = tools.execute("mcp__old__echo", r#"{"text":"hi"}"#).await;
        assert_eq!(echo, json!({"ok":true,"result":"echo:hi"}), "{mode}");
        let messages = sent(&log);
        let initialize = messages
            .iter()
            .position(|m| m["method"] == "initialize")
            .unwrap();
        assert_eq!(
            messages[initialize + 1]["method"],
            "notifications/initialized",
            "{mode}"
        );
        assert_eq!(
            messages[initialize]["params"]["protocolVersion"],
            "2025-11-25"
        );
        // Mako answers the server's roots/list request instead of ignoring it.
        assert!(
            messages
                .iter()
                .any(|m| m["id"] == "srv-1" && m["error"]["code"] == -32601),
            "{mode}: {messages:?}"
        );
        hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_need_the_mcp_capability_and_project_servers_need_trust() {
    let Some(python) = python() else {
        eprintln!("skipped: python not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("sent.jsonl");
    let project = json!({"mcpServers":{"proj":{
        "command": python,
        "args": [fixture(), "stdio", "modern", log.display().to_string()]
    }}});
    std::fs::write(dir.path().join(".mcp.json"), project.to_string()).unwrap();
    let hub = McpHub::new(dir.path(), &BTreeMap::new(), false);
    hub.ready().await;
    assert_eq!(hub.untrusted().len(), 1);
    assert_eq!(hub.status().0[0].status, Status::Untrusted);
    assert!(
        !log.exists(),
        "an untrusted project server must not be started"
    );

    assert_eq!(hub.trust_project(), ["proj"]);
    hub.ready().await;
    assert_eq!(hub.status().0[0].status, Status::Ready);
    // Without the capability the model is not offered MCP tools and calls are refused,
    // but approval review still knows them.
    let tools = executor(dir.path(), hub.clone(), false);
    assert!(names(&tools).is_empty());
    assert!(
        tools
            .approval_definitions()
            .iter()
            .any(|d| d["function"]["name"] == "mcp__proj__echo")
    );
    let refused = tools.execute("mcp__proj__echo", r#"{"text":"x"}"#).await;
    assert!(refused["error"].as_str().unwrap().contains("--allow-mcp"));
    let approved = tools
        .execute_approved("mcp__proj__echo", r#"{"text":"x"}"#)
        .await;
    assert_eq!(approved["result"], "echo:x");
    hub.reset_session_trust();
    assert_eq!(hub.status().0[0].status, Status::Untrusted);
    assert!(hub.restart(Some("proj")).is_err());
    assert!(
        tools
            .approval_definitions()
            .iter()
            .all(|d| d["function"]["name"] != "mcp__proj__echo")
    );
    assert_eq!(hub.trust_project(), ["proj"]);
    hub.reset_session_trust();
    hub.ready().await;
    assert_eq!(hub.status().0[0].status, Status::Untrusted);
    hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_reported_without_blocking_other_servers() {
    let dir = tempfile::tempdir().unwrap();
    let servers = BTreeMap::from([
        (
            "missing".to_owned(),
            ServerConfig {
                command: Some("mako-no-such-mcp-server".into()),
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "needs-env".to_owned(),
            ServerConfig {
                url: Some("https://example.com/mcp".into()),
                headers: [(
                    "Authorization".into(),
                    "Bearer ${MAKO_TEST_UNSET_TOKEN}".into(),
                )]
                .into(),
                enabled: true,
                ..Default::default()
            },
        ),
        (
            "off".to_owned(),
            ServerConfig {
                command: Some("whatever".into()),
                enabled: false,
                ..Default::default()
            },
        ),
    ]);
    let hub = McpHub::new(dir.path(), &servers, true);
    hub.ready().await;
    let (status, _) = hub.status();
    let by_name: BTreeMap<_, _> = status
        .iter()
        .map(|s| (s.name.as_str(), &s.status))
        .collect();
    assert!(matches!(by_name["missing"], Status::Failed(e) if e.contains("无法启动")));
    assert!(
        matches!(by_name["needs-env"], Status::Failed(e) if e.contains("MAKO_TEST_UNSET_TOKEN"))
    );
    assert_eq!(*by_name["off"], Status::Disabled);
    assert!(hub.definitions().is_empty());
}

struct HttpFixture {
    child: std::process::Child,
    url: String,
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn http_fixture(python: &str, mode: &str, dir: &Path) -> HttpFixture {
    let port_file: PathBuf = dir.join(format!("{mode}.port"));
    let mut fixture = HttpFixture {
        child: Command::new(python)
            .args([
                fixture().as_str(),
                "http",
                mode,
                port_file.to_str().unwrap(),
            ])
            .spawn()
            .unwrap(),
        url: String::new(),
    };
    for _ in 0..100 {
        if let Ok(port) = std::fs::read_to_string(&port_file) {
            fixture.url = format!("http://127.0.0.1:{port}/mcp");
            return fixture;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("HTTP fixture did not start");
}

#[tokio::test(flavor = "multi_thread")]
async fn streamable_http_supports_modern_headers_and_legacy_sessions() {
    let Some(python) = python() else {
        eprintln!("skipped: python not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    for (mode, protocol) in [("modern", "2026-07-28"), ("legacy", "2025-11-25")] {
        let server = http_fixture(python, mode, dir.path()).await;
        let config = ServerConfig {
            kind: Some("http".into()),
            url: Some(server.url.clone()),
            headers: [("Authorization".into(), "Bearer ${FIXTURE_TOKEN}".into())].into(),
            enabled: true,
            ..Default::default()
        };
        let servers = BTreeMap::from([("web".to_owned(), config.clone())]);
        let env = |name: &str| (name == "FIXTURE_TOKEN").then(|| "test-token".to_owned());
        let hub = McpHub::with_env(dir.path(), &servers, false, Box::new(env));
        let tools = executor(dir.path(), hub.clone(), true);
        tools.prepare().await;
        let (status, warnings) = hub.status();
        assert_eq!(status[0].status, Status::Ready, "{mode}: {status:?}");
        assert_eq!(status[0].protocol.as_deref(), Some(protocol), "{mode}");
        assert!(warnings.is_empty(), "{mode}: {warnings:?}");
        assert_eq!(names(&tools).len(), 6, "{mode}");
        let echo = tools.execute("mcp__web__echo", r#"{"text":"sse"}"#).await;
        assert_eq!(echo, json!({"ok":true,"result":"echo:sse"}), "{mode}");
        let region = tools
            .execute("mcp__web__region", r#"{"region":"华东","q":"x"}"#)
            .await;
        assert_eq!(region, json!({"ok":true,"result":"region:华东"}), "{mode}");
        hub.shutdown().await;

        // Wrong credentials fail with a readable message.
        let wrong = |name: &str| (name == "FIXTURE_TOKEN").then(|| "nope".to_owned());
        let hub = McpHub::with_env(dir.path(), &servers, false, Box::new(wrong));
        hub.ready().await;
        let (status, _) = hub.status();
        assert!(
            matches!(&status[0].status, Status::Failed(e) if e.contains("401")),
            "{mode}: {status:?}"
        );
    }
}

/// Real third-party server over npx. Run with:
/// `MAKO_REAL_MCP=1 cargo test -p mako-sdk --test mcp real_ -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads @modelcontextprotocol/server-filesystem with npx"]
async fn real_filesystem_server_over_npx() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hello.txt"), "来自真实服务器").unwrap();
    let servers = BTreeMap::from([(
        "fs".to_owned(),
        ServerConfig {
            command: Some("npx".into()),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-filesystem".into(),
                dir.path().display().to_string(),
            ],
            startup_timeout_secs: Some(120),
            ..Default::default()
        },
    )]);
    let hub = McpHub::new(dir.path(), &servers, false);
    let tools = executor(dir.path(), hub.clone(), true);
    tools.prepare().await;
    let (status, warnings) = hub.status();
    println!("{status:#?}\n{warnings:?}");
    assert_eq!(status[0].status, Status::Ready);
    let path = dir.path().join("hello.txt").display().to_string();
    let name = names(&tools)
        .into_iter()
        .find(|n| n == "mcp__fs__read_text_file" || n == "mcp__fs__read_file")
        .expect("read tool");
    let result = tools
        .execute(&name, &json!({ "path": path }).to_string())
        .await;
    println!("{result}");
    assert_eq!(result["ok"], true, "{result}");
    assert!(
        result["result"]
            .as_str()
            .unwrap()
            .contains("来自真实服务器")
    );
    hub.shutdown().await;
}

const PYTHON_SDK_SERVER: &str = r#"
import sys
from mcp.server.mcpserver import MCPServer
mcp = MCPServer("py-demo")
@mcp.tool()
def add(a: int, b: int) -> int:
    """Add two numbers"""
    return a + b
@mcp.tool()
def greet(name: str) -> str:
    """Greet someone"""
    return f"你好，{name}"
if sys.argv[1] == "stdio":
    mcp.run("stdio")
else:
    mcp.run("streamable-http", host="127.0.0.1", port=int(sys.argv[2]))
"#;

/// Official Python SDK (mcp 2.x speaks 2026-07-28) over stdio and Streamable HTTP. Run with:
/// `MAKO_REAL_MCP_PYTHON=/path/to/venv/bin/python cargo test -p mako-sdk --test mcp real_ -- --ignored`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a Python environment with the official `mcp` 2.x package"]
async fn real_python_sdk_server_over_stdio_and_http() {
    let python = std::env::var("MAKO_REAL_MCP_PYTHON").expect("MAKO_REAL_MCP_PYTHON");
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("server.py");
    std::fs::write(&script, PYTHON_SDK_SERVER).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut http = Command::new(&python)
        .args([script.to_str().unwrap(), "http", &port.to_string()])
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let servers = BTreeMap::from([
        (
            "pystdio".to_owned(),
            ServerConfig {
                command: Some(python.clone()),
                args: vec![script.display().to_string(), "stdio".into()],
                ..Default::default()
            },
        ),
        (
            "pyhttp".to_owned(),
            ServerConfig {
                url: Some(format!("http://127.0.0.1:{port}/mcp")),
                ..Default::default()
            },
        ),
    ]);
    let hub = McpHub::new(dir.path(), &servers, false);
    let tools = executor(dir.path(), hub.clone(), true);
    tools.prepare().await;
    let (status, warnings) = hub.status();
    println!("{status:#?}\n{warnings:?}");
    for server in ["pystdio", "pyhttp"] {
        let entry = status.iter().find(|s| s.name == server).unwrap();
        assert_eq!(entry.status, Status::Ready, "{server}");
        let sum = tools
            .execute(&format!("mcp__{server}__add"), r#"{"a":2,"b":40}"#)
            .await;
        assert_eq!(sum["ok"], true, "{server}: {sum}");
        assert!(sum["result"].as_str().unwrap().contains("42"), "{sum}");
        let greet = tools
            .execute(&format!("mcp__{server}__greet"), r#"{"name":"Mako"}"#)
            .await;
        assert_eq!(greet["result"], "你好，Mako", "{server}: {greet}");
    }
    hub.shutdown().await;
    let _ = http.kill();
    let _ = http.wait();
}
