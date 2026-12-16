//! magpie (github.com/yetone/magpie) local LLM gateway support.
//!
//! magpie serves every model the user added to it (API keys, subscriptions,
//! local models, routing groups) behind one OpenAI-compatible endpoint on this
//! machine. Mako talks to it as one more provider; the model list and each
//! model's context window come from the gateway's `/v1/models` catalog rather
//! than a built-in table, because they are the user's own. See
//! docs/magpie/04-engineering/technical-design.md.

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;

use crate::config::{MIN_CONTEXT_TOKENS, ProviderConfig};

/// Name of the built-in provider.
pub const PROVIDER: &str = "magpie";
/// magpie's default gateway port.
pub const DEFAULT_PORT: u16 = 3425;
/// Environment variable that marks a provider as a magpie gateway and may hold
/// a gateway key (needed only for a gateway on another machine).
pub const KEY_ENV: &str = "MAGPIE_API_KEY";
/// Key sent to a gateway on this machine. magpie accepts any key from
/// loopback; `magpie-<app>` makes Usage and routing rules count calls as Mako.
pub const LOCAL_KEY: &str = "magpie-mako";
/// Model of the built-in preset: replaced by the catalog's first model.
pub const PLACEHOLDER_MODEL: &str = "default";

const CATALOG_TIMEOUT: Duration = Duration::from_secs(3);

/// Base URL of the local gateway: `port` from magpie's own settings.json when
/// it is readable, else the default port.
pub fn local_base_url() -> String {
    let port = settings_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| port_from_settings(&text))
        .unwrap_or(DEFAULT_PORT);
    format!("http://127.0.0.1:{port}/v1")
}

/// `$XDG_CONFIG_HOME/magpie/settings.json`, else `~/.config/magpie/settings.json`
/// (the same path under the user's folder on Windows). Read, never written.
fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("magpie").join("settings.json"))
}

fn port_from_settings(text: &str) -> Option<u16> {
    let value: Value = serde_json::from_str(text).ok()?;
    let port = value.get("port")?;
    port.as_u64()
        .or_else(|| port.as_str().and_then(|s| s.trim().parse().ok()))
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
}

/// Whether a provider is a magpie gateway. The marker is `api_key_env =
/// "MAGPIE_API_KEY"`, so a user's own TOML entry opts in the same way the
/// preset does, whatever its name or port.
pub fn is_gateway(provider: &ProviderConfig) -> bool {
    provider.api_key_env == KEY_ENV
}

fn is_loopback(provider: &ProviderConfig) -> bool {
    reqwest::Url::parse(&provider.base_url)
        .is_ok_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

/// The key for a gateway: `MAGPIE_API_KEY` when set, else [`LOCAL_KEY`] for a
/// gateway on this machine. `None` (a remote gateway without a key, or not a
/// gateway at all) falls back to the normal credential flow.
pub fn gateway_key(provider: &ProviderConfig) -> Option<String> {
    gateway_key_with(provider, std::env::var(KEY_ENV).ok())
}

fn gateway_key_with(provider: &ProviderConfig, env: Option<String>) -> Option<String> {
    if !is_gateway(provider) {
        return None;
    }
    env.filter(|key| !key.trim().is_empty())
        .or_else(|| is_loopback(provider).then(|| LOCAL_KEY.to_owned()))
}

/// One chat model of the gateway's `/v1/models` catalog. Fields magpie
/// documents in docs/integrating.md; unknown ones are ignored.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CatalogModel {
    pub id: String,
    #[serde(default)]
    pub context_window: Option<usize>,
    #[serde(default)]
    pub modalities: Option<Value>,
}

impl CatalogModel {
    /// Whether magpie says the model takes images. `modalities` may be a list
    /// (`["text","image"]`) or an object with an `input` list.
    pub fn accepts_images(&self) -> bool {
        let list = match &self.modalities {
            Some(Value::Array(items)) => items,
            Some(Value::Object(map)) => match map.get("input") {
                Some(Value::Array(items)) => items,
                _ => return false,
            },
            _ => return false,
        };
        list.iter().any(|v| v.as_str() == Some("image"))
    }
}

