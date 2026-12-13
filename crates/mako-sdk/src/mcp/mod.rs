//! Model Context Protocol client: external tools from user-configured servers.
//!
//! MCP tools are offered to the model as `mcp__SERVER__TOOL` functions next to
//! the workspace tools and need the `mcp` capability (host approval), because a
//! server can act outside the workspace.
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Map, Value, json};

mod client;
pub mod config;
mod transport;

pub use client::{Era, LEGACY_VERSION, MODERN_VERSION};
pub use config::ServerConfig;

use crate::tools::{
    FileChange, PermissionKind, Permissions, ToolExecutor, WorkspaceTools, truncate,
};
use client::{Client, Probe};
use transport::{Http, Stdio, Transport};

const MAX_TOOLS_PER_SERVER: usize = 128;
const MAX_SCHEMA_BYTES: usize = 32 * 1024;
const MAX_DESCRIPTION: usize = 2000;
const MAX_RESULT: usize = 32_000;
pub const TOOL_PREFIX: &str = "mcp__";
/// Environment lookup for `${VAR}` expansion; replaceable in tests.
pub type EnvLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "detail")]
pub enum Status {
    /// Project configuration found but not trusted yet; nothing was started.
    Untrusted,
    Disabled,
    Connecting,
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct ServerStatus {
    pub name: String,
    /// `config` for the user's TOML, otherwise the project file path.
    pub source: String,
    pub summary: String,
    pub status: Status,
    pub protocol: Option<String>,
    pub server: Option<String>,
    pub tools: Vec<String>,
    pub log: Vec<String>,
}

struct Tool {
    exposed: String,
    name: String,
    definition: Value,
    /// Streamable HTTP `x-mcp-header` parameters: property path and header name.
    headers: Vec<(Vec<String>, String)>,
}

/// Everything needed to run one exposed tool, copied out of the lock.
struct Target {
    server: String,
    client: Arc<Client>,
    tool: String,
    headers: Vec<(Vec<String>, String)>,
    config: ServerConfig,
}

struct Server {
    config: ServerConfig,
    source: Option<PathBuf>,
    status: Status,
    client: Option<Arc<Client>>,
    tools: Vec<Tool>,
    warnings: Vec<String>,
    /// Bumped on every (re)start so a stale connection attempt cannot win.
    generation: u64,
}

struct State {
    servers: BTreeMap<String, Server>,
    warnings: Vec<String>,
}

pub struct McpHub {
    trust_project_at_start: bool,
    root: PathBuf,
    state: Mutex<State>,
    connecting: tokio::sync::watch::Sender<usize>,
    env: EnvLookup,
}

impl McpHub {
    /// Starts every enabled user server in the background. Project servers start
    /// only with `trust_project`; otherwise they wait for [`McpHub::trust_project`].
    pub fn new(
        root: &Path,
        user: &BTreeMap<String, ServerConfig>,
        trust_project: bool,
    ) -> Arc<Self> {
        Self::with_env(
            root,
            user,
            trust_project,
            Box::new(|name| std::env::var(name).ok()),
        )
    }

