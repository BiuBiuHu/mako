//! MCP server configuration: user TOML (`[mcp_servers.NAME]`) and project
//! `.mcp.json` / `.mako/mcp.json` in the format other agents already use.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_SERVERS: usize = 16;
pub const DEFAULT_STARTUP_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 120;
/// Checked in this order; a later file never replaces a server of an earlier one.
pub const PROJECT_FILES: &[&str] = &[".mako/mcp.json", ".mcp.json"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// `stdio` or `http` (`streamable-http` accepted). Inferred from command/url.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Working directory relative to the workspace; defaults to the workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "enabled", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(
        default,
        alias = "startupTimeoutSecs",
        skip_serializing_if = "Option::is_none"
    )]
    pub startup_timeout_secs: Option<u64>,
    #[serde(
        default,
        alias = "toolTimeoutSecs",
        skip_serializing_if = "Option::is_none"
    )]
    pub tool_timeout_secs: Option<u64>,
    /// Original MCP tool names that are never offered to the model.
    #[serde(
        default,
        alias = "disabledTools",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub disabled_tools: Vec<String>,
}

impl Default for ServerConfig {
    /// Same defaults as an empty TOML/JSON entry: enabled, no transport yet.
    fn default() -> Self {
        Self {
            kind: None,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            url: None,
            headers: BTreeMap::new(),
            enabled: true,
            startup_timeout_secs: None,
            tool_timeout_secs: None,
            disabled_tools: Vec::new(),
        }
    }
}

fn enabled() -> bool {
    true
}
fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        cwd: PathBuf,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

impl ServerConfig {
    pub fn startup_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.startup_timeout_secs
                .unwrap_or(DEFAULT_STARTUP_TIMEOUT_SECS),
        )
    }
    pub fn tool_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.tool_timeout_secs.unwrap_or(DEFAULT_TOOL_TIMEOUT_SECS))
    }

    /// Static checks that need no environment; run when configuration loads.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("startup_timeout_secs", self.startup_timeout_secs),
            ("tool_timeout_secs", self.tool_timeout_secs),
        ] {
            if let Some(value) = value {
                ensure!((1..=3600).contains(&value), "{name} 应为 1..=3600");
            }
        }
        ensure!(self.args.len() <= 256, "args 最多 256 项");
        ensure!(
            self.env.len() <= 128 && self.headers.len() <= 64,
            "env/headers 数量过多"
        );
        match (self.kind.as_deref(), &self.command, &self.url) {
            (Some("stdio") | None, Some(command), None) => {
                ensure!(!command.trim().is_empty(), "command 不能为空");
                ensure!(self.headers.is_empty(), "stdio 服务器不使用 headers");
            }
            (Some("http" | "streamable-http" | "streamableHttp") | None, None, Some(_)) => {
                ensure!(
                    self.args.is_empty() && self.env.is_empty() && self.cwd.is_none(),
                    "http 服务器不使用 args/env/cwd"
                );
            }
            (Some("sse"), ..) => {
                bail!(
                    "旧版 HTTP+SSE 传输已被 MCP 规范弃用，请改用服务器的 Streamable HTTP 地址（type = \"http\"）"
                )
            }
            (Some(kind), ..)
                if !matches!(
                    kind,
                    "stdio" | "http" | "streamable-http" | "streamableHttp"
                ) =>
            {
                bail!("不支持的 type：{kind}；支持 stdio 或 http")
            }
            _ => bail!("需要且只能配置 command（stdio）或 url（http）之一"),
        }
        Ok(())
    }

    /// Expand `${VAR}` / `${VAR:-default}` and resolve paths. Done at connect time so
    /// secrets stay in the environment rather than in configuration files.
    pub fn resolve(&self, root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<Transport> {
        self.validate()?;
        let expand = |text: &str| expand(text, env);
        if let Some(url) = &self.url {
            let url = expand(url)?;
            validate_url(&url)?;
            let mut headers = BTreeMap::new();
            for (name, value) in &self.headers {
                let value = expand(value)?;
                ensure!(
                    reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok()
                        && reqwest::header::HeaderValue::from_str(&value).is_ok(),
                    "header {name} 无效"
                );
                headers.insert(name.clone(), value);
            }
            return Ok(Transport::Http { url, headers });
        }
        let command = expand(self.command.as_deref().unwrap_or_default())?;
        let args = self
            .args
            .iter()
            .map(|arg| expand(arg))
            .collect::<Result<_>>()?;
        let mut vars = BTreeMap::new();
        for (name, value) in &self.env {
            ensure!(
                !name.is_empty() && !name.contains(['=', '\0']),
                "环境变量名 {name:?} 无效"
            );
            vars.insert(name.clone(), expand(value)?);
        }
        let cwd = match &self.cwd {
            None => root.to_owned(),
            Some(cwd) => {
                let relative = Path::new(cwd);
                ensure!(
                    relative.components().all(|c| matches!(
                        c,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )),
                    "cwd 必须是工作区内的相对路径"
                );
                let path = root.join(relative);
                ensure!(path.is_dir(), "cwd 不存在：{cwd}");
                path
            }
        };
        Ok(Transport::Stdio {
            command,
            args,
            env: vars,
            cwd,
        })
    }

    /// One line for `/mcp` and trust prompts, without expanded secrets.
    pub fn summary(&self) -> String {
        match (&self.command, &self.url) {
            (Some(command), _) => {
                let mut text = command.clone();
                for arg in &self.args {
                    text.push(' ');
                    text.push_str(arg);
                }
                crate::tools::truncate(&text, 200)
            }
            (_, Some(url)) => url.clone(),
            _ => String::new(),
        }
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 32
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !name.contains("__"),
        "MCP 服务器名 {name:?} 应为 1..32 位字母、数字、- 或 _，且不含连续下划线"
    );
    Ok(())
}

