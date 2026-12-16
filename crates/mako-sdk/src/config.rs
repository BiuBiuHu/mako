use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Wire protocol spoken by a provider. See docs/custom-providers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// OpenAI Chat Completions: `POST {base_url}/chat/completions`.
    #[default]
    Openai,
    /// Anthropic Messages: `POST {base_url}/v1/messages`.
    Anthropic,
}

impl Protocol {
    fn is_default(&self) -> bool {
        *self == Self::Openai
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// Wire protocol. Unset: OpenAI-compatible Chat Completions.
    #[serde(default, skip_serializing_if = "Protocol::is_default")]
    pub protocol: Protocol,
    pub base_url: String,
    pub model: String,
    /// Additional model IDs shown by the interactive model picker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default = "default_streaming")]
    pub streaming: bool,
    pub api_key_env: String,
    #[serde(default)]
    pub extra_body: Map<String, Value>,
    /// Models that accept image input. Unset: the built-in list. `["*"]`: all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision_models: Option<Vec<String>>,
    /// Context window of `model` in tokens. Unset: the built-in table for
    /// official endpoints, then the global default. See docs/model-context-window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<usize>,
    /// Header that carries the API key. Unset: `Authorization: Bearer <key>`
    /// for OpenAI, `x-api-key: <key>` for Anthropic. `authorization` always
    /// uses the Bearer form; any other header receives the bare key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    /// Static, non-secret headers sent with every request (for example a
    /// gateway's app name). Keys never belong here: use `api_key_env`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub default_provider: String,
    pub max_steps: usize,
    pub timeout_secs: u64,
    /// Hard byte limit for one request, checked after compaction. Unset: scales
    /// with the token budget (at least `DEFAULT_MAX_CONTEXT_BYTES`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_bytes: Option<usize>,
    /// Global token budget override; the runtime compacts the conversation at 80%
    /// of the effective budget. Unset: each model's own context window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_context_tokens: Option<usize>,
    pub providers: BTreeMap<String, ProviderConfig>,
    /// MCP servers from the user's own configuration file; started automatically.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_servers: BTreeMap<String, crate::mcp::ServerConfig>,
    /// Built-in web_fetch / web_search (see docs/web-search).
    #[serde(skip_serializing_if = "is_default_web")]
    pub web: crate::web::WebConfig,
    /// Lifecycle hooks from the user's own file; always active (see docs/hooks).
    #[serde(skip_serializing_if = "crate::hooks::HookSettings::is_empty")]
    pub hooks: crate::hooks::HookSettings,
    /// Next-prompt suggestions in the TUI (grey text, Tab to accept). Off by
    /// default: each suggestion is one extra model request. `MAKO_PROMPT_SUGGESTIONS`
    /// overrides it; see docs/prompt-suggestion.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prompt_suggestions: bool,
}

fn is_default_web(web: &crate::web::WebConfig) -> bool {
    *web == crate::web::WebConfig::default()
}

/// Fallback budget for models whose context window is unknown (custom gateways,
/// unlisted model IDs). Conservative on purpose: too small only compacts early,
/// too large makes requests fail.
pub const DEFAULT_MAX_CONTEXT_TOKENS: usize = 128_000;

/// Byte limit floor when `max_context_bytes` is not configured.
pub const DEFAULT_MAX_CONTEXT_BYTES: usize = 2_000_000;

/// Smallest accepted token budget or context window.
pub const MIN_CONTEXT_TOKENS: usize = 4096;

const M: usize = 1_000_000;
// Official context windows verified on 2026-12-14 (same sources as the catalogs
// below). Only consulted for official endpoints: a gateway may serve the same ID
// with a smaller window. kimi-k3.1-pro-highspeed is omitted because its page
// gives no window; it falls back to the default.
const CONTEXT_WINDOWS: &[(&str, usize)] = &[
    ("qwen4-max", M),
    ("qwen3.8-max", M),
    ("qwen3.7-plus", M),
    ("qwen3.8-flash", M),
    ("qwen3.7-flash", M),
    ("deepseek-flash", M),
    ("deepseek-v4-pro", M),
    ("kimi-k3.1-pro", M),
    ("kimi-k3", M),
    ("MiniMax-M4", M),
    ("MiniMax-M3.1-Flash", M),
    ("MiniMax-M3", M),
    ("glm-5.4", M),
    ("glm-5.3", M),
    ("glm-5.3-flash", M),
    ("glm-5.3-flashx", M),
    ("glm-5.2", M),
    ("glm-4.7", 200_000),
];

// Official model catalogs verified on 2026-12-11. Only chat/tool-capable models
// are included; image, audio and embedding endpoints need different protocols.
// https://help.aliyun.com/zh/model-studio/models
const QWEN_MODELS: &[&str] = &[
    "qwen4-max",
    "qwen3.8-max",
    "qwen3.7-plus",
    "qwen3.8-flash",
    "qwen3.7-flash",
];
// Qwen Token Plan (subscription, keys start with sk-sp-): its own host and key,
// a multi-vendor text catalog. Image/video/audio IDs on the plan use other
// protocols and are left out; `auto` is the plan's own router.
// https://platform.qianwenai.com/docs/developer-guides/clients-and-developer-tools/qwen-code
pub const TOKEN_PLAN_HOST: &str = "token-plan.maas.qianwenaiapi.com";
// Models on DashScope endpoints that cannot turn thinking off: verified
// 2026-12-15 against Token Plan, `enable_thinking: false` returns HTTP 400
// "The value of the enable_thinking parameter is restricted to True."
const DASHSCOPE_ALWAYS_THINKING: &[&str] = &["glm-5.4", "glm-5.3"];
const TOKEN_PLAN_MODELS: &[&str] = &[
    "qwen4-max",
    "qwen3.8-max",
    "qwen3.8-flash",
    "qwen3.7-max",
    "qwen3.7-plus",
    "qwen3.6-flash",
    "deepseek-v4-pro",
    "deepseek-v4.1-flash",
    "glm-5.4",
    "glm-5.3",
    "glm-5.2",
    "auto",
];
// https://api-docs.deepseek.com/quick_start/pricing
const DEEPSEEK_MODELS: &[&str] = &["deepseek-flash", "deepseek-v4-pro"];
// https://platform.kimi.com/docs/models
const KIMI_MODELS: &[&str] = &["kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3"];
// https://platform.minimax.cn/docs/api-reference/text-openai-api
const MINIMAX_MODELS: &[&str] = &["MiniMax-M4", "MiniMax-M3.1-Flash", "MiniMax-M3"];
// https://docs.bigmodel.cn/cn/guide/start/model-overview
const GLM_MODELS: &[&str] = &[
    "glm-5.4",
    "glm-5.3",
    "glm-5.3-flash",
    "glm-5.3-flashx",
    "glm-5.2",
    "glm-4.7",
];

// Models documented as accepting image input. Others can be enabled with
// `vision_models` in the provider configuration.
// https://help.aliyun.com/zh/model-studio/vision
// https://api-docs.deepseek.com/quick_start/pricing (deepseek-flash: 图片输入)
const VISION_MODELS: &[&str] = &[
    "qwen4-max",
    "qwen3.7-plus",
    "qwen3.7-flash",
    "deepseek-flash",
];

/// Output limit sent by the built-in DeepSeek provider (DeepSeek's own default
/// for `reasoning_effort: "max"`). https://api-docs.deepseek.com/api/create-chat-completion
pub const DEEPSEEK_MAX_TOKENS: u32 = 131_072;

/// Most providers one configuration may define, built-in ones included.
pub const MAX_PROVIDERS: usize = 64;

/// Directory of the user's own configuration: `$MAKO_HOME`, else `~/.mako`.
/// Unlike workspace files this is trusted: only the user writes it.
pub fn user_config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MAKO_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    };
    home.filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".mako"))
}