    pub fn with_env(
        root: &Path,
        user: &BTreeMap<String, ServerConfig>,
        trust_project: bool,
        env: EnvLookup,
    ) -> Arc<Self> {
        let mut state = State {
            servers: BTreeMap::new(),
            warnings: Vec::new(),
        };
        for (name, config) in user {
            let status = match config::validate_name(name).and_then(|_| config.validate()) {
                Err(error) => Status::Failed(format!("{error:#}")),
                Ok(()) if !config.enabled => Status::Disabled,
                Ok(()) => Status::Connecting,
            };
            state
                .servers
                .insert(name.clone(), Server::new(config.clone(), None, status));
        }
        let project = config::discover_project(root);
        state.warnings.extend(project.warnings);
        for (name, file, config) in project.servers {
            if state.servers.contains_key(&name) {
                state.warnings.push(format!(
                    "{} · {name}: 与用户配置中的同名服务器冲突，使用用户配置",
                    file.display()
                ));
                continue;
            }
            let status = if !config.enabled {
                Status::Disabled
            } else if trust_project {
                Status::Connecting
            } else {
                Status::Untrusted
            };
            state
                .servers
                .insert(name, Server::new(config, Some(file), status));
        }
        let mut excess: Vec<String> = state
            .servers
            .keys()
            .skip(config::MAX_SERVERS)
            .cloned()
            .collect();
        for name in excess.drain(..) {
            state.servers.remove(&name);
            state.warnings.push(format!(
                "{name}: 超过 {} 个 MCP 服务器上限，已忽略",
                config::MAX_SERVERS
            ));
        }
        let start: Vec<String> = state
            .servers
            .iter()
            .filter(|(_, s)| s.status == Status::Connecting)
            .map(|(n, _)| n.clone())
            .collect();
        let hub = Arc::new(Self {
            trust_project_at_start: trust_project,
            root: root.to_owned(),
            state: Mutex::new(state),
            connecting: tokio::sync::watch::Sender::new(0),
            env,
        });
        for name in start {
            hub.start(&name);
        }
        hub
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn start(self: &Arc<Self>, name: &str) {
        let (config, generation) = {
            let mut state = self.state.lock().unwrap();
            let Some(server) = state.servers.get_mut(name) else {
                return;
            };
            server.generation += 1;
            server.status = Status::Connecting;
            server.client = None;
            server.tools.clear();
            server.warnings.clear();
            (server.config.clone(), server.generation)
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.finish(
                name,
                generation,
                Err(anyhow::anyhow!("没有异步运行时，无法启动")),
            );
            return;
        };
        self.connecting.send_modify(|n| *n += 1);
        let hub = self.clone();
        let name = name.to_owned();
        runtime.spawn(async move {
            let result = connect(&hub.root, &name, &config, &*hub.env).await;
            hub.finish(&name, generation, result);
            hub.connecting.send_modify(|n| *n = n.saturating_sub(1));
        });
    }

    fn finish(&self, name: &str, generation: u64, result: Result<Connected>) {
        let mut state = self.state.lock().unwrap();
        let Some(server) = state.servers.get_mut(name) else {
            return;
        };
        if server.generation != generation {
            if let Ok(connected) = result {
                spawn_close(connected.client);
            }
            return;
        }
        match result {
            Ok(connected) => {
                server.status = Status::Ready;
                server.client = Some(connected.client);
                server.tools = connected.tools;
                server.warnings = connected.warnings;
            }
            Err(error) => server.status = Status::Failed(truncate(&format!("{error:#}"), 1000)),
        }
    }

    /// Waits until no server is still connecting (each attempt is time-bounded).
    pub async fn ready(&self) {
        let mut receiver = self.connecting.subscribe();
        let _ = receiver.wait_for(|n| *n == 0).await;
    }

    /// Project servers awaiting trust: name, file and command/url summary.
    pub fn untrusted(&self) -> Vec<(String, PathBuf, String)> {
        let state = self.state.lock().unwrap();
        state
            .servers
            .iter()
            .filter(|(_, s)| s.status == Status::Untrusted)
            .map(|(n, s)| {
                (
                    n.clone(),
                    s.source.clone().unwrap_or_default(),
                    s.config.summary(),
                )
            })
            .collect()
    }

    /// Start the project servers for this session only. Returns their names.
    pub fn trust_project(self: &Arc<Self>) -> Vec<String> {
        let names: Vec<String> = self.untrusted().into_iter().map(|(n, ..)| n).collect();
        for name in &names {
            self.start(name);
        }
        names
    }

    /// Drop interactive project trust on a conversation change. User servers
    /// and explicit host grants (--trust-project-mcp) outlive a conversation.
    pub fn reset_session_trust(&self) {
        if self.trust_project_at_start {
            return;
        }
        let mut state = self.state.lock().unwrap();
        for server in state.servers.values_mut() {
            if server.source.is_none()
                || matches!(server.status, Status::Disabled | Status::Untrusted)
            {
                continue;
            }
            // Ignore even a handshake that completes after the session changes.
            server.generation += 1;
            server.status = Status::Untrusted;
            server.tools.clear();
            server.warnings.clear();
            if let Some(client) = server.client.take() {
                spawn_close(client);
            }
        }
    }

    /// Reconnect one server, or all trusted and enabled ones.
    pub fn restart(self: &Arc<Self>, name: Option<&str>) -> Result<Vec<String>> {
        let names: Vec<String> = {
            let state = self.state.lock().unwrap();
            match name {
                Some(name) => {
                    let server = state
                        .servers
                        .get(name)
                        .with_context(|| format!("没有名为 {name} 的 MCP 服务器"))?;
                    ensure!(
                        !matches!(server.status, Status::Untrusted | Status::Disabled),
                        "{name} 未信任或已禁用，不能重启"
                    );
                    vec![name.to_owned()]
                }
                None => state
                    .servers
                    .iter()
                    .filter(|(_, s)| !matches!(s.status, Status::Untrusted | Status::Disabled))
                    .map(|(n, _)| n.clone())
                    .collect(),
            }
        };
        for name in &names {
            let old = self
                .state
                .lock()
                .unwrap()
                .servers
                .get_mut(name)
                .and_then(|s| s.client.take());
            if let Some(client) = old {
                spawn_close(client);
            }
            self.start(name);
        }
        Ok(names)
    }

    pub fn status(&self) -> (Vec<ServerStatus>, Vec<String>) {
        let state = self.state.lock().unwrap();
        let mut warnings = state.warnings.clone();
        let servers = state
            .servers
            .iter()
            .map(|(name, s)| {
                warnings.extend(s.warnings.iter().map(|w| format!("{name}: {w}")));
                ServerStatus {
                    name: name.clone(),
                    source: s
                        .source
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "config".into()),
                    summary: s.config.summary(),
                    status: s.status.clone(),
                    protocol: s.client.as_ref().map(|c| c.version.clone()),
                    server: s
                        .client
                        .as_ref()
                        .map(|c| c.server.clone())
                        .filter(|s| !s.is_empty()),
                    tools: s.tools.iter().map(|t| t.exposed.clone()).collect(),
                    log: s
                        .client
                        .as_ref()
                        .map(|c| c.transport.log_tail())
                        .unwrap_or_default(),
                }
            })
            .collect();
        (servers, warnings)
    }

