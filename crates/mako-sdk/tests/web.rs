//! web_fetch / web_search end to end against a local HTTP server, plus the
//! capability gate that keeps both behind `--allow-web` or host approval.
use mako_sdk::{
    PermissionKind, Permissions, ToolExecutor, WebConfig, WebTools, WorkspaceTools,
    web::SearchProvider,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

/// One recorded request: request line, headers (lowercased names) and body.
#[derive(Clone, Debug)]
struct Seen {
    line: String,
    headers: Vec<(String, String)>,
    body: String,
}

/// Minimal HTTP/1.1 server: `route` maps a request line to (status, headers, body).
fn serve(
    route: impl Fn(&str) -> (u16, Vec<(&'static str, String)>, Vec<u8>) + Send + 'static,
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut headers = Vec::new();
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                let (k, v) = header.split_once(':').unwrap();
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
            }
            let length = headers
                .iter()
                .find(|(k, _)| k == "content-length")
                .map_or(0, |(_, v)| v.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let line = line.trim_end().to_owned();
            log.lock().unwrap().push(Seen {
                line: line.clone(),
                headers,
                body: String::from_utf8_lossy(&body).into(),
            });
            let (status, headers, body) = route(&line);
            let mut response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (k, v) in headers {
                response.push_str(&format!("{k}: {v}\r\n"));
            }
            response.push_str("\r\n");
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (base, seen)
}

fn tools(
    web: bool,
    config: WebConfig,
    env: &'static [(&'static str, &'static str)],
) -> WebTools<WorkspaceTools> {
    let dir = tempfile::tempdir().unwrap().keep();
    let workspace = WorkspaceTools::new(
        &dir,
        Permissions {
            web,
            ..Default::default()
        },
    )
    .unwrap();
    WebTools::with_env(workspace, config, move |name| {
        env.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    })
    .unwrap()
}

fn local() -> WebConfig {
    WebConfig {
        allow_private_hosts: true,
        ..Default::default()
    }
}

fn names(definitions: Vec<Value>) -> Vec<String> {
    definitions
        .iter()
        .filter_map(|d| d["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

const PAGE: &str = "<!doctype html><html><head><title>Release 2.0</title><style>p{}</style></head><body><nav>menu</nav><main><h1>What's new</h1><p>The <code>spawn</code> API now returns a handle.</p><ul><li>one</li><li>two</li></ul></main><script>steal()</script></body></html>";

#[tokio::test]
async fn fetch_converts_html_follows_redirects_and_pages_from_cache() {
    let (base, seen) = serve(|line| match line {
        l if l.starts_with("GET /old ") => (301, vec![("Location", "/release".into())], vec![]),
        l if l.starts_with("GET /release ") => (
            200,
            vec![("Content-Type", "text/html; charset=utf-8".into())],
            PAGE.into(),
        ),
        _ => (404, vec![], b"missing".to_vec()),
    });
    let tools = tools(true, local(), &[]);
    let first = tools
        .execute(
            "web_fetch",
            &json!({"url": format!("{base}/old"), "max_chars": 1000}).to_string(),
        )
        .await;
    assert_eq!(first["ok"], true, "{first}");
    let result = &first["result"];
    assert_eq!(result["url"], format!("{base}/release"));
    assert_eq!(result["title"], "Release 2.0");
    let content = result["content"].as_str().unwrap();
    assert!(content.contains("# What's new"), "{content}");
    assert!(content.contains("`spawn`"));
    assert!(!content.contains("steal") && !content.contains("menu"));
    assert_eq!(result["truncated"], false);

    // Paging the same URL is served from the cache: no second request.
    let total = result["total_chars"].as_u64().unwrap();
    let again = tools
        .execute(
            "web_fetch",
            &json!({"url": format!("{base}/old"), "start_char": 10, "max_chars": 1000}).to_string(),
        )
        .await;
    assert_eq!(again["result"]["cached"], true, "{again}");
    assert_eq!(
        again["result"]["content"].as_str().unwrap().chars().count() as u64,
        total - 10
    );
    assert_eq!(seen.lock().unwrap().len(), 2, "redirect + page only");

    let missing = tools
        .execute(
            "web_fetch",
            &json!({"url": format!("{base}/nope")}).to_string(),
        )
        .await;
    assert_eq!(missing["ok"], false);
    assert!(
        missing["error"].as_str().unwrap().contains("HTTP 404"),
        "{missing}"
    );
}

#[tokio::test]
async fn long_pages_are_paged_by_characters() {
    let body = format!("<html><body><p>{}</p></body></html>", "字".repeat(3000));
    let (base, _) = serve(move |_| {
        (
            200,
            vec![("Content-Type", "text/html".into())],
            body.clone().into(),
        )
    });
    let tools = tools(true, local(), &[]);
    let page = tools
        .execute(
            "web_fetch",
            &json!({"url": base, "max_chars": 1000}).to_string(),
        )
        .await;
    let result = &page["result"];
    assert_eq!(result["truncated"], true, "{page}");
    assert_eq!(result["next_start_char"], 1000);
    assert_eq!(result["content"].as_str().unwrap().chars().count(), 1000);
}

#[tokio::test]
async fn private_addresses_are_refused_by_default() {
    let (base, seen) = serve(|_| (200, vec![], b"secret".to_vec()));
    let tools = tools(true, WebConfig::default(), &[]);
    let refused = tools
        .execute("web_fetch", &json!({"url": base}).to_string())
        .await;
    assert_eq!(refused["ok"], false);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("allow_private_hosts"),
        "{refused}"
    );
    assert!(
        seen.lock().unwrap().is_empty(),
        "no request may reach the host"
    );
    for url in [
        "file:///etc/passwd",
        "http://169.254.169.254/latest/meta-data/",
    ] {
        let refused = tools
            .execute("web_fetch", &json!({"url": url}).to_string())
            .await;
        assert_eq!(refused["ok"], false, "{url}");
    }
}

#[tokio::test]
async fn search_sends_key_only_as_header_and_normalizes_results() {
    let (base, seen) = serve(|_| {
        (
            200,
            vec![("Content-Type", "application/json".into())],
            json!({"code":200,"data":{"webPages":{"value":[
                {"name":"Tokio 1.50 发布","url":"https://tokio.rs/blog/1-50","snippet":"s","summary":"新增 JoinSet::spawn_local","datePublished":"2026-12-01T10:00:00+08:00"}
            ]}}})
            .to_string()
            .into(),
        )
    });
    let config = WebConfig {
        search_provider: Some(SearchProvider::Bocha),
        endpoint: Some(format!("{base}/v1/web-search")),
        ..Default::default()
    };
    let tools = tools(true, config, &[("BOCHA_API_KEY", "sk-test")]);
    assert!(names(tools.definitions()).contains(&"web_search".to_owned()));
    let result = tools
        .execute(
            "web_search",
            &json!({"query":"tokio 最新版本","max_results":3,"freshness":"month"}).to_string(),
        )
        .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["provider"], "bocha");
    let hit = &result["result"]["results"][0];
    assert_eq!(hit["url"], "https://tokio.rs/blog/1-50");
    assert_eq!(hit["snippet"], "新增 JoinSet::spawn_local");

    let request = seen.lock().unwrap()[0].clone();
    assert!(request.line.starts_with("POST /v1/web-search "));
    assert!(
        request
            .headers
            .contains(&("authorization".into(), "Bearer sk-test".into()))
    );
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(
        body,
        json!({"query":"tokio 最新版本","count":3,"summary":true,"freshness":"oneMonth"})
    );
    assert!(
        !result.to_string().contains("sk-test"),
        "the key never reaches the model"
    );
}

#[tokio::test]
async fn search_errors_explain_bad_keys() {
    let (base, _) = serve(|_| (401, vec![], b"{\"error\":\"invalid api key\"}".to_vec()));
    let config = WebConfig {
        search_provider: Some(SearchProvider::Tavily),
        endpoint: Some(format!("{base}/search")),
        ..Default::default()
    };
    let tools = tools(true, config, &[("TAVILY_API_KEY", "bad")]);
    let result = tools.execute("web_search", r#"{"query":"x"}"#).await;
    assert_eq!(result["ok"], false);
    let error = result["error"].as_str().unwrap();
    assert!(
        error.contains("HTTP 401") && error.contains("API Key"),
        "{error}"
    );
}

#[tokio::test]
async fn web_tools_need_the_web_capability() {
    let tools = tools(false, local(), &[("BRAVE_SEARCH_API_KEY", "k")]);
    // Non-interactive without --allow-web: the model is not offered the tools...
    let offered = names(tools.definitions());
    assert!(
        !offered.iter().any(|n| n.starts_with("web_")),
        "{offered:?}"
    );
    // ...an interactive host offers them and asks first...
    let approvable = names(tools.approval_definitions());
    assert!(approvable.contains(&"web_fetch".to_owned()));
    assert!(approvable.contains(&"web_search".to_owned()));
    assert_eq!(
        tools.required_permission("web_fetch"),
        Some(PermissionKind::Web)
    );
    assert_eq!(
        tools.required_permission("web_search"),
        Some(PermissionKind::Web)
    );
    assert_eq!(tools.required_permission("read_file"), None);
    // ...and a direct call is refused.
    let refused = tools
        .execute("web_fetch", r#"{"url":"https://example.com"}"#)
        .await;
    assert!(refused["error"].as_str().unwrap().contains("--allow-web"));
}

#[tokio::test]
async fn search_is_hidden_without_a_key_and_everything_when_disabled() {
    let tools = tools(true, local(), &[]);
    let offered = names(tools.definitions());
    assert!(offered.contains(&"web_fetch".to_owned()));
    assert!(!offered.contains(&"web_search".to_owned()));
    assert!(
        tools
            .web_search_status()
            .unwrap()
            .describe()
            .contains("BOCHA_API_KEY")
    );

    let off = WebConfig {
        enabled: false,
        ..Default::default()
    };
    let tools = self::tools(true, off, &[("BOCHA_API_KEY", "k")]);
    assert!(
        !names(tools.approval_definitions())
            .iter()
            .any(|n| n.starts_with("web_"))
    );
    assert_eq!(tools.required_permission("web_fetch"), None);
}