/// `config.toml` in [`user_config_dir`], loaded when `--config` is not given.
pub fn user_config_path() -> Option<PathBuf> {
    user_config_dir().map(|dir| dir.join("config.toml"))
}

/// Provider names appear in the UI, workspace preferences and credential
/// store accounts (`name|endpoint`), so keep them short and printable.
fn validate_provider_name(name: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "provider 名称 {name:?} 无效：只能用 1..64 个字母、数字、-、_、."
    );
    Ok(())
}

/// Headers the HTTP client manages itself; configuration may not set them.
const RESERVED_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "accept-encoding",
];
/// Headers that carry credentials; only `auth_header` may set them.
const CREDENTIAL_HEADERS: &[&str] = &["authorization", "x-api-key", "api-key"];

fn valid_header_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn default_streaming() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        let providers = [
            ("qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen4-max", "DASHSCOPE_API_KEY"),
            ("qwen-token-plan", "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1", "qwen4-max", "QIANWEN_TOKEN_PLAN_API_KEY"),
            ("deepseek", "https://api.deepseek.com/v1", "deepseek-flash", "DEEPSEEK_API_KEY"),
            ("glm", "https://open.bigmodel.cn/api/paas/v4", "glm-5.4", "ZAI_API_KEY"),
            ("kimi", "https://api.moonshot.cn/v1", "kimi-k3.1-pro", "MOONSHOT_API_KEY"),
            ("minimax", "https://api.minimaxi.com/v1", "MiniMax-M4", "MINIMAX_API_KEY"),
        ].into_iter().map(|(name, url, model, key)| (name, url.to_owned(), model, key))
        // magpie's local gateway: its port comes from magpie's own settings and
        // its models from the gateway's catalog at start-up (see docs/magpie).
        .chain([(crate::magpie::PROVIDER, crate::magpie::local_base_url(), crate::magpie::PLACEHOLDER_MODEL, crate::magpie::KEY_ENV)])
        .map(|(name, url, model, key)| {
            let extra_body = match name {
                "qwen" | "qwen-token-plan" => json!({"enable_thinking": true, "preserve_thinking": true, "thinking_display": "summarized", "thinking_budget": 8192, "max_completion_tokens": 32768}).as_object().unwrap().clone(),
                // DeepSeek's default output limit with thinking on is 64K tokens,
                // reasoning included; writing a large file in one reply needs more.
                // The official maximum is 384K. See docs/model-output-limits.
                "deepseek" => json!({"max_tokens": DEEPSEEK_MAX_TOKENS}).as_object().unwrap().clone(),
                _ => Map::new(),
            };
            (name.into(), ProviderConfig { protocol: Protocol::Openai, streaming:true,base_url: url, model: model.into(), models: Vec::new(), api_key_env: key.into(), extra_body, vision_models: None, context_window: None, auth_header: None, headers: BTreeMap::new() })
        }).collect();
        Self {
            default_provider: "qwen".into(),
            max_steps: 100,
            timeout_secs: 180,
            max_context_bytes: None,
            max_context_tokens: None,
            providers,
            mcp_servers: BTreeMap::new(),
            web: crate::web::WebConfig::default(),
            hooks: Default::default(),
            prompt_suggestions: false,
        }
    }
}