    pub fn definitions(&self) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        state
            .servers
            .values()
            .filter(|s| s.status == Status::Ready)
            .flat_map(|s| s.tools.iter().map(|t| t.definition.clone()))
            .collect()
    }

    pub fn contains(&self, exposed: &str) -> bool {
        exposed.starts_with(TOOL_PREFIX) && self.lookup(exposed).is_some()
    }

    fn lookup(&self, exposed: &str) -> Option<Target> {
        let state = self.state.lock().unwrap();
        state.servers.iter().find_map(|(name, s)| {
            let tool = s.tools.iter().find(|t| t.exposed == exposed)?;
            Some(Target {
                server: name.clone(),
                client: s.client.clone()?,
                tool: tool.name.clone(),
                headers: tool.headers.clone(),
                config: s.config.clone(),
            })
        })
    }

    pub async fn call(self: &Arc<Self>, exposed: &str, arguments: &str) -> Value {
        match self.call_inner(exposed, arguments).await {
            Ok(value) => value,
            Err(error) => json!({"ok":false,"error":truncate(&format!("{error:#}"), 2000)}),
        }
    }

    async fn call_inner(self: &Arc<Self>, exposed: &str, arguments: &str) -> Result<Value> {
        let arguments: Value = if arguments.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(arguments).context("工具参数不是合法 JSON")?
        };
        ensure!(arguments.is_object(), "MCP 工具参数必须是 JSON 对象");
        let Target {
            server: name,
            mut client,
            tool,
            headers: header_params,
            config,
        } = self
            .lookup(exposed)
            .context("MCP 工具不存在或服务器未就绪；用 /mcp 查看状态")?;
        if !client.transport.alive() {
            // Spec: restart a server that exited unexpectedly; the call is retried once.
            client = self.reconnect(&name).await?;
        }
        let headers = header_params
            .iter()
            .filter_map(|(path, header)| {
                let value = path.iter().try_fold(&arguments, |v, key| v.get(key))?;
                let text = match value {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                    _ => return None,
                };
                Some((
                    format!("Mcp-Param-{header}"),
                    transport::header_value(&text),
                ))
            })
            .collect();
        let result = tokio::time::timeout(
            config.tool_timeout(),
            client.call_tool(&tool, arguments, headers),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "MCP 工具超过 {} 秒未返回，已取消",
                config.tool_timeout().as_secs()
            )
        })??;
        Ok(render_result(&result))
    }

    async fn reconnect(self: &Arc<Self>, name: &str) -> Result<Arc<Client>> {
        let (config, generation) = {
            let mut state = self.state.lock().unwrap();
            let server = state.servers.get_mut(name).context("服务器已移除")?;
            server.generation += 1;
            (server.config.clone(), server.generation)
        };
        let result = connect(&self.root, name, &config, &*self.env).await;
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        self.finish(name, generation, result);
        if let Some(error) = error {
            bail!("MCP 服务器 {name} 已退出，重启失败：{error}");
        }
        self.state
            .lock()
            .unwrap()
            .servers
            .get(name)
            .and_then(|s| s.client.clone())
            .context("MCP 服务器重启后不可用")
    }

    pub async fn shutdown(&self) {
        let clients: Vec<Arc<Client>> = {
            let mut state = self.state.lock().unwrap();
            state
                .servers
                .values_mut()
                .filter_map(|s| {
                    s.generation += 1;
                    s.tools.clear();
                    s.client.take()
                })
                .collect()
        };
        for client in clients {
            client.transport.close().await;
        }
    }
}

