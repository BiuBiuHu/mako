//! JSON-RPC transports for MCP: newline-delimited stdio and Streamable HTTP.
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::Path,
    process::Stdio as ProcessStdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::oneshot,
};

/// One JSON-RPC message; larger lines mean a broken or hostile server.
const MAX_MESSAGE: u64 = 16 * 1024 * 1024;
const STDERR_LINES: usize = 20;

#[async_trait]
pub(crate) trait Transport: Send + Sync {
    /// Sends a request (an `id` is assigned here) and returns the whole JSON-RPC
    /// response object, `result` or `error`. Dropping the future cancels it.
    async fn request(&self, message: Value, headers: Vec<(String, String)>) -> Result<Value>;
    async fn notify(&self, message: Value) -> Result<()>;
    fn alive(&self) -> bool;
    /// Legacy (handshake) versions put the negotiated version in HTTP headers.
    fn set_protocol(&self, _version: &str) {}
    /// Recent server stderr, for diagnostics only.
    fn log_tail(&self) -> Vec<String> {
        Vec::new()
    }
    async fn close(&self);
}

pub(crate) fn is_response(message: &Value) -> bool {
    message.get("method").is_none()
        && (message.get("result").is_some() || message.get("error").is_some())
}

// ---------------------------------------------------------------- stdio

#[cfg(not(windows))]
type ChildHandle = tokio::process::Child;
#[cfg(windows)]
type ChildHandle = Box<dyn process_wrap::tokio::TokioChildWrapper>;

fn native(child: &mut ChildHandle) -> &mut tokio::process::Child {
    #[cfg(windows)]
    {
        child.inner_mut()
    }
    #[cfg(not(windows))]
    {
        child
    }
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;
type Writer = Arc<tokio::sync::Mutex<Option<tokio::process::ChildStdin>>>;

pub(crate) struct Stdio {
    writer: Writer,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    child: tokio::sync::Mutex<Option<ChildHandle>>,
    #[cfg(unix)]
    _group: crate::tools::ProcessGroup,
}

impl Stdio {
    pub(crate) fn spawn(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: &Path,
    ) -> Result<Self> {
        let program = resolve_program(command);
        let mut process = tokio::process::Command::new(&program);
        process
            .args(args)
            .envs(env)
            .current_dir(cwd)
            .stdin(ProcessStdio::piped())
            .stdout(ProcessStdio::piped())
            .stderr(ProcessStdio::piped())
            .kill_on_drop(true);
        // Own process group: terminal signals do not reach the server, and the
        // whole tree (npx -> node) is ended with it.
        #[cfg(unix)]
        process.process_group(0);
        #[cfg(not(windows))]
        let mut child = process
            .spawn()
            .with_context(|| format!("无法启动 MCP 服务器命令 {command}"))?;
        #[cfg(windows)]
        let mut child = {
            use process_wrap::tokio::{JobObject, KillOnDrop, TokioCommandWrap};
            let mut wrapped = TokioCommandWrap::from(process);
            wrapped.wrap(KillOnDrop).wrap(JobObject);
            wrapped
                .spawn()
                .with_context(|| format!("无法启动 MCP 服务器命令 {command}"))?
        };
        #[cfg(unix)]
        let group =
            crate::tools::ProcessGroup(native(&mut child).id().context("进程没有 PID")? as i32);
        let stdin = native(&mut child).stdin.take().context("无 stdin")?;
        let stdout = native(&mut child).stdout.take().context("无 stdout")?;
        let stderr_pipe = native(&mut child).stderr.take().context("无 stderr")?;
        let writer: Writer = Arc::new(tokio::sync::Mutex::new(Some(stdin)));
        let pending: Pending = Default::default();
        let alive = Arc::new(AtomicBool::new(true));
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        tokio::spawn(read_stdout(
            stdout,
            pending.clone(),
            writer.clone(),
            alive.clone(),
            stderr.clone(),
        ));
        tokio::spawn(read_stderr(stderr_pipe, stderr.clone()));
        Ok(Self {
            writer,
            pending,
            next: AtomicU64::new(1),
            alive,
            stderr,
            child: tokio::sync::Mutex::new(Some(child)),
            #[cfg(unix)]
            _group: group,
        })
    }
}

async fn write_line(writer: &Writer, message: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    let mut guard = writer.lock().await;
    let stdin = guard.as_mut().context("MCP 服务器输入已关闭")?;
    stdin.write_all(&line).await.context("MCP 服务器已退出")?;
    stdin.flush().await.context("MCP 服务器已退出")?;
    Ok(())
}

fn push_log(log: &Mutex<VecDeque<String>>, line: String) {
    let mut log = log.lock().unwrap();
    if log.len() >= STDERR_LINES {
        log.pop_front();
    }
    log.push_back(crate::tools::truncate(&line, 500));
}

async fn read_stdout(
    stdout: impl AsyncRead + Unpin,
    pending: Pending,
    writer: Writer,
    alive: Arc<AtomicBool>,
    log: Arc<Mutex<VecDeque<String>>>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_MESSAGE + 1)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() as u64 > MAX_MESSAGE => {
                push_log(&log, "[mako] MCP 消息超过 16 MiB，已断开".into());
                break;
            }
            Ok(_) => {}
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            if !line.iter().all(u8::is_ascii_whitespace) {
                push_log(
                    &log,
                    format!(
                        "[mako] 忽略非 JSON 输出：{}",
                        String::from_utf8_lossy(&line).trim()
                    ),
                );
            }
            continue;
        };
        if is_response(&message) {
            if let Some(id) = message["id"].as_u64() {
                if let Some(reply) = pending.lock().unwrap().remove(&id) {
                    let _ = reply.send(message);
                }
            }
        } else if message.get("id").is_some() && message.get("method").is_some() {
            // Legacy servers may send requests (roots, sampling...). Mako declares
            // none of those capabilities, so answer instead of leaving them hanging.
            let reply = json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32601,"message":"Mako 不支持此客户端能力"}});
            let _ = write_line(&writer, &reply).await;
        }
        // Notifications (progress, logging, list_changed) are not used yet.
    }
    alive.store(false, Ordering::SeqCst);
    // Dropping the senders fails every waiting request at once.
    pending.lock().unwrap().clear();
}