impl Config {
    /// Whether next-prompt suggestions start on: `MAKO_PROMPT_SUGGESTIONS`
    /// (1/true/on or 0/false/off) wins over the `prompt_suggestions` setting.
    pub fn prompt_suggestions_enabled(&self) -> bool {
        parse_switch(std::env::var("MAKO_PROMPT_SUGGESTIONS").ok().as_deref())
            .unwrap_or(self.prompt_suggestions)
    }

    /// Load an explicit configuration file, or the built-in defaults when
    /// `path` is `None`. The file is merged over the defaults; see
    /// [`Config::from_toml`].
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("无法读取配置 {}", path.display()))?;
        Self::from_toml(&text).with_context(|| format!("配置 {} 无效", path.display()))
    }

    /// The configuration a command should use: `--config` when given, else
    /// the user configuration file when it exists, else the built-in
    /// defaults. Returns the file actually read, if any.
    pub fn resolve(explicit: Option<&Path>) -> Result<(Self, Option<PathBuf>)> {
        if let Some(path) = explicit {
            return Ok((Self::load(Some(path))?, Some(path.to_owned())));
        }
        match user_config_path() {
            Some(path) if path.is_file() => Ok((Self::load(Some(&path))?, Some(path))),
            _ => Ok((Self::default(), None)),
        }
    }

    /// Parse a configuration file and merge it over the built-in defaults.
    ///
    /// Top-level settings replace the defaults one by one. `[providers.<name>]`
    /// tables are merged per provider: a built-in name keeps every field the
    /// table does not set (so `model = "..."` alone is enough), a new name
    /// adds a custom provider and must set `base_url`, `model` and
    /// `api_key_env`. Built-in providers the file does not mention stay
    /// available. Field values are replaced, not deep-merged: an
    /// `extra_body` table replaces the built-in one as a whole.
    pub fn from_toml(text: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(text).context("TOML 配置格式错误")?;
        let overrides = match table.remove("providers") {
            None => toml::Table::new(),
            Some(toml::Value::Table(providers)) => providers,
            Some(_) => bail!("providers 必须是表，例如 [providers.my-gateway]"),
        };
        let mut config: Self = toml::Value::Table(table)
            .try_into()
            .context("TOML 配置格式错误")?;
        ensure!(
            overrides.len() <= MAX_PROVIDERS,
            "providers 最多 {MAX_PROVIDERS} 个"
        );
        for (name, value) in overrides {
            validate_provider_name(&name)?;
            let toml::Value::Table(fields) = value else {
                bail!("providers.{name} 必须是表");
            };
            let mut merged = match config.providers.get(&name) {
                Some(builtin) => toml::Table::try_from(builtin)?,
                None => toml::Table::new(),
            };
            merged.extend(fields);
            let provider: ProviderConfig = toml::Value::Table(merged)
                .try_into()
                .with_context(|| format!("providers.{name} 配置无效"))?;
            config.providers.insert(name, provider);
        }
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        crate::hooks::validate_user(&self.hooks)?;
        ensure!(
            (1..=1000).contains(&self.max_steps),
            "max_steps 应在 1..=1000 范围内"
        );
        ensure!(
            (1..=3600).contains(&self.timeout_secs),
            "timeout_secs 应在 1..=3600 范围内"
        );
        ensure!(
            self.max_context_bytes.is_none_or(|bytes| bytes >= 1024),
            "max_context_bytes 不能小于 1024"
        );
        ensure!(
            self.max_context_tokens
                .is_none_or(|tokens| tokens >= MIN_CONTEXT_TOKENS),
            "max_context_tokens 不能小于 4096"
        );
        ensure!(
            self.providers.contains_key(&self.default_provider),
            "默认 provider 不存在"
        );
        ensure!(
            self.providers.len() <= MAX_PROVIDERS,
            "providers 最多 {MAX_PROVIDERS} 个"
        );
        for (name, p) in &self.providers {
            validate_provider_name(name)?;
            p.validate()
                .with_context(|| format!("providers.{name} 配置无效"))?;
        }
        ensure!(
            self.mcp_servers.len() <= crate::mcp::config::MAX_SERVERS,
            "mcp_servers 最多 {} 个",
            crate::mcp::config::MAX_SERVERS
        );
        for (name, server) in &self.mcp_servers {
            crate::mcp::config::validate_name(name)?;
            server
                .validate()
                .with_context(|| format!("mcp_servers.{name} 配置无效"))?;
        }
        self.web.validate()?;
        Ok(())
    }

    pub fn select(&self, name: &str) -> Result<ProviderConfig> {
        self.providers
            .get(name)
            .cloned()
            .with_context(|| format!("未知 provider: {name}；使用 providers 查看可用项"))
    }
}