impl Server {
    fn new(config: ServerConfig, source: Option<PathBuf>, status: Status) -> Self {
        Self {
            config,
            source,
            status,
            client: None,
            tools: Vec::new(),
            warnings: Vec::new(),
            generation: 0,
        }
    }
}

fn spawn_close(client: Arc<Client>) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move { client.transport.close().await });
    }
}

struct Connected {
    client: Arc<Client>,
    tools: Vec<Tool>,
    warnings: Vec<String>,
}

async fn connect(
    root: &Path,
    name: &str,
    config: &ServerConfig,
    env: &(dyn Fn(&str) -> Option<String> + Send + Sync),
) -> Result<Connected> {
    let resolved = config.resolve(root, env)?;
    let http = matches!(resolved, config::Transport::Http { .. });
    let spawn = || -> Result<Arc<dyn Transport>> {
        Ok(match &resolved {
            config::Transport::Stdio {
                command,
                args,
                env,
                cwd,
            } => Arc::new(Stdio::spawn(command, args, env, cwd)?),
            config::Transport::Http { url, headers } => Arc::new(Http::new(url, headers)?),
        })
    };
    let attempt = async {
        let transport = spawn()?;
        let probe_timeout = if http {
            config.startup_timeout()
        } else {
            client::PROBE_TIMEOUT.min(config.startup_timeout())
        };
        let client = match client::probe(&*transport, probe_timeout).await {
            Ok(Probe::Modern(discover)) => Client::modern(transport, &discover),
            Ok(Probe::Legacy) => {
                // A legacy server may have exited on the unknown request.
                let transport = if transport.alive() {
                    transport
                } else {
                    transport.close().await;
                    spawn()?
                };
                match Client::initialize(transport.clone()).await {
                    Ok(client) => client,
                    Err(error) => {
                        let log = transport.log_tail();
                        transport.close().await;
                        return Err(with_log(error, &log));
                    }
                }
            }
            Err(error) => {
                transport.close().await;
                return Err(error);
            }
        };
        let client = Arc::new(client);
        match client.list_tools().await {
            Ok(tools) => Ok((client, tools)),
            Err(error) => {
                client.transport.close().await;
                Err(error)
            }
        }
    };
    let (client, listed) = tokio::time::timeout(config.startup_timeout(), attempt)
        .await
        .map_err(|_| anyhow::anyhow!("{} 秒内未完成连接", config.startup_timeout().as_secs()))??;
    let (tools, warnings) = convert_tools(name, &listed, config, http);
    Ok(Connected {
        client,
        tools,
        warnings,
    })
}