async fn read_stderr(stderr: impl AsyncRead + Unpin, log: Arc<Mutex<VecDeque<String>>>) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(64 * 1024)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                if !text.is_empty() {
                    push_log(&log, text);
                }
            }
        }
    }
}

/// Removes the waiting entry and tells the server when a request is abandoned
/// (timeout or the user cancelled the task).
struct CancelGuard<'a> {
    transport: &'a Stdio,
    id: u64,
    done: bool,
    notify: bool,
}
impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.transport.pending.lock().unwrap().remove(&self.id);
        if !self.notify {
            return;
        }
        let writer = self.transport.writer.clone();
        let id = self.id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let notice = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id,"reason":"cancelled by client"}});
                let _ = write_line(&writer, &notice).await;
            });
        }
    }
}

#[async_trait]
impl Transport for Stdio {
    async fn request(&self, mut message: Value, _headers: Vec<(String, String)>) -> Result<Value> {
        ensure!(self.alive(), "MCP 服务器已退出");
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        message["id"] = json!(id);
        let (reply, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, reply);
        // A timed-out probe is not cancelled: a legacy server must see `initialize`
        // as the next message, and it never knew the probe anyway.
        let probe = message["method"] == "server/discover";
        let mut guard = CancelGuard {
            transport: self,
            id,
            done: false,
            notify: !probe,
        };
        write_line(&self.writer, &message).await?;
        let response = receiver
            .await
            .map_err(|_| anyhow::anyhow!("MCP 服务器已退出"));
        guard.done = true;
        response
    }
    async fn notify(&self, message: Value) -> Result<()> {
        write_line(&self.writer, &message).await
    }
    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
    fn log_tail(&self) -> Vec<String> {
        self.stderr.lock().unwrap().iter().cloned().collect()
    }
    async fn close(&self) {
        // Spec shutdown: close stdin, give the server a moment, then terminate.
        self.writer.lock().await.take();
        if let Some(mut child) = self.child.lock().await.take() {
            if tokio::time::timeout(Duration::from_secs(2), native(&mut child).wait())
                .await
                .is_err()
            {
                #[cfg(windows)]
                let _ = child.start_kill();
                let _ = native(&mut child).kill().await;
            }
        }
        self.alive.store(false, Ordering::SeqCst);
    }
}

