mod cache;
mod streaming;
pub use cache::PromptCache;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::ProviderConfig;
use crate::image::{ImageRef, MAX_IMAGES_PER_REQUEST};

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
    /// Images sent with this (user) message. Never sent to the API as-is:
    /// `request_body` expands them into OpenAI-compatible content parts.
    #[serde(rename = "mako_images", default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageRef>,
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
            images: Vec::new(),
            extra: Map::new(),
        }
    }
    pub fn user_with_images(content: impl Into<String>, images: Vec<ImageRef>) -> Self {
        Self {
            images,
            ..Self::text("user", content)
        }
    }
    pub fn tool(id: &str, content: String) -> Self {
        Self {
            tool_call_id: Some(id.into()),
            ..Self::text("tool", content)
        }
    }
}

/// Upper bound for model output kept in memory for one response: answer text,
/// reasoning and tool arguments together (streaming), or the whole JSON body
/// (non-streaming). The largest official output limit among supported models
/// is 384K tokens (DeepSeek), at most ~2 MB of UTF-8; 16 MiB leaves room for
/// JSON escaping of tool arguments. See docs/model-output-limits.
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Raw SSE bytes allowed for one streamed response. Not a memory bound (lines
/// are parsed and dropped as they arrive): it only stops a stream that never
/// ends. Each token costs ~200-300 wire bytes of JSON envelope, so 384K tokens
/// are ~100 MiB on the wire.
pub const MAX_STREAM_WIRE_BYTES: usize = 256 * 1024 * 1024;

pub(crate) fn response_too_large() -> String {
    format!("模型响应内容超过 {} MiB，已中止", MAX_RESPONSE_BYTES >> 20)
}

/// The model stopped because it reached its output token limit
/// (`finish_reason: "length"`). Typed so callers such as context compaction
/// can react (retry with a smaller request) instead of failing outright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputTruncated {
    pub streaming: bool,
}

impl std::fmt::Display for OutputTruncated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let source = if self.streaming {
            "模型流"
        } else {
            "模型"
        };
        write!(
            f,
            "{source}未正常完成（length：达到输出 token 上限），未执行本轮工具；可增加输出上限或关闭思考后重试"
        )
    }
}

impl std::error::Error for OutputTruncated {}

/// The connection to the model broke before the reply was complete: the
/// request could not be sent, or the response body stopped mid-way (for
/// example `Software caused connection abort (os error 53)` on macOS). Nothing
/// of the partial reply has been acted on, so callers may safely send the same
/// request again. Typed so the agent loop can retry instead of failing the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInterrupted {
    /// User-facing description, already redacted.
    pub message: String,
}

impl std::fmt::Display for StreamInterrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StreamInterrupted {}

/// `error: source: source…`, the same text anyhow's `{:#}` would show.
pub(crate) fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        let part = next.to_string();
        if !text.ends_with(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        source = next.source();
    }
    text
}

/// Per-request adjustments on top of the provider configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestOptions {
    /// Ask the provider to turn thinking off (or to its lowest effort where it
    /// cannot be turned off). Used for internal requests such as summaries,
    /// where reasoning only consumes the output budget.
    pub disable_thinking: bool,
    /// Output token limit for this request, overriding the configured one.
    pub max_output_tokens: Option<u32>,
    /// With `disable_thinking`: keep the setting that makes the provider read
    /// earlier `reasoning_content` back (DashScope `preserve_thinking`). It
    /// decides how the history is rendered, so removing it changes the prompt
    /// from the first answer on and the prompt cache misses. Used by
    /// next-prompt suggestions, which reuse the conversation's cached prefix.
    pub keep_thinking_history: bool,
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

    /// Non-streaming completion with per-request options. Providers that do not
    /// understand the options fall back to a plain `complete`.
    async fn complete_with_options(
        &self,
        messages: &[Message],
        tools: &[Value],
        _options: &RequestOptions,
    ) -> Result<Completion> {
        self.complete(messages, tools).await
    }

    /// Whether image attachments are sent to the model. Providers that answer
    /// false receive text placeholders instead of images.
    fn supports_images(&self) -> bool {
        false
    }

    /// Context window of the current model in tokens, when known. The runtime
    /// sizes its compaction budget from it; see docs/model-context-window.
    fn context_window(&self) -> Option<usize> {
        None
    }
}