fn with_log(error: anyhow::Error, log: &[String]) -> anyhow::Error {
    match log.last() {
        Some(line) => error.context(format!("服务器输出：{line}")),
        None => error,
    }
}

/// Function names must match `^[a-zA-Z0-9_-]{1,64}$` for OpenAI-compatible APIs.
pub fn exposed_name(server: &str, tool: &str) -> String {
    let clean: String = tool
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let full = format!("{TOOL_PREFIX}{server}__{clean}");
    if full.len() <= 64 && clean == tool {
        return full;
    }
    // Renamed or shortened names get a hash so different originals stay distinct.
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tool.hash(&mut hasher);
    let suffix = format!("_{:06x}", hasher.finish() & 0xff_ffff);
    let mut base = full;
    base.truncate(64 - suffix.len());
    base + &suffix
}

fn convert_tools(
    server: &str,
    listed: &[Value],
    config: &ServerConfig,
    http: bool,
) -> (Vec<Tool>, Vec<String>) {
    let mut tools = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for raw in listed {
        let Some(name) = raw["name"].as_str().filter(|n| !n.is_empty()) else {
            warnings.push("忽略缺少 name 的工具".into());
            continue;
        };
        if config.disabled_tools.iter().any(|d| d == name) {
            continue;
        }
        if tools.len() >= MAX_TOOLS_PER_SERVER {
            warnings.push(format!("工具超过 {MAX_TOOLS_PER_SERVER} 个，其余已忽略"));
            break;
        }
        let exposed = exposed_name(server, name);
        if !seen.insert(exposed.clone()) {
            warnings.push(format!("{name}: 规范化后的工具名重复，已忽略"));
            continue;
        }
        let mut schema = match raw.get("inputSchema") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        schema.remove("$schema");
        schema.insert("type".into(), json!("object"));
        schema.entry("properties").or_insert_with(|| json!({}));
        let schema = Value::Object(schema);
        if serde_json::to_vec(&schema).map_or(true, |b| b.len() > MAX_SCHEMA_BYTES) {
            warnings.push(format!("{name}: 参数 schema 超过 32 KiB，已忽略"));
            continue;
        }
        let headers = if http {
            match header_params(&schema) {
                Ok(headers) => headers,
                Err(error) => {
                    warnings.push(format!("{name}: {error:#}，已忽略此工具"));
                    continue;
                }
            }
        } else {
            Vec::new()
        };
        let title = raw["title"]
            .as_str()
            .or(raw["annotations"]["title"].as_str())
            .filter(|t| *t != name);
        let mut description = format!("[MCP {server}] ");
        if let Some(title) = title {
            description.push_str(title);
            description.push_str(". ");
        }
        description.push_str(raw["description"].as_str().unwrap_or(""));
        let description = truncate(description.trim_end(), MAX_DESCRIPTION);
        tools.push(Tool {
            definition: json!({"type":"function","function":{"name":exposed,"description":description,"parameters":schema}}),
            exposed,
            name: name.to_owned(),
            headers,
        });
    }
    (tools, warnings)
}