impl ProviderConfig {
    pub(crate) fn official_model_choices(&self) -> &'static [&'static str] {
        let Ok(url) = reqwest::Url::parse(&self.base_url) else {
            return &[];
        };
        match url.host_str().unwrap_or_default() {
            "dashscope.aliyuncs.com" => QWEN_MODELS,
            host if host.ends_with(".cn-beijing.maas.aliyuncs.com") => QWEN_MODELS,
            TOKEN_PLAN_HOST => TOKEN_PLAN_MODELS,
            "api.deepseek.com" => DEEPSEEK_MODELS,
            "api.moonshot.cn" => KIMI_MODELS,
            "api.minimaxi.com" | "api.minimax.cn" => MINIMAX_MODELS,
            "open.bigmodel.cn" => GLM_MODELS,
            _ => &[],
        }
    }

    pub fn model_choices(&self) -> Vec<String> {
        let mut choices = self.models.clone();
        // Keep existing TOML configurations useful without imposing these IDs on
        // custom gateways or unrelated providers that reuse a built-in name.
        if choices.is_empty() {
            choices.extend(
                self.official_model_choices()
                    .iter()
                    .map(|model| (*model).to_owned()),
            );
        }
        choices.push(self.model.clone());
        let mut seen = std::collections::HashSet::new();
        choices.retain(|model| seen.insert(model.clone()));
        choices
    }

    /// Context window of the selected model in tokens: the provider's
    /// `context_window`, else the built-in table for official endpoints.
    /// `None` means unknown; the runtime then uses its default budget.
    pub fn context_window(&self) -> Option<usize> {
        self.context_window.or_else(|| {
            let catalog = self.official_model_choices();
            if catalog.is_empty() {
                return None;
            }
            // Token Plan resells other vendors' models; their windows there
            // are not documented, so only Qwen's own models use the table.
            if catalog == TOKEN_PLAN_MODELS && !self.model.starts_with("qwen") {
                return None;
            }
            CONTEXT_WINDOWS
                .iter()
                .find(|(model, _)| *model == self.model)
                .map(|(_, tokens)| *tokens)
        })
    }

    /// Whether the selected model accepts images; see docs/image-input.
    pub fn supports_images(&self) -> bool {
        if let Some(models) = &self.vision_models {
            return models.iter().any(|m| m == "*" || m == &self.model);
        }
        let model = self.model.to_ascii_lowercase();
        VISION_MODELS.contains(&model.as_str())
            || model.contains("-vl")
            || model.contains("vision")
            || model.contains("omni")
    }

    pub(crate) fn omit_thinking_display(&self) -> bool {
        // Summary/encrypted reasoning is currently a Qwen4-Max extension. Qwen3
        // models (and the other vendors' models Token Plan serves) support the
        // other thinking controls but not this parameter.
        self.dashscope() && !self.model.starts_with("qwen4")
    }

    /// Alibaba's DashScope-compatible endpoints (pay-as-you-go, workspace,
    /// Token Plan) all use `enable_thinking` for every model they serve.
    fn dashscope(&self) -> bool {
        let catalog = self.official_model_choices();
        catalog == QWEN_MODELS || catalog == TOKEN_PLAN_MODELS
    }

    fn host(&self) -> String {
        reqwest::Url::parse(&self.base_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Turn thinking off in a request body, using the switch the provider
    /// documents. Models that cannot turn it off get their lowest effort.
    /// Unknown providers are left unchanged unless the configuration itself
    /// enables thinking with a switch we know how to flip.
    /// Returns whether thinking was turned off. See docs/model-output-limits.
    pub(crate) fn disable_thinking(&self, body: &mut Map<String, Value>) -> bool {
        if self.protocol == Protocol::Anthropic {
            // Anthropic Messages: thinking is off unless the body enables it
            // (`{"type": "enabled"|"adaptive", ...}`); `disabled` turns it off.
            // https://docs.anthropic.com/en/docs/build-with-claude/extended-thinking
            let enabled = body
                .get("thinking")
                .and_then(|t| t.get("type"))
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "disabled");
            if enabled {
                body.insert("thinking".into(), json!({"type": "disabled"}));
            }
            return enabled;
        }
        let host = self.host();
        if self.dashscope() && DASHSCOPE_ALWAYS_THINKING.contains(&self.model.as_str()) {
            // These models reject `enable_thinking: false` with HTTP 400
            // ("restricted to True"); keep the configured thinking as is.
            return false;
        }
        if self.dashscope() || body.contains_key("enable_thinking") {
            // DashScope: https://help.aliyun.com/zh/model-studio/deep-thinking
            body.insert("enable_thinking".into(), json!(false));
            for key in ["thinking_budget", "preserve_thinking", "thinking_display"] {
                body.remove(key);
            }
            return true;
        }
        match host.as_str() {
            // https://api-docs.deepseek.com/guides/thinking_mode
            "api.deepseek.com" => {
                body.insert("thinking".into(), json!({"type": "disabled"}));
                body.remove("reasoning_effort");
                true
            }
            // Kimi K3 and MiniMax-M4 always think; reasoning_effort is the only
            // control. https://platform.kimi.ai/docs/guide/use-thinking-models
            "api.moonshot.cn" | "api.minimaxi.com" | "api.minimax.cn" => {
                body.insert("reasoning_effort".into(), json!("low"));
                body.remove("thinking");
                false
            }
            _ => {
                let enabled = body
                    .get("thinking")
                    .and_then(|t| t.get("type"))
                    .and_then(Value::as_str)
                    == Some("enabled");
                if enabled {
                    body.insert("thinking".into(), json!({"type": "disabled"}));
                }
                enabled
            }
        }
    }

    /// Set the output token limit with the key this configuration already
    /// uses (`max_completion_tokens` for Qwen/MiniMax-style configs), else
    /// the widely supported `max_tokens`.
    pub(crate) fn set_max_output_tokens(&self, body: &mut Map<String, Value>, tokens: u32) {
        if self.protocol == Protocol::Anthropic {
            // Anthropic only knows `max_tokens` (and requires it).
            body.remove("max_completion_tokens");
            body.insert("max_tokens".into(), json!(tokens));
            return;
        }
        let key = if body.contains_key("max_completion_tokens") {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body.insert(key.into(), json!(tokens));
    }

    pub fn validate(&self) -> Result<()> {
        let url = reqwest::Url::parse(&self.base_url).context("base_url 无效")?;
        let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && loopback),
            "base_url 仅允许 HTTPS 或本机 HTTP"
        );
        ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "base_url 不能包含凭证、query 或 fragment"
        );
        ensure!(!self.model.trim().is_empty(), "model 不能为空");
        ensure!(self.models.len() <= 100, "models 最多配置 100 个模型");
        ensure!(
            self.models.iter().all(|model| !model.is_empty()
                && model.len() <= 256
                && model.bytes().all(|b| (0x21..=0x7e).contains(&b))),
            "models 中的模型 ID 必须为 1..256 字节 ASCII，不能包含空格"
        );
        ensure!(!self.api_key_env.is_empty(), "api_key_env 不能为空");
        ensure!(
            self.context_window
                .is_none_or(|tokens| tokens >= MIN_CONTEXT_TOKENS),
            "context_window 不能小于 4096"
        );
        for key in ["model", "messages", "tools", "tool_choice", "stream", "n"] {
            if self.extra_body.contains_key(key) {
                bail!("extra_body 不能覆盖 {key}");
            }
        }
        if self.protocol == Protocol::Anthropic && self.extra_body.contains_key("system") {
            bail!("extra_body 不能覆盖 system");
        }
        if let Some(header) = &self.auth_header {
            let lower = header.to_ascii_lowercase();
            ensure!(
                valid_header_name(header) && !RESERVED_HEADERS.contains(&lower.as_str()),
                "auth_header {header:?} 不是可用的 HTTP 头名称"
            );
        }
        ensure!(self.headers.len() <= 32, "headers 最多 32 个");
        let auth = self.auth_header_name();
        for (name, value) in &self.headers {
            let lower = name.to_ascii_lowercase();
            ensure!(valid_header_name(name), "headers 中的名称 {name:?} 无效");
            ensure!(
                !RESERVED_HEADERS.contains(&lower.as_str()),
                "headers 不能设置 {name}（由 HTTP 客户端管理）"
            );
            ensure!(
                !CREDENTIAL_HEADERS.contains(&lower.as_str()) && lower != auth,
                "headers 不能设置 {name}：Key 只能来自 api_key_env 或系统凭证库，用 auth_header 指定放在哪个头"
            );
            ensure!(
                value.len() <= 1024 && value.bytes().all(|b| (0x20..=0x7e).contains(&b)),
                "headers.{name} 的值必须是不超过 1024 字节的可打印 ASCII"
            );
        }
        Ok(())
    }

    /// Lower-case name of the header that carries the API key.
    pub fn auth_header_name(&self) -> String {
        match (&self.auth_header, self.protocol) {
            (Some(header), _) => header.to_ascii_lowercase(),
            (None, Protocol::Openai) => "authorization".into(),
            (None, Protocol::Anthropic) => "x-api-key".into(),
        }
    }

    /// Full request URL for this provider's protocol. Anthropic follows the
    /// official SDKs (`base_url` without `/v1`), but a `base_url` that already
    /// ends in `/v1` is accepted too.
    pub fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        match self.protocol {
            Protocol::Openai => format!("{base}/chat/completions"),
            Protocol::Anthropic if base.ends_with("/v1") => format!("{base}/messages"),
            Protocol::Anthropic => format!("{base}/v1/messages"),
        }
    }
}