#[derive(Deserialize)]
struct CatalogResponse {
    data: Vec<CatalogModel>,
}

pub fn parse_catalog(text: &str) -> Result<Vec<CatalogModel>> {
    let response: CatalogResponse =
        serde_json::from_str(text).context("magpie 模型目录格式无法识别")?;
    Ok(response
        .data
        .into_iter()
        .filter(|m| !m.id.trim().is_empty() && m.id.len() <= 256)
        .take(100)
        .collect())
}

/// `GET {base_url}/models` with a short timeout: the gateway is local.
pub async fn fetch_catalog(provider: &ProviderConfig, key: &str) -> Result<Vec<CatalogModel>> {
    let url = format!("{}/models", provider.base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(CATALOG_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(crate::provider::USER_AGENT)
        .build()?;
    let response = client
        .get(&url)
        .bearer_auth(key)
        .send()
        .await
        .with_context(|| {
            format!(
                "连不上 magpie 网关 {}：请先启动 magpie（应用或 magpie serve）",
                provider.base_url
            )
        })?;
    let status = response.status();
    let text = response.text().await.context("读取 magpie 模型目录失败")?;
    ensure!(
        status.is_success(),
        "magpie 网关返回 HTTP {status}：{}",
        text.chars().take(200).collect::<String>()
    );
    parse_catalog(&text)
}

/// Fill a gateway provider from the catalog. `base` is the provider as
/// configured (so a value the user set always wins and a previous model's
/// window never carries over); `model` is the model asked for, if any.
pub fn apply(
    base: &ProviderConfig,
    model: Option<&str>,
    catalog: &[CatalogModel],
) -> Result<ProviderConfig> {
    let mut provider = base.clone();
    if let Some(model) = model {
        provider.model = model.to_owned();
    }
    if provider.model == PLACEHOLDER_MODEL {
        let Some(first) = catalog.first() else {
            bail!("magpie 里还没有可用的对话模型：请先在 magpie 中添加供应商并启用模型");
        };
        provider.model = first.id.clone();
    }
    if base.models.is_empty() {
        provider.models = catalog.iter().map(|m| m.id.clone()).collect();
    }
    let entry = catalog.iter().find(|m| m.id == provider.model);
    provider.context_window = base.context_window.or_else(|| {
        entry
            .and_then(|m| m.context_window)
            .filter(|w| *w >= MIN_CONTEXT_TOKENS)
    });
    if base.vision_models.is_none() && entry.is_some_and(CatalogModel::accepts_images) {
        provider.vision_models = Some(vec![provider.model.clone()]);
    }
    Ok(provider)
}

/// Fetch the catalog and [`apply`] it. Errors when the gateway can't be
/// reached or has no key; callers decide whether that is fatal.
pub async fn refresh(base: &ProviderConfig, model: Option<&str>) -> Result<ProviderConfig> {
    let key = gateway_key(base)
        .with_context(|| format!("magpie 网关不在本机，请设置 {KEY_ENV} 为 magpie 的网关密钥"))?;
    let catalog = fetch_catalog(base, &key).await?;
    apply(base, model, &catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway() -> ProviderConfig {
        crate::Config::default().providers[PROVIDER].clone()
    }

    #[test]
    fn preset_points_at_the_local_gateway_without_a_key() {
        let p = gateway();
        assert!(is_gateway(&p));
        assert!(p.base_url.starts_with("http://127.0.0.1:"));
        assert!(p.base_url.ends_with("/v1"));
        assert_eq!(p.model, PLACEHOLDER_MODEL);
        p.validate().unwrap();
        assert_eq!(gateway_key_with(&p, None).as_deref(), Some(LOCAL_KEY));
        assert_eq!(
            gateway_key_with(&p, Some(" ".into())).as_deref(),
            Some(LOCAL_KEY)
        );
        assert_eq!(
            gateway_key_with(&p, Some("sk-x".into())).as_deref(),
            Some("sk-x")
        );
        let mut remote = p.clone();
        remote.base_url = "https://magpie.example.com/v1".into();
        assert_eq!(gateway_key_with(&remote, None), None);
        let qwen = crate::Config::default().providers["qwen"].clone();
        assert_eq!(gateway_key_with(&qwen, Some("x".into())), None);
    }

    #[test]
    fn port_comes_from_magpies_settings() {
        assert_eq!(port_from_settings(r#"{"port":4000,"x":1}"#), Some(4000));
        assert_eq!(port_from_settings(r#"{"port":"4001"}"#), Some(4001));
        assert_eq!(port_from_settings(r#"{"port":0}"#), None);
        assert_eq!(port_from_settings(r#"{"port":70000}"#), None);
        assert_eq!(port_from_settings("not json"), None);
        assert_eq!(port_from_settings("{}"), None);
    }

    const CATALOG: &str = r#"{"object":"list","data":[
        {"id":"deepseek/deepseek-v4-pro","display_name":"DeepSeek V4 Pro","owned_by":"deepseek","context_window":1000000,"max_output_tokens":384000,"reasoning":true},
        {"id":"claude/claude-opus-5-5","context_window":200000,"modalities":{"input":["text","image"],"output":["text"]}},
        {"id":"group/daily-coding"},
        {"id":"tiny/m","context_window":10},
        {"id":"img/x","modalities":["text","image"]}
    ]}"#;

    #[test]
    fn catalog_fills_models_window_and_vision() {
        let catalog = parse_catalog(CATALOG).unwrap();
        assert_eq!(catalog.len(), 5);
        let base = gateway();
        let p = apply(&base, None, &catalog).unwrap();
        assert_eq!(p.model, "deepseek/deepseek-v4-pro");
        assert_eq!(p.models.len(), 5);
        assert_eq!(p.context_window(), Some(1_000_000));
        assert!(!p.supports_images());
        p.validate().unwrap();

        let p = apply(&base, Some("claude/claude-opus-5-5"), &catalog).unwrap();
        assert_eq!(p.context_window(), Some(200_000));
        assert!(p.supports_images());
        assert!(
            apply(&base, Some("img/x"), &catalog)
                .unwrap()
                .supports_images()
        );

        // Unknown or implausible windows fall back to the global default.
        assert_eq!(
            apply(&base, Some("group/daily-coding"), &catalog)
                .unwrap()
                .context_window(),
            None
        );
        assert_eq!(
            apply(&base, Some("tiny/m"), &catalog)
                .unwrap()
                .context_window(),
            None
        );
        // A model the catalog doesn't list is sent as asked (bare ids work).
        assert_eq!(apply(&base, Some("bare"), &catalog).unwrap().model, "bare");
    }

    #[test]
    fn user_settings_win_over_the_catalog() {
        let catalog = parse_catalog(CATALOG).unwrap();
        let mut base = gateway();
        base.model = "claude/claude-opus-5-5".into();
        base.models = vec!["claude/claude-opus-5-5".into()];
        base.context_window = Some(64_000);
        base.vision_models = Some(vec![]);
        let p = apply(&base, None, &catalog).unwrap();
        assert_eq!(p.models, vec!["claude/claude-opus-5-5".to_owned()]);
        assert_eq!(p.context_window(), Some(64_000));
        assert!(!p.supports_images());
    }

    #[test]
    fn empty_catalog_with_placeholder_is_an_error() {
        let catalog = parse_catalog(r#"{"data":[]}"#).unwrap();
        assert!(apply(&gateway(), None, &catalog).is_err());
        assert!(apply(&gateway(), Some("a/b"), &catalog).is_ok());
        assert!(parse_catalog("[]").is_err());
    }
}
