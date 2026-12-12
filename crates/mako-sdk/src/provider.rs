mod streaming;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::ProviderConfig;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Message {
    pub role: String,
    pub content: Option<String>,
    #[serde(
        default,
        deserialize_with = "null_tool_calls",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tool_calls: Vec<ToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    // Preserve provider-specific thinking/signature fields without printing them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn null_tool_calls<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<ToolCall>, D::Error> {
    Ok(Option::<Vec<ToolCall>>::deserialize(deserializer)?.unwrap_or_default())
}

impl Message {
    pub fn text(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: Some(content.into()),
            tool_calls: vec![],
            tool_call_id: None,
            extra: Map::new(),
        }
    }
    pub fn tool(id: &str, content: String) -> Self {
        Self {
            tool_call_id: Some(id.into()),
            ..Self::text("tool", content)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub message: Message,
    pub usage: Value,
}

/// A piece of a streamed reply. Reasoning is the model's visible thinking
/// (`reasoning_content` / `reasoning` in OpenAI-compatible streams).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamDelta<'text> {
    Text(&'text str),
    Reasoning(&'text str),
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// Stream answer text and reasoning. Defaults to `complete_with_progress`,
    /// so existing providers keep working and simply report no reasoning.
    async fn complete_streaming(
        &self,
        messages: &[Message],
        tools: &[Value],
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<Completion> {
        let text = |chunk: &str| emit(StreamDelta::Text(chunk));
        self.complete_with_progress(messages, tools, &text).await
    }

    async fn complete_with_progress(
        &self,
        messages: &[Message],
        tools: &[Value],
        _emit: &(dyn for<'text> Fn(&'text str) + Send + Sync),
    ) -> Result<Completion> {
        self.complete(messages, tools).await
    }

    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion>;
}

pub struct OpenAiCompatible {
    config: ProviderConfig,
    api_key: String,
    client: reqwest::Client,
}

impl OpenAiCompatible {
    pub fn new(config: ProviderConfig, api_key: String, timeout_secs: u64) -> Result<Self> {
        config.validate()?;
        ensure!(
            !api_key.trim().is_empty(),
            "API Key 为空，请设置 {}",
            config.api_key_env
        );
        let client = reqwest::Client::builder()
            // An idle limit, not a total one: a long streamed answer (thinking plus a
            // large file write) may take many minutes but keeps sending data. Each
            // successful read resets the timer; only a silent connection times out.
            .read_timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            config,
            api_key,
            client,
        })
    }

    pub fn request_body(&self, messages: &[Message], tools: &[Value]) -> Value {
        let mut body = json!({"model": self.config.model, "messages": messages, "tools": tools, "tool_choice": "auto", "stream": false});
        body.as_object_mut()
            .unwrap()
            .extend(self.config.extra_body.clone());
        if self.config.omit_thinking_display() {
            body.as_object_mut().unwrap().remove("thinking_display");
        }
        body
    }

    fn redact(&self, value: &str) -> String {
        value.replace(&self.api_key, "[REDACTED]")
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompatible {
    async fn complete_with_progress(
        &self,
        messages: &[Message],
        tools: &[Value],
        emit: &(dyn for<'text> Fn(&'text str) + Send + Sync),
    ) -> Result<Completion> {
        let text = |delta: StreamDelta| {
            if let StreamDelta::Text(chunk) = delta {
                emit(chunk)
            }
        };
        self.complete_stream(messages, tools, &text).await
    }

    async fn complete_streaming(
        &self,
        messages: &[Message],
        tools: &[Value],
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<Completion> {
        self.complete_stream(messages, tools, emit).await
    }

    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        let endpoint = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let body = self.request_body(messages, tools);
        for attempt in 0..3u32 {
            let response = self
                .client
                .post(&endpoint)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "模型连接失败: {}",
                        self.redact(&e.without_url().to_string())
                    )
                })?;
            let status = response.status();
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < 2 {
                let retry_secs = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());
                tokio::time::sleep(Duration::from_secs(
                    retry_secs.unwrap_or(1 << attempt).min(30),
                ))
                .await;
                continue;
            }
            // Bound response memory even when the server does not send Content-Length.
            let mut response = response;
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.context("读取模型响应失败")? {
                ensure!(
                    bytes.len() + chunk.len() <= 16 * 1024 * 1024,
                    "模型响应超过 16 MiB"
                );
                bytes.extend_from_slice(&chunk);
            }
            if !status.is_success() {
                let detail = self.redact(&String::from_utf8_lossy(&bytes));
                bail!(
                    "模型 API HTTP {}: {}",
                    status.as_u16(),
                    crate::tools::truncate(&detail, 2000)
                );
            }
            let value: Value = serde_json::from_slice(&bytes).context("模型未返回有效 JSON")?;
            return parse_completion(value);
        }
        unreachable!()
    }
}

fn parse_completion(value: Value) -> Result<Completion> {
    let choice = value["choices"]
        .as_array()
        .and_then(|a| a.first())
        .context("模型响应缺少 choices[0]")?;
    let finish = choice["finish_reason"]
        .as_str()
        .context("模型响应缺少 finish_reason")?;
    ensure!(
        matches!(finish, "stop" | "tool_calls"),
        "模型未正常完成（{finish}），未执行本轮工具；可增加输出上限或关闭思考后重试"
    );
    let message: Message =
        serde_json::from_value(choice["message"].clone()).context("无法解析 assistant 消息")?;
    ensure!(
        message.role == "assistant",
        "模型返回的 role 必须为 assistant"
    );
    ensure!(
        finish != "tool_calls" || !message.tool_calls.is_empty(),
        "模型返回 tool_calls 结束标识但未提供工具"
    );
    Ok(Completion {
        message,
        usage: value["usage"].clone(),
    })
}