pub(crate) fn validate_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).context("MCP url 无效")?;
    let loopback = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ensure!(
        parsed.scheme() == "https" || (parsed.scheme() == "http" && loopback),
        "MCP url 仅允许 HTTPS 或本机 HTTP"
    );
    ensure!(
        parsed.username().is_empty() && parsed.password().is_none() && parsed.fragment().is_none(),
        "MCP url 不能包含凭证或 fragment；令牌请放在 headers 中并用 ${{VAR}} 引用环境变量"
    );
    Ok(())
}

pub fn expand(text: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find('}').context("${...} 缺少右花括号")?;
        let inner = &after[..end];
        let (name, default) = match inner.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (inner, None),
        };
        ensure!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "环境变量引用 ${{{inner}}} 无效"
        );
        match env(name).filter(|v| !v.is_empty()) {
            Some(value) => out.push_str(&value),
            None => match default {
                Some(default) => out.push_str(default),
                None => bail!("环境变量 {name} 未设置"),
            },
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `.mcp.json` shape: `{"mcpServers": {NAME: {...}}}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectFile {
    #[serde(default)]
    mcp_servers: BTreeMap<String, ServerConfig>,
}

pub struct ProjectServers {
    pub servers: Vec<(String, PathBuf, ServerConfig)>,
    pub warnings: Vec<String>,
}

/// Read project MCP files. Reading never starts anything: project servers run
/// commands on the user's machine and need explicit trust first.
pub fn discover_project(root: &Path) -> ProjectServers {
    let mut result = ProjectServers {
        servers: Vec::new(),
        warnings: Vec::new(),
    };
    for file in PROJECT_FILES {
        let path = root.join(file);
        if !path.exists() {
            continue;
        }
        let parsed = crate::project::read_local(root, &path).and_then(|text| {
            serde_json::from_str::<ProjectFile>(&text).context("JSON 格式错误或含不支持的字段")
        });
        match parsed {
            Ok(parsed) => {
                for (name, config) in parsed.mcp_servers {
                    if let Err(error) = validate_name(&name).and_then(|_| config.validate()) {
                        result.warnings.push(format!("{file} · {name}: {error:#}"));
                    } else if result.servers.iter().any(|(n, ..)| *n == name) {
                        result.warnings.push(format!(
                            "{file} · {name}: 与更高优先级的同名服务器重复，已忽略"
                        ));
                    } else {
                        result.servers.push((name, PathBuf::from(file), config));
                    }
                }
            }
            Err(error) => result.warnings.push(format!("{file}: {error:#}")),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        (name == "TOKEN").then(|| "secret".into())
    }

    #[test]
    fn expands_variables_with_defaults_and_rejects_missing_ones() {
        assert_eq!(expand("Bearer ${TOKEN}", &env).unwrap(), "Bearer secret");
        assert_eq!(expand("${HOST:-localhost}:1", &env).unwrap(), "localhost:1");
        assert_eq!(expand("plain $TOKEN", &env).unwrap(), "plain $TOKEN");
        assert!(expand("${MISSING}", &env).is_err());
        assert!(expand("${TOKEN", &env).is_err());
        assert!(expand("${BAD-NAME}", &env).is_err());
    }

    #[test]
    fn validates_transport_shapes() {
        let stdio = ServerConfig {
            command: Some("npx".into()),
            enabled: true,
            ..Default::default()
        };
        stdio.validate().unwrap();
        let http = ServerConfig {
            url: Some("https://example.com/mcp".into()),
            enabled: true,
            ..Default::default()
        };
        http.validate().unwrap();
        let both = ServerConfig {
            url: http.url.clone(),
            ..stdio.clone()
        };
        assert!(both.validate().is_err());
        let sse = ServerConfig {
            kind: Some("sse".into()),
            ..http.clone()
        };
        assert!(format!("{:#}", sse.validate().unwrap_err()).contains("Streamable HTTP"));
        let insecure = ServerConfig {
            url: Some("http://example.com/mcp".into()),
            ..http.clone()
        };
        assert!(insecure.resolve(Path::new("."), &env).is_err());
        let local = ServerConfig {
            url: Some("http://127.0.0.1:8080/mcp".into()),
            headers: [("Authorization".into(), "Bearer ${TOKEN}".into())].into(),
            ..http
        };
        match local.resolve(Path::new("."), &env).unwrap() {
            Transport::Http { headers, .. } => {
                assert_eq!(headers["Authorization"], "Bearer secret")
            }
            other => panic!("{other:?}"),
        }
        let escape = ServerConfig {
            cwd: Some("../outside".into()),
            ..stdio
        };
        assert!(escape.resolve(Path::new("."), &env).is_err());
    }

    #[test]
    fn names_fit_tool_name_prefix() {
        validate_name("github").unwrap();
        validate_name("my-server_2").unwrap();
        for bad in ["", "a b", "a__b", "名字", &"x".repeat(33)] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn discovers_project_files_in_priority_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".mako")).unwrap();
        std::fs::write(
            dir.path().join(".mako/mcp.json"),
            r#"{"mcpServers":{"docs":{"command":"docs-mcp"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"docs":{"command":"other"},"web":{"type":"http","url":"https://example.com/mcp"},"bad":{"command":"x","url":"https://example.com"}}}"#,
        )
        .unwrap();
        let found = discover_project(dir.path());
        let names: Vec<_> = found.servers.iter().map(|(n, ..)| n.as_str()).collect();
        assert_eq!(names, ["docs", "web"]);
        assert_eq!(found.servers[0].2.command.as_deref(), Some("docs-mcp"));
        assert_eq!(found.warnings.len(), 2, "{:?}", found.warnings);
    }
}