/// `1/true/on/yes` → on, `0/false/off/no` → off, anything else → unset.
fn parse_switch(value: Option<&str>) -> Option<bool> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod context_budget_tests {
    use super::*;

    #[test]
    fn prompt_suggestion_switch_parses_env_values() {
        assert_eq!(parse_switch(Some("1")), Some(true));
        assert_eq!(parse_switch(Some(" ON ")), Some(true));
        assert_eq!(parse_switch(Some("false")), Some(false));
        assert_eq!(parse_switch(Some("maybe")), None);
        assert_eq!(parse_switch(None), None);
        let config: Config = toml::from_str("prompt_suggestions = true").unwrap();
        assert!(config.prompt_suggestions);
        assert!(!Config::default().prompt_suggestions);
    }

    #[test]
    fn all_official_catalogs_have_current_defaults_and_allow_custom_overrides() {
        let config = Config::default();
        config.validate().unwrap();
        for (name, default) in [
            ("qwen", "qwen4-max"),
            ("qwen-token-plan", "qwen4-max"),
            ("deepseek", "deepseek-flash"),
            ("glm", "glm-5.4"),
            ("kimi", "kimi-k3.1-pro"),
            ("minimax", "MiniMax-M4"),
        ] {
            let mut provider = config.select(name).unwrap();
            let choices = provider.model_choices();
            assert!(choices.len() >= 2, "{name}");
            assert_eq!(choices[0], default, "{name}");
            assert_eq!(choices.iter().filter(|m| *m == default).count(), 1);
            provider.models = vec!["private-model".into()];
            assert_eq!(provider.model_choices(), ["private-model", default]);
            provider.models.clear();
            provider.base_url = format!("https://{name}.example.com/v1");
            assert_eq!(provider.model_choices(), [default]);
        }
        assert!(
            !config.providers["kimi"]
                .model_choices()
                .contains(&"kimi-k2.5".into())
        );
        let mut qwen = config.select("qwen").unwrap();
        qwen.base_url = "https://workspace.cn-beijing.maas.aliyuncs.com/compatible-mode/v1".into();
        assert!(qwen.model_choices().contains(&"qwen3.8-flash".into()));
        qwen.base_url = "https://dashscope.aliyuncs.com.example.org/v1".into();
        assert_eq!(qwen.model_choices(), ["qwen4-max"]);
    }

    #[test]
    fn model_choices_support_official_updates_old_configs_and_custom_gateways() {
        let config = Config::default();
        let mut glm = config.select("glm").unwrap();
        assert_eq!(glm.model, "glm-5.4");
        assert_eq!(glm.model_choices()[0], "glm-5.4");
        assert!(glm.model_choices().contains(&"glm-5.3-flashx".into()));
        // Older user configs keep their selected model and gain the updated list.
        glm.model = "glm-4.7".into();
        assert_eq!(
            glm.model_choices()
                .iter()
                .filter(|m| *m == "glm-4.7")
                .count(),
            1
        );
        assert_eq!(glm.model_choices()[0], "glm-5.4");
        glm.base_url = "http://127.0.0.1:1234/v1".into();
        assert_eq!(glm.model_choices(), ["glm-4.7"]);
        glm.models = vec!["custom-new".into(), "custom-new".into(), "glm-4.7".into()];
        assert_eq!(glm.model_choices(), ["custom-new", "glm-4.7"]);
        glm.validate().unwrap();
        glm.models.push("bad model id".into());
        assert!(glm.validate().is_err());
    }

    #[test]
    fn example_config_keeps_model_choices_when_serialized() {
        let text = include_str!("../../../examples/mako.example.toml");
        let config: Config = toml::from_str(text).unwrap();
        config.validate().unwrap();
        let saved = toml::to_string(&config).unwrap();
        let loaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(
            loaded.providers["glm"].models,
            config.providers["glm"].models
        );
        assert!(
            loaded.providers["glm"]
                .model_choices()
                .contains(&"glm-5.4".into())
        );
    }

    #[test]
    fn mcp_servers_load_from_toml_and_are_validated() {
        let config: Config = toml::from_str(
            r#"
            [mcp_servers.fs]
            command = "mcp-fs"
            args = ["--root", "."]
            env = { LOG = "1" }
            tool_timeout_secs = 30

            [mcp_servers.web]
            url = "https://example.com/mcp"
            headers = { Authorization = "Bearer ${WEB_TOKEN}" }
            enabled = false
            "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.mcp_servers["fs"].args, ["--root", "."]);
        assert!(!config.mcp_servers["web"].enabled);
        let saved: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(saved.mcp_servers, config.mcp_servers);
        let bad: Config =
            toml::from_str("[mcp_servers.x]\ncommand = \"a\"\nurl = \"https://e.com\"").unwrap();
        assert!(bad.validate().is_err());
        assert!(toml::from_str::<Config>("[mcp_servers.x]\ncommand = \"a\"\ntypo = 1").is_err());
    }

    #[test]
    fn max_context_tokens_defaults_and_is_validated() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.max_context_tokens, None);
        assert!(
            !toml::to_string(&config)
                .unwrap()
                .contains("max_context_tokens")
        );
        let config: Config = toml::from_str("max_context_tokens = 262144").unwrap();
        assert_eq!(config.max_context_tokens, Some(262_144));
        let config: Config = toml::from_str("max_context_tokens = 100").unwrap();
        assert!(config.validate().is_err());
        let config: Config = toml::from_str("max_context_bytes = 4096").unwrap();
        assert_eq!(config.max_context_bytes, Some(4096));
        let config: Config = toml::from_str("max_context_bytes = 10").unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn context_window_comes_from_override_then_official_table() {
        let config = Config::default();
        let mut deepseek = config.select("deepseek").unwrap();
        assert_eq!(deepseek.context_window(), Some(1_000_000));
        deepseek.model = "deepseek-v4-pro".into();
        assert_eq!(deepseek.context_window(), Some(1_000_000));
        let mut glm = config.select("glm").unwrap();
        glm.model = "glm-4.7".into();
        assert_eq!(glm.context_window(), Some(200_000));
        // Unknown model on an official endpoint and a known model on a gateway.
        deepseek.model = "deepseek-next".into();
        assert_eq!(deepseek.context_window(), None);
        deepseek.model = "deepseek-flash".into();
        deepseek.base_url = "https://gateway.example.com/v1".into();
        assert_eq!(deepseek.context_window(), None);
        // An explicit provider setting wins everywhere.
        deepseek.context_window = Some(64_000);
        assert_eq!(deepseek.context_window(), Some(64_000));
        deepseek.context_window = Some(100);
        assert!(deepseek.validate().is_err());
        // Every catalog default has a known window (magpie's comes from the
        // gateway's catalog at start-up).
        for provider in config
            .providers
            .values()
            .filter(|p| !crate::magpie::is_gateway(p))
        {
            assert!(provider.context_window().is_some(), "{}", provider.model);
        }
    }

    #[test]
    fn deepseek_flash_accepts_images() {
        let config = Config::default();
        let mut deepseek = config.select("deepseek").unwrap();
        assert!(deepseek.supports_images());
        deepseek.model = "deepseek-v4-pro".into();
        assert!(!deepseek.supports_images());
    }

    #[test]
    fn thinking_is_turned_off_with_each_providers_own_switch() {
        let config = Config::default();
        let off = |name: &str, model: Option<&str>| {
            let mut provider = config.select(name).unwrap();
            if let Some(model) = model {
                provider.model = model.into();
            }
            let mut body = provider.extra_body.clone();
            let disabled = provider.disable_thinking(&mut body);
            provider.set_max_output_tokens(&mut body, 32_768);
            (disabled, Value::Object(body))
        };
        let (disabled, body) = off("deepseek", None);
        assert!(disabled);
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
        assert_eq!(body["max_tokens"], 32_768);

        let (disabled, body) = off("qwen", None);
        assert!(disabled);
        assert_eq!(body["enable_thinking"], false);
        assert!(body.get("thinking_budget").is_none() && body.get("preserve_thinking").is_none());
        assert_eq!(body["max_completion_tokens"], 32_768);
        assert!(body.get("max_tokens").is_none());

        // Always-thinking models get their lowest effort instead.
        for name in ["kimi", "minimax"] {
            let (disabled, body) = off(name, None);
            assert!(!disabled);
            assert_eq!(body["reasoning_effort"], "low");
            assert!(body.get("thinking").is_none());
        }
        // GLM-5.4 cannot turn thinking off; nothing is sent that it would reject.
        let (disabled, body) = off("glm", None);
        assert!(!disabled);
        assert!(body.get("thinking").is_none());

        // A custom gateway is changed only when its config enables thinking.
        let mut custom: ProviderConfig = toml::from_str(
            "base_url='https://gw.example/v1'\nmodel='m'\napi_key_env='K'\nextra_body={thinking={type='enabled'}}",
        )
        .unwrap();
        let mut body = custom.extra_body.clone();
        assert!(custom.disable_thinking(&mut body));
        assert_eq!(body["thinking"]["type"], "disabled");
        custom.extra_body.clear();
        let mut body = Map::new();
        assert!(!custom.disable_thinking(&mut body));
        assert!(body.is_empty());
    }

    #[test]
    fn token_plan_is_a_dashscope_endpoint_with_its_own_key_and_catalog() {
        let config = Config::default();
        let mut plan = config.select("qwen-token-plan").unwrap();
        assert_eq!(plan.api_key_env, "QIANWEN_TOKEN_PLAN_API_KEY");
        assert_eq!(plan.extra_body, config.providers["qwen"].extra_body);
        let choices = plan.model_choices();
        for model in ["qwen3.7-max", "deepseek-v4-pro", "glm-5.4", "auto"] {
            assert!(choices.contains(&model.into()), "{model}");
        }
        // Only text models: image/audio IDs on the plan need other protocols.
        assert!(
            !choices
                .iter()
                .any(|m| m.contains("image") || m.contains("audio"))
        );
        assert_eq!(plan.context_window(), Some(1_000_000));
        assert!(plan.supports_images());

        // DashScope's switch works for the plan's other vendors' models...
        plan.model = "deepseek-v4-pro".into();
        let mut body = plan.extra_body.clone();
        assert!(plan.disable_thinking(&mut body));
        assert_eq!(body["enable_thinking"], false);
        assert!(body.get("thinking").is_none());
        // ...except GLM-5.4/5.3, which reject `enable_thinking: false` (HTTP 400).
        plan.model = "glm-5.4".into();
        let mut body = plan.extra_body.clone();
        assert!(!plan.disable_thinking(&mut body));
        assert_eq!(body, plan.extra_body);
        // Other vendors' windows on the plan are undocumented: default budget.
        assert_eq!(plan.context_window(), None);
        assert!(plan.omit_thinking_display());
        plan.model = "qwen4-max".into();
        assert!(!plan.omit_thinking_display());
        plan.model = "qwen3.8-max".into();
        assert!(plan.omit_thinking_display());
        assert_eq!(plan.context_window(), Some(1_000_000));
    }

    #[test]
    fn deepseek_preset_raises_its_output_limit() {
        let deepseek = Config::default().select("deepseek").unwrap();
        assert_eq!(deepseek.extra_body["max_tokens"], DEEPSEEK_MAX_TOKENS);
    }
}