/// Windows only runs `.exe` by bare name; `npx`/`uvx` are often `.cmd` shims.
#[cfg(windows)]
fn resolve_program(command: &str) -> std::path::PathBuf {
    let path = Path::new(command);
    if path.extension().is_some() || path.components().count() > 1 {
        return path.to_owned();
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    if let Some(dirs) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&dirs) {
            for ext in exts.split(';').filter(|e| !e.is_empty()) {
                let candidate = dir.join(format!("{command}{ext}"));
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    path.to_owned()
}
#[cfg(not(windows))]
fn resolve_program(command: &str) -> std::path::PathBuf {
    command.into()
}

// ---------------------------------------------------------------- HTTP

pub(crate) struct Http {
    client: reqwest::Client,
    url: String,
    headers: reqwest::header::HeaderMap,
    next: AtomicU64,
    /// Legacy only: `Mcp-Session-Id` minted by `initialize`.
    session: Mutex<Option<String>>,
    /// Legacy only: negotiated version for the `MCP-Protocol-Version` header.
    protocol: Mutex<Option<String>>,
    alive: AtomicBool,
}

impl Http {
    pub(crate) fn new(url: &str, headers: &BTreeMap<String, String>) -> Result<Self> {
        let mut map = reqwest::header::HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes())?,
                reqwest::header::HeaderValue::from_str(value)?,
            );
        }
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()?,
            url: url.into(),
            headers: map,
            next: AtomicU64::new(1),
            session: Mutex::new(None),
            protocol: Mutex::new(None),
            alive: AtomicBool::new(true),
        })
    }

    fn post(&self, message: &Value, extra: &[(String, String)]) -> reqwest::RequestBuilder {
        let version = message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.protocol.lock().unwrap().clone());
        let mut request = self
            .client
            .post(&self.url)
            .headers(self.headers.clone())
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json");
        if let Some(version) = version {
            request = request.header("MCP-Protocol-Version", version);
        }
        if let Some(method) = message["method"].as_str() {
            request = request.header("Mcp-Method", method);
            if matches!(method, "tools/call" | "resources/read" | "prompts/get") {
                let params = &message["params"];
                if let Some(name) = params["name"].as_str().or(params["uri"].as_str()) {
                    request = request.header("Mcp-Name", header_value(name));
                }
            }
        }
        if let Some(session) = self.session.lock().unwrap().clone() {
            request = request.header("Mcp-Session-Id", session);
        }
        for (name, value) in extra {
            request = request.header(name.as_str(), value.as_str());
        }
        request.json(message)
    }
}

#[async_trait]
impl Transport for Http {
    async fn request(&self, mut message: Value, headers: Vec<(String, String)>) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        message["id"] = json!(id);
        let mut response = self
            .post(&message, &headers)
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("无法连接 MCP 服务器：{}", error.without_url()))?;
        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            *self.session.lock().unwrap() = Some(session.to_owned());
        }
        let status = response.status();
        let event_stream = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        if status.is_success() && event_stream {
            return read_event_stream(&mut response, id).await;
        }
        let body = read_body(&mut response, 8 * 1024 * 1024).await?;
        let parsed = serde_json::from_slice::<Value>(&body).ok();
        match parsed {
            Some(value) if is_response(&value) && !matches!(status.as_u16(), 401 | 403) => {
                Ok(value)
            }
            _ if status.is_success() => bail!("MCP 服务器返回了无法识别的响应"),
            _ => {
                let snippet = crate::tools::truncate(String::from_utf8_lossy(&body).trim(), 300);
                let hint = if matches!(status.as_u16(), 401 | 403) {
                    "；需要认证时在 headers 中配置令牌（OAuth 登录暂未支持）"
                } else {
                    ""
                };
                bail!("MCP 服务器 HTTP {status}{hint}：{snippet}")
            }
        }
    }
    async fn notify(&self, message: Value) -> Result<()> {
        let response = self.post(&message, &[]).send().await?;
        ensure!(
            response.status().is_success(),
            "MCP 通知被拒绝：HTTP {}",
            response.status()
        );
        Ok(())
    }
    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
    fn set_protocol(&self, version: &str) {
        *self.protocol.lock().unwrap() = Some(version.into());
    }
    async fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let session = self.session.lock().unwrap().take();
        if let Some(session) = session {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.client
                    .delete(&self.url)
                    .headers(self.headers.clone())
                    .header("Mcp-Session-Id", session)
                    .send(),
            )
            .await;
        }
    }
}