/// `x-mcp-header` annotations, validated per the Streamable HTTP rules. Any
/// invalid annotation rejects the whole tool.
fn header_params(schema: &Value) -> Result<Vec<(Vec<String>, String)>> {
    fn count(value: &Value) -> usize {
        match value {
            Value::Object(map) => {
                map.contains_key("x-mcp-header") as usize + map.values().map(count).sum::<usize>()
            }
            Value::Array(items) => items.iter().map(count).sum(),
            _ => 0,
        }
    }
    fn walk(
        schema: &Value,
        path: &mut Vec<String>,
        out: &mut Vec<(Vec<String>, String)>,
    ) -> Result<()> {
        let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
            return Ok(());
        };
        for (key, property) in properties {
            path.push(key.clone());
            if let Some(header) = property.get("x-mcp-header") {
                let header = header.as_str().context("x-mcp-header 必须是字符串")?;
                ensure!(
                    !header.is_empty()
                        && header
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)),
                    "x-mcp-header {header:?} 不是合法的 HTTP 头名"
                );
                ensure!(
                    matches!(
                        property["type"].as_str(),
                        Some("string" | "integer" | "boolean")
                    ),
                    "x-mcp-header 只能用于 string/integer/boolean 参数"
                );
                ensure!(
                    !out.iter().any(|(_, h)| h.eq_ignore_ascii_case(header)),
                    "x-mcp-header {header} 重复"
                );
                out.push((path.clone(), header.to_owned()));
            }
            walk(property, path, out)?;
            path.pop();
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(schema, &mut Vec::new(), &mut out)?;
    ensure!(
        out.len() == count(schema),
        "x-mcp-header 只能标注在从根经 properties 可达的参数上"
    );
    Ok(out)
}

/// MCP content blocks to the text the model sees, in the workspace tools' shape.
pub fn render_result(result: &Value) -> Value {
    let mut parts = Vec::new();
    for item in result["content"].as_array().into_iter().flatten() {
        let kind = item["type"].as_str().unwrap_or("");
        match kind {
            "text" => parts.push(item["text"].as_str().unwrap_or("").to_owned()),
            "image" | "audio" => parts.push(format!(
                "[{kind} {}，约 {} 字节；Mako 暂不把图片/音频交给模型]",
                item["mimeType"].as_str().unwrap_or("?"),
                item["data"].as_str().map_or(0, |d| d.len() * 3 / 4)
            )),
            "resource_link" => parts.push(format!(
                "[资源链接] {} {}",
                item["name"].as_str().unwrap_or(""),
                item["uri"].as_str().unwrap_or("")
            )),
            "resource" => {
                let resource = &item["resource"];
                match resource["text"].as_str() {
                    Some(text) => parts.push(text.to_owned()),
                    None => parts.push(format!(
                        "[二进制资源 {}]",
                        resource["uri"].as_str().unwrap_or("")
                    )),
                }
            }
            other => parts.push(format!("[不支持的内容类型 {other}]")),
        }
    }
    if parts.is_empty() {
        if let Some(structured) = result.get("structuredContent").filter(|v| !v.is_null()) {
            parts.push(structured.to_string());
        }
    }
    let text = truncate(&parts.join("\n"), MAX_RESULT);
    if result["isError"] == true {
        json!({"ok":false,"error":if text.is_empty() { "MCP 工具返回错误".into() } else { text }})
    } else {
        json!({"ok":true,"result":text})
    }
}

/// Workspace tools plus MCP tools. MCP calls need the `mcp` capability.
pub struct McpTools {
    workspace: WorkspaceTools,
    hub: Arc<McpHub>,
}

impl McpTools {
    pub fn new(workspace: WorkspaceTools, hub: Arc<McpHub>) -> Self {
        Self { workspace, hub }
    }
}