#[cfg(test)]
mod custom_provider_tests {
    use super::*;

    #[test]
    fn user_file_merges_over_builtins_field_by_field() {
        let config = Config::from_toml(
            r#"
default_provider = "gw"
[providers.qwen]
model = "qwen3.8-max"
[providers.gw]
base_url = "https://gw.example.com/v1"
model = "m"
api_key_env = "GW_KEY"
"#,
        )
        .unwrap();
        let qwen = &config.providers["qwen"];
        // Only `model` changed; the rest is still the built-in Qwen preset.
        assert_eq!(qwen.model, "qwen3.8-max");
        assert_eq!(qwen.api_key_env, "DASHSCOPE_API_KEY");
        assert_eq!(qwen.extra_body["enable_thinking"], true);
        // Built-ins the file does not mention stay available.
        assert!(config.providers.contains_key("deepseek"));
        let gw = &config.providers["gw"];
        assert_eq!(gw.protocol, Protocol::Openai);
        assert_eq!(gw.endpoint(), "https://gw.example.com/v1/chat/completions");
        assert_eq!(config.default_provider, "gw");
        // Untouched top-level settings keep their defaults.
        assert_eq!(config.max_steps, Config::default().max_steps);
        // An empty (all-comment) file is the built-in configuration.
        let empty = Config::from_toml("# nothing\n").unwrap();
        assert_eq!(empty.providers.len(), Config::default().providers.len());
    }