async fn read_body(response: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        body.extend_from_slice(&chunk);
        ensure!(body.len() <= limit, "MCP 响应超过 8 MiB");
    }
    Ok(body)
}

async fn read_event_stream(response: &mut reqwest::Response, id: u64) -> Result<Value> {
    let mut buffer = Vec::new();
    let mut total = 0usize;
    while let Some(chunk) = response.chunk().await? {
        total += chunk.len();
        ensure!(total as u64 <= MAX_MESSAGE, "MCP 事件流超过 16 MiB");
        buffer.extend_from_slice(&chunk);
        while let Some((event, rest)) = split_event(&buffer) {
            let data = event_data(&event);
            buffer = rest;
            if let Ok(message) = serde_json::from_str::<Value>(&data) {
                if is_response(&message) && message["id"].as_u64() == Some(id) {
                    return Ok(message);
                }
            }
        }
    }
    bail!("MCP 事件流在返回结果前结束")
}

/// Splits off the first complete SSE event (blank-line terminated).
fn split_event(buffer: &[u8]) -> Option<(String, Vec<u8>)> {
    let text = std::str::from_utf8(buffer).ok().or_else(|| {
        // A chunk may end inside a UTF-8 sequence; only scan the valid prefix.
        std::str::from_utf8(&buffer[..buffer.len().saturating_sub(3)]).ok()
    })?;
    let normalized_end = ["\r\n\r\n", "\n\n", "\r\r"]
        .iter()
        .filter_map(|sep| text.find(sep).map(|i| (i, sep.len())))
        .min()?;
    let (end, len) = normalized_end;
    Some((text[..end].to_owned(), buffer[end + len..].to_vec()))
}

fn event_data(event: &str) -> String {
    event
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| data.strip_prefix(' ').unwrap_or(data))
        .collect::<Vec<_>>()
        .join("\n")
}

/// RFC 9110 header-safe values pass through; anything else uses the MCP Base64 sentinel.
pub(crate) fn header_value(value: &str) -> String {
    let already_encoded = value.starts_with("=?base64?") && value.ends_with("?=");
    let safe = !value.is_empty()
        && value
            .bytes()
            .all(|b| b == b' ' || b == b'\t' || (0x21..=0x7e).contains(&b))
        && !value.starts_with([' ', '\t'])
        && !value.ends_with([' ', '\t'])
        && !already_encoded;
    if safe {
        value.into()
    } else {
        format!("=?base64?{}?=", base64(value.as_bytes()))
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_values_follow_the_base64_sentinel_rules() {
        assert_eq!(header_value("us-west1"), "us-west1");
        assert_eq!(
            header_value("Hello, 世界"),
            "=?base64?SGVsbG8sIOS4lueVjA==?="
        );
        assert_eq!(header_value(" padded "), "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(header_value("line1\nline2"), "=?base64?bGluZTEKbGluZTI=?=");
        assert_eq!(
            header_value("=?base64?literal?="),
            "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?="
        );
    }

    #[test]
    fn splits_sse_events_with_any_line_ending() {
        let (event, rest) =
            split_event(b"event: message\r\ndata: {\"a\":1}\r\n\r\ndata: x").unwrap();
        assert_eq!(event_data(&event), "{\"a\":1}");
        assert_eq!(rest, b"data: x");
        assert!(split_event(b"data: partial").is_none());
        let (event, _) = split_event(b": keep-alive\n\ndata: 1\n\n").unwrap();
        assert_eq!(event_data(&event), "");
        let (event, _) = split_event(b"data: a\ndata: b\n\n").unwrap();
        assert_eq!(event_data(&event), "a\nb");
    }
}
