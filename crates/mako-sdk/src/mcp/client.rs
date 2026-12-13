//! Dual-era MCP client: prefers the stateless 2026-07-28 protocol and falls
//! back to the `initialize` handshake of 2025-11-25 and earlier servers.
use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::transport::Transport;

pub const MODERN_VERSION: &str = "2026-07-28";
pub const LEGACY_VERSION: &str = "2025-11-25";
const LEGACY_ACCEPTED: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Errors only a modern server returns: UnsupportedProtocolVersion,
/// HeaderMismatch and MissingRequiredClientCapability.
const MODERN_ERRORS: &[i64] = &[-32022, -32020, -32021];
/// How long a silent stdio server gets before it is treated as legacy.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PAGES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Era {
    Modern,
    Legacy,
}

pub(crate) enum Probe {
    Modern(Value),
    Legacy,
}

pub(crate) struct Client {
    pub transport: Arc<dyn Transport>,
    pub era: Era,
    pub version: String,
    pub server: String,
}

fn client_info() -> Value {
    json!({"name":"mako","version":env!("CARGO_PKG_VERSION")})
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
        "io.modelcontextprotocol/clientInfo": client_info(),
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

fn rpc_error(response: &Value) -> Option<(i64, String)> {
    let error = response.get("error")?;
    Some((
        error["code"].as_i64().unwrap_or(0),
        error["message"].as_str().unwrap_or("未知错误").to_owned(),
    ))
}

fn server_label(info: &Value) -> String {
    match (info["name"].as_str(), info["version"].as_str()) {
        (Some(name), Some(version)) => format!("{name} {version}"),
        (Some(name), None) => name.into(),
        _ => String::new(),
    }
}

/// `server/discover` with the modern version. Any non-modern error or silence
/// means a legacy server (the fallback must not depend on one error code).
pub(crate) async fn probe(transport: &dyn Transport, timeout: Duration) -> Result<Probe> {
    let request =
        json!({"jsonrpc":"2.0","method":"server/discover","params":{"_meta":modern_meta()}});
    let response = match tokio::time::timeout(timeout, transport.request(request, Vec::new())).await
    {
        Ok(Ok(response)) => response,
        Ok(Err(_)) | Err(_) => return Ok(Probe::Legacy),
    };
    match rpc_error(&response) {
        None => {
            let result = response["result"].clone();
            let versions: Vec<&str> = result["supportedVersions"]
                .as_array()
                .map(|v| v.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if versions.contains(&MODERN_VERSION) {
                Ok(Probe::Modern(result))
            } else if versions.is_empty() {
                // Not a DiscoverResult: some legacy servers answer unknown methods oddly.
                Ok(Probe::Legacy)
            } else {
                bail!(
                    "MCP 服务器只支持协议版本 {versions:?}，Mako 支持 {MODERN_VERSION} 及旧版握手协议"
                )
            }
        }
        Some((code, message)) if MODERN_ERRORS.contains(&code) => {
            let supported = &response["error"]["data"]["supported"];
            bail!(
                "MCP 服务器拒绝协议版本 {MODERN_VERSION}（{code} {message}），其支持：{supported}"
            )
        }
        Some(_) => Ok(Probe::Legacy),
    }
}

impl Client {
    pub(crate) fn modern(transport: Arc<dyn Transport>, discover: &Value) -> Self {
        Self {
            transport,
            era: Era::Modern,
            version: MODERN_VERSION.into(),
            server: server_label(&discover["_meta"]["io.modelcontextprotocol/serverInfo"]),
        }
    }

    pub(crate) async fn initialize(transport: Arc<dyn Transport>) -> Result<Self> {
        let request = json!({"jsonrpc":"2.0","method":"initialize","params":{
            "protocolVersion": LEGACY_VERSION,
            "capabilities": {},
            "clientInfo": client_info(),
        }});
        let response = transport.request(request, Vec::new()).await?;
        if let Some((code, message)) = rpc_error(&response) {
            bail!("MCP initialize 失败：{code} {message}");
        }
        let result = &response["result"];
        let version = result["protocolVersion"]
            .as_str()
            .context("initialize 结果缺少 protocolVersion")?
            .to_owned();
        if !LEGACY_ACCEPTED.contains(&version.as_str()) {
            bail!("MCP 服务器协商了不支持的协议版本 {version}");
        }
        transport.set_protocol(&version);
        transport
            .notify(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        Ok(Self {
            transport,
            era: Era::Legacy,
            version,
            server: server_label(&result["serverInfo"]),
        })
    }

    async fn call(
        &self,
        method: &str,
        mut params: Value,
        headers: Vec<(String, String)>,
    ) -> Result<Value> {
        if self.era == Era::Modern {
            params["_meta"] = modern_meta();
        }
        let response = self
            .transport
            .request(
                json!({"jsonrpc":"2.0","method":method,"params":params}),
                headers,
            )
            .await?;
        if let Some((code, message)) = rpc_error(&response) {
            bail!("MCP {method} 失败：{code} {message}");
        }
        let result = response["result"].clone();
        if result["resultType"] == "input_required" {
            bail!("MCP 服务器需要额外的交互输入（采样/征询），Mako 暂不支持");
        }
        Ok(result)
    }

    pub(crate) async fn list_tools(&self) -> Result<Vec<Value>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({"cursor":cursor}),
                None => json!({}),
            };
            let result = self.call("tools/list", params, Vec::new()).await?;
            tools.extend(result["tools"].as_array().cloned().unwrap_or_default());
            match result["nextCursor"].as_str() {
                Some(next) if !next.is_empty() => cursor = Some(next.into()),
                _ => return Ok(tools),
            }
        }
        Ok(tools)
    }

    pub(crate) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        headers: Vec<(String, String)>,
    ) -> Result<Value> {
        self.call(
            "tools/call",
            json!({"name":name,"arguments":arguments}),
            headers,
        )
        .await
    }
}