    #[test]
    fn new_providers_must_be_complete_and_well_named() {
        let error = Config::from_toml("[providers.gw]\nmodel = \"m\"\n").unwrap_err();
        assert!(format!("{error:#}").contains("providers.gw"), "{error:#}");
        let error = Config::from_toml(
            "[providers.\"bad name\"]\nbase_url='https://x.example'\nmodel='m'\napi_key_env='K'\n",
        )
        .unwrap_err();
        assert!(error.to_string().contains("名称"), "{error}");
        let error = Config::from_toml(
            "[providers.gw]\nbase_url='https://x.example'\nmodel='m'\napi_key_env='K'\nprotocol='gemini'\n",
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("providers.gw"), "{error:#}");
        let error = Config::from_toml("providers = 1\n").unwrap_err();
        assert!(error.to_string().contains("providers"), "{error}");
        // Typos are still rejected inside provider tables.
        let error = Config::from_toml("[providers.qwen]\nmodle = 'x'\n").unwrap_err();
        assert!(format!("{error:#}").contains("modle"), "{error:#}");
    }

    fn anthropic(extra: &str) -> Result<Config> {
        Config::from_toml(&format!(
            "[providers.c]\nprotocol='anthropic'\nbase_url='https://api.example.com/anthropic'\nmodel='m'\napi_key_env='K'\n{extra}"
        ))
    }