/// Serialize messages for an OpenAI-compatible request. Messages with images
/// become `[text, image_url...]` content parts when `vision` is true; otherwise
/// (and for images beyond the most recent `MAX_IMAGES_PER_REQUEST`, or whose
/// bytes are no longer available) the image is replaced by a text note, so one
/// image can never make every later request fail.
pub fn wire_messages(messages: &[Message], vision: bool) -> Vec<Value> {
    let total: usize = messages.iter().map(|m| m.images.len()).sum();
    let mut skip_oldest = total.saturating_sub(MAX_IMAGES_PER_REQUEST);
    messages
        .iter()
        .map(|message| {
            let mut value = serde_json::to_value(message).unwrap_or(Value::Null);
            if message.images.is_empty() {
                return value;
            }
            let object = value.as_object_mut().unwrap();
            object.remove("mako_images");
            let mut text = message.content.clone().unwrap_or_default();
            let mut parts = Vec::new();
            for image in &message.images {
                let note = if !vision {
                    Some("未发送：当前模型不支持图片输入")
                } else if skip_oldest > 0 {
                    skip_oldest -= 1;
                    Some("较早的图片已省略")
                } else {
                    None
                };
                let url = match note {
                    Some(note) => Err(note),
                    None => image.data_url().map_err(|_| "图片文件已不可用"),
                };
                match url {
                    Ok(url) => parts.push(json!({"type":"image_url","image_url":{"url":url}})),
                    Err(note) => text.push_str(&format!("\n[图片 {}：{note}]", image.name)),
                }
            }
            if parts.is_empty() {
                object.insert("content".into(), Value::String(text));
            } else {
                if !text.is_empty() {
                    parts.insert(0, json!({"type":"text","text":text}));
                }
                object.insert("content".into(), Value::Array(parts));
            }
            value
        })
        .collect()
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
            // Long reasoning streams can keep one connection open for minutes.
            // TCP keepalive stops NAT/proxies from dropping it as idle, and a
            // short pool idle time avoids reusing a connection the other side
            // already closed (both surface as "connection abort" mid-body).
            .tcp_keepalive(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            config,
            api_key,
            client,
        })
    }

    /// A failed `send()`. Connection-level failures (refused, reset, timed
    /// out, TLS) are [`StreamInterrupted`] so the agent can retry; an invalid
    /// request is not.
    pub(crate) fn send_error(&self, error: reqwest::Error, prefix: &str) -> anyhow::Error {
        let builder = error.is_builder();
        let message = format!(
            "{prefix}{}",
            self.redact(&error_chain(&error.without_url()))
        );
        if builder {
            anyhow::anyhow!(message)
        } else {
            StreamInterrupted { message }.into()
        }
    }

    /// The response body broke off after the request was accepted.
    pub(crate) fn body_error(&self, error: reqwest::Error, prefix: &str) -> anyhow::Error {
        StreamInterrupted {
            message: format!(
                "{prefix}{}",
                self.redact(&error_chain(&error.without_url()))
            ),
        }
        .into()
    }

    pub fn request_body(&self, messages: &[Message], tools: &[Value]) -> Value {
        self.request_body_with(messages, tools, &RequestOptions::default())
    }

    pub fn request_body_with(
        &self,
        messages: &[Message],
        tools: &[Value],
        options: &RequestOptions,
    ) -> Value {
        let messages = wire_messages(messages, self.config.supports_images());
        let mut body = json!({"model": self.config.model, "messages": messages, "stream": false});
        // Some providers reject `tool_choice` without tools; a toolless request
        // (goal wrap-up) sends neither.
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        body.as_object_mut()
            .unwrap()
            .extend(self.config.extra_body.clone());
        if self.config.omit_thinking_display() {
            body.as_object_mut().unwrap().remove("thinking_display");
        }
        let object = body.as_object_mut().unwrap();
        if options.disable_thinking {
            self.config.disable_thinking(object);
            if options.keep_thinking_history {
                if let Some(value) = self.config.extra_body.get("preserve_thinking") {
                    object.insert("preserve_thinking".into(), value.clone());
                }
            }
        }
        if let Some(tokens) = options.max_output_tokens {
            self.config.set_max_output_tokens(object, tokens);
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

    fn supports_images(&self) -> bool {
        self.config.supports_images()
    }

    fn context_window(&self) -> Option<usize> {
        self.config.context_window()
    }

    async fn complete(&self, messages: &[Message], tools: &[Value]) -> Result<Completion> {
        self.complete_with_options(messages, tools, &RequestOptions::default())
            .await
    }

    async fn complete_with_options(
        &self,
        messages: &[Message],
        tools: &[Value],
        options: &RequestOptions,
    ) -> Result<Completion> {
        let endpoint = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let body = self.request_body_with(messages, tools, options);
        for attempt in 0..3u32 {
            let response = self
                .client
                .post(&endpoint)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| self.send_error(e, "模型连接失败: "))?;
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
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| self.body_error(e, "读取模型响应失败: "))?
            {
                ensure!(
                    bytes.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                    response_too_large()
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
    if finish == "length" {
        return Err(OutputTruncated { streaming: false }.into());
    }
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

#[cfg(test)]
mod image_tests {
    use super::*;
    use crate::image::{ImageRef, MAX_IMAGES_PER_REQUEST};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn image(name: &str) -> ImageRef {
        ImageRef::from_bytes(name, PNG.to_vec()).unwrap()
    }

    fn provider(model: &str) -> OpenAiCompatible {
        let mut config = crate::Config::default().select("qwen").unwrap();
        config.model = model.into();
        OpenAiCompatible::new(config, "k".into(), 10).unwrap()
    }

    #[test]
    fn images_become_openai_content_parts_for_vision_models() {
        let messages = [
            Message::text("system", "sys"),
            Message::user_with_images("看图", vec![image("a.png")]),
        ];
        let body = provider("qwen4-max").request_body(&messages, &[]);
        let user = &body["messages"][1];
        assert!(user.get("mako_images").is_none());
        assert_eq!(user["content"][0], json!({"type":"text","text":"看图"}));
        assert_eq!(user["content"][1]["type"], "image_url");
        let url = user["content"][1]["image_url"]["url"].as_str().unwrap();
        assert_eq!(
            url,
            format!("data:image/png;base64,{}", crate::image::base64(PNG))
        );
        // Plain messages keep their string content.
        assert_eq!(body["messages"][0]["content"], "sys");
    }

    #[test]
    fn suggestion_requests_turn_thinking_off_but_keep_the_history_format() {
        let messages = [Message::text("user", "hi")];
        let qwen = provider("qwen4-max");
        let main = qwen.request_body(&messages, &[]);
        assert_eq!(main["preserve_thinking"], true);
        let summary = qwen.request_body_with(
            &messages,
            &[],
            &RequestOptions {
                disable_thinking: true,
                ..RequestOptions::default()
            },
        );
        assert!(summary.get("preserve_thinking").is_none());
        let suggestion = qwen.request_body_with(
            &messages,
            &[],
            &RequestOptions {
                disable_thinking: true,
                max_output_tokens: Some(2048),
                keep_thinking_history: true,
            },
        );
        assert_eq!(suggestion["enable_thinking"], false);
        assert_eq!(suggestion["preserve_thinking"], true);
        assert!(suggestion.get("thinking_budget").is_none());
        // Providers without the setting get nothing added.
        let mut config = crate::Config::default().select("deepseek").unwrap();
        config.model = "deepseek-flash".into();
        let deepseek = OpenAiCompatible::new(config, "k".into(), 10).unwrap();
        let body = deepseek.request_body_with(
            &messages,
            &[],
            &RequestOptions {
                disable_thinking: true,
                keep_thinking_history: true,
                ..RequestOptions::default()
            },
        );
        assert!(body.get("preserve_thinking").is_none());
    }

    #[test]
    fn toolless_requests_send_neither_tools_nor_tool_choice() {
        let messages = [Message::text("user", "总结")];
        let body = provider("qwen4-max").request_body(&messages, &[]);
        assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());
        let tool = json!({"type":"function","function":{"name":"read_file"}});
        let body = provider("qwen4-max").request_body(&messages, std::slice::from_ref(&tool));
        assert_eq!(body["tools"], json!([tool]));
        assert_eq!(body["tool_choice"], "auto");
    }

    #[test]
    fn non_vision_models_get_text_placeholders() {
        let messages = [Message::user_with_images("看图", vec![image("a.png")])];
        let body = provider("qwen3.8-max").request_body(&messages, &[]);
        let content = body["messages"][0]["content"].as_str().unwrap();
        assert!(
            content.starts_with("看图\n[图片 a.png：未发送"),
            "{content}"
        );
        assert!(!body.to_string().contains("base64"));
    }

    #[test]
    fn only_the_most_recent_images_are_sent() {
        let messages: Vec<Message> = (0..MAX_IMAGES_PER_REQUEST + 2)
            .map(|i| Message::user_with_images(format!("m{i}"), vec![image(&format!("{i}.png"))]))
            .collect();
        let wire = wire_messages(&messages, true);
        assert!(
            wire[0]["content"]
                .as_str()
                .unwrap()
                .contains("较早的图片已省略")
        );
        assert!(
            wire[1]["content"]
                .as_str()
                .unwrap()
                .contains("较早的图片已省略")
        );
        assert_eq!(wire[2]["content"][1]["type"], "image_url");
        assert_eq!(wire.last().unwrap()["content"][1]["type"], "image_url");
    }

    #[test]
    fn missing_image_files_degrade_to_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut stored = image("gone.png");
        stored.persist(dir.path()).unwrap();
        let reloaded: ImageRef =
            serde_json::from_value(serde_json::to_value(&stored).unwrap()).unwrap();
        std::fs::remove_file(stored.path.as_ref().unwrap()).unwrap();
        let wire = wire_messages(&[Message::user_with_images("", vec![reloaded])], true);
        assert_eq!(wire[0]["content"], "\n[图片 gone.png：图片文件已不可用]");
    }

    #[test]
    fn messages_with_images_round_trip_through_json() {
        let message = Message::user_with_images("x", vec![image("a.png")]);
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["mako_images"][0]["name"], "a.png");
        let back: Message = serde_json::from_value(json).unwrap();
        assert_eq!(back.images.len(), 1);
        assert!(back.extra.is_empty());
    }

    #[test]
    fn vision_support_uses_builtin_list_or_configuration() {
        let mut config = crate::Config::default().select("qwen").unwrap();
        assert!(config.supports_images());
        config.model = "qwen3.8-max".into();
        assert!(!config.supports_images());
        config.model = "qwen3-vl-plus".into();
        assert!(config.supports_images());
        config.vision_models = Some(vec!["custom".into()]);
        assert!(!config.supports_images());
        config.model = "custom".into();
        assert!(config.supports_images());
        config.vision_models = Some(vec!["*".into()]);
        config.model = "anything".into();
        assert!(config.supports_images());
        config.vision_models = Some(vec![]);
        config.model = "qwen4-max".into();
        assert!(!config.supports_images());
        let toml_text =
            "base_url='https://x.example/v1'\nmodel='m'\napi_key_env='K'\nvision_models=['m']";
        let parsed: ProviderConfig = toml::from_str(toml_text).unwrap();
        assert!(parsed.supports_images());
    }
}
