use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_streaming")]
    pub streaming: bool,
    pub api_key_env: String,
    #[serde(default)]
    pub extra_body: Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub default_provider: String,
    pub max_steps: usize,
    pub timeout_secs: u64,
    pub max_context_bytes: usize,
    /// Estimated token budget; the runtime compacts the conversation at 80% of it.
    pub max_context_tokens: usize,
    pub providers: BTreeMap<String, ProviderConfig>,
}

/// Supported by current mainstream models; raise it for larger context windows.
pub const DEFAULT_MAX_CONTEXT_TOKENS: usize = 128_000;

fn default_streaming() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        let providers = [
            ("qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen4-max", "DASHSCOPE_API_KEY"),
            ("deepseek", "https://api.deepseek.com/v1", "deepseek-flash", "DEEPSEEK_API_KEY"),
            ("glm", "https://open.bigmodel.cn/api/paas/v4", "glm-4.7", "ZAI_API_KEY"),
            ("kimi", "https://api.moonshot.cn/v1", "kimi-k2.5", "MOONSHOT_API_KEY"),
            ("minimax", "https://api.minimaxi.com/v1", "MiniMax-M2.5", "MINIMAX_API_KEY"),
        ].into_iter().map(|(name, url, model, key)| {
            let extra_body = if name == "qwen" {
                json!({"enable_thinking": true, "preserve_thinking": true, "thinking_display": "summarized", "thinking_budget": 8192, "max_completion_tokens": 32768}).as_object().unwrap().clone()
            } else { Map::new() };
            (name.into(), ProviderConfig { streaming:true,base_url: url.into(), model: model.into(), api_key_env: key.into(), extra_body })
        }).collect();
        Self {
            default_provider: "qwen".into(),
            max_steps: 30,
            timeout_secs: 180,
            max_context_bytes: 2_000_000,
            max_context_tokens: DEFAULT_MAX_CONTEXT_TOKENS,
            providers,
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("无法读取配置 {}", path.display()))?;
        let config: Self = toml::from_str(&text).context("TOML 配置格式错误")?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=1000).contains(&self.max_steps),
            "max_steps 应在 1..=1000 范围内"
        );
        ensure!(
            (1..=3600).contains(&self.timeout_secs),
            "timeout_secs 应在 1..=3600 范围内"
        );
        ensure!(
            self.max_context_bytes >= 1024,
            "max_context_bytes 不能小于 1024"
        );
        ensure!(
            self.max_context_tokens >= 4096,
            "max_context_tokens 不能小于 4096"
        );
        ensure!(
            self.providers.contains_key(&self.default_provider),
            "默认 provider 不存在"
        );
        for p in self.providers.values() {
            p.validate()?;
        }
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
        ensure!(!self.api_key_env.is_empty(), "api_key_env 不能为空");
        for key in ["model", "messages", "tools", "tool_choice", "stream", "n"] {
            if self.extra_body.contains_key(key) {
                bail!("extra_body 不能覆盖 {key}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod context_budget_tests {
    use super::*;

    #[test]
    fn max_context_tokens_defaults_and_is_validated() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.max_context_tokens, DEFAULT_MAX_CONTEXT_TOKENS);
        let config: Config = toml::from_str("max_context_tokens = 262144").unwrap();
        assert_eq!(config.max_context_tokens, 262_144);
        let config: Config = toml::from_str("max_context_tokens = 100").unwrap();
        assert!(config.validate().is_err());
    }
}