    #[test]
    fn anthropic_endpoint_auth_and_header_rules() {
        let config = anthropic("").unwrap();
        let c = &config.providers["c"];
        assert_eq!(
            c.endpoint(),
            "https://api.example.com/anthropic/v1/messages"
        );
        assert_eq!(c.auth_header_name(), "x-api-key");
        let mut v1 = c.clone();
        v1.base_url = "https://api.example.com/v1/".into();
        assert_eq!(v1.endpoint(), "https://api.example.com/v1/messages");
        // OpenAI defaults to Authorization; any header can be chosen.
        assert_eq!(
            Config::default().providers["qwen"].auth_header_name(),
            "authorization"
        );
        let custom = anthropic("auth_header = 'Authorization'\n").unwrap();
        assert_eq!(custom.providers["c"].auth_header_name(), "authorization");
        // Static headers are fine; credentials and client-managed ones are not.
        anthropic("headers = { 'anthropic-beta' = 'x', 'X-Title' = 'Mako' }\n").unwrap();
        for bad in [
            "headers = { Authorization = 'Bearer k' }",
            "headers = { 'x-api-key' = 'k' }",
            "headers = { 'Content-Length' = '1' }",
            "headers = { 'X-Bad' = \"a\\nb\" }",
            "headers = { 'bad header' = 'v' }",
            "auth_header = 'my-key'\nheaders = { 'my-key' = 'v' }",
            "auth_header = 'Host'",
            "extra_body = { system = 'x' }",
        ] {
            assert!(anthropic(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn anthropic_thinking_switch_and_output_limit() {
        let config = anthropic("").unwrap();
        let c = &config.providers["c"];
        let mut body = json!({"thinking":{"type":"adaptive"},"max_completion_tokens":5})
            .as_object()
            .unwrap()
            .clone();
        assert!(c.disable_thinking(&mut body));
        assert_eq!(body["thinking"], json!({"type":"disabled"}));
        c.set_max_output_tokens(&mut body, 100);
        assert_eq!(body["max_tokens"], 100);
        assert!(!body.contains_key("max_completion_tokens"));
        let mut plain = Map::new();
        assert!(!c.disable_thinking(&mut plain));
        assert!(plain.is_empty());
    }

    #[test]
    fn serialized_builtins_do_not_mention_new_defaults() {
        // Round trip through TOML keeps old files and `mako init` output unchanged.
        let text = toml::to_string(&Config::default()).unwrap();
        assert!(
            !text.contains("protocol")
                && !text.contains("headers")
                && !text.contains("auth_header")
        );
        let back = Config::from_toml(&text).unwrap();
        assert_eq!(back.providers.len(), Config::default().providers.len());
    }
}