#[async_trait]
impl ToolExecutor for McpTools {
    fn root(&self) -> &Path {
        self.workspace.root()
    }
    fn permissions(&self) -> Permissions {
        self.workspace.permissions
    }
    fn definitions(&self) -> Vec<Value> {
        let mut tools = self.workspace.definitions();
        if self.workspace.permissions.mcp {
            tools.extend(self.hub.definitions());
        }
        tools
    }
    fn approval_definitions(&self) -> Vec<Value> {
        let mut tools = ToolExecutor::approval_definitions(&self.workspace);
        tools.extend(self.hub.definitions());
        tools
    }
    fn required_permission(&self, name: &str) -> Option<PermissionKind> {
        if name.starts_with(TOOL_PREFIX) {
            Some(PermissionKind::Mcp)
        } else {
            ToolExecutor::required_permission(&self.workspace, name)
        }
    }
    async fn execute(&self, name: &str, arguments: &str) -> Value {
        if name.starts_with(TOOL_PREFIX) {
            if !self.workspace.permissions.mcp {
                return json!({"ok":false,"error":"未授权 MCP 工具；非交互模式请用 --allow-mcp 启动"});
            }
            return self.hub.call(name, arguments).await;
        }
        self.workspace.execute(name, arguments).await
    }
    fn prepare_change(&self, name: &str, arguments: &str) -> Result<Option<FileChange>> {
        if name.starts_with(TOOL_PREFIX) {
            return Ok(None);
        }
        ToolExecutor::prepare_change(&self.workspace, name, arguments)
    }
    async fn execute_approved(&self, name: &str, arguments: &str) -> Value {
        if name.starts_with(TOOL_PREFIX) {
            return self.hub.call(name, arguments).await;
        }
        ToolExecutor::execute_approved(&self.workspace, name, arguments).await
    }
    async fn prepare(&self) {
        self.hub.ready().await;
    }
    fn mcp(&self) -> Option<Arc<McpHub>> {
        Some(self.hub.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposed_names_are_valid_function_names_and_stay_distinct() {
        assert_eq!(
            exposed_name("github", "create_issue"),
            "mcp__github__create_issue"
        );
        let dotted = exposed_name("fs", "read.file");
        let slashed = exposed_name("fs", "read/file");
        assert_ne!(dotted, slashed);
        let long = exposed_name("server", &"x".repeat(100));
        for name in [&dotted, &slashed, &long] {
            assert!(name.len() <= 64, "{name}");
            assert!(
                name.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            );
            assert!(name.starts_with("mcp__"));
        }
    }

    #[test]
    fn renders_content_blocks_and_errors() {
        let ok = render_result(&json!({"content":[
            {"type":"text","text":"hello"},
            {"type":"image","mimeType":"image/png","data":"AAAA"},
            {"type":"resource","resource":{"uri":"file:///a","text":"inner"}},
            {"type":"resource_link","uri":"file:///b","name":"b"}
        ]}));
        assert_eq!(ok["ok"], true);
        let text = ok["result"].as_str().unwrap();
        assert!(text.starts_with("hello\n[image image/png"));
        assert!(text.contains("inner") && text.contains("file:///b"));
        let structured = render_result(&json!({"content":[],"structuredContent":{"n":1}}));
        assert_eq!(structured["result"], "{\"n\":1}");
        let error =
            render_result(&json!({"isError":true,"content":[{"type":"text","text":"boom"}]}));
        assert_eq!(error, json!({"ok":false,"error":"boom"}));
    }

    #[test]
    fn converts_tools_with_filters_and_header_validation() {
        let listed = vec![
            json!({"name":"search","description":"Find","inputSchema":{"$schema":"x","type":"object","properties":{"region":{"type":"string","x-mcp-header":"Region"}}}}),
            json!({"name":"hidden","inputSchema":{"type":"object"}}),
            json!({"name":"bad","inputSchema":{"type":"object","properties":{"list":{"type":"array","items":{"type":"string","x-mcp-header":"Item"}}}}}),
            json!({"name":"noschema"}),
        ];
        let config = ServerConfig {
            disabled_tools: vec!["hidden".into()],
            ..Default::default()
        };
        let (tools, warnings) = convert_tools("web", &listed, &config, true);
        let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["search", "noschema"]);
        assert_eq!(
            tools[0].headers,
            vec![(vec!["region".to_owned()], "Region".to_owned())]
        );
        let function = &tools[0].definition["function"];
        assert_eq!(function["description"], "[MCP web] Find");
        assert!(function["parameters"].get("$schema").is_none());
        assert_eq!(
            tools[1].definition["function"]["parameters"],
            json!({"type":"object","properties":{}})
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        // stdio ignores x-mcp-header entirely.
        let (tools, _) = convert_tools("web", &listed, &config, false);
        assert_eq!(tools.len(), 3);
    }
}
