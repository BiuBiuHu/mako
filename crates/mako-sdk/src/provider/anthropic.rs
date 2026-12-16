//! Anthropic Messages protocol (`POST {base_url}/v1/messages`), used by
//! providers configured with `protocol = "anthropic"`.
//!
//! The agent keeps its history in OpenAI Chat shape (`Message`). This module
//! translates that history into Messages requests and translates the reply
//! (streamed or not) back into one `Message`, with the same completeness rule
//! as the OpenAI path: tools run only after `message_stop` and a known
//! `stop_reason`.
//! Design: docs/custom-providers/04-engineering/technical-design.md
use super::*;
use crate::config::Protocol;
use std::collections::BTreeMap;

/// `Message.extra` key holding the reply's thinking blocks, signatures
/// included, so the next request can send them back unchanged (required when
/// thinking is on and the turn used tools). Stripped from OpenAI requests.
pub(crate) const THINKING_KEY: &str = "anthropic_thinking";

/// `max_tokens` is required by the Messages API. Used when neither
/// `extra_body.max_tokens` nor a per-request limit is given.
pub const DEFAULT_MAX_TOKENS: u32 = 32_000;

const API_VERSION: &str = "2023-06-01";

pub struct AnthropicMessages {
    config: ProviderConfig,
    http: http::Http,
}

impl AnthropicMessages {
    pub fn new(config: ProviderConfig, api_key: String, timeout_secs: u64) -> Result<Self> {
        ensure!(
            config.protocol == Protocol::Anthropic,
            "AnthropicMessages 只支持 protocol = \"anthropic\""
        );
        let http = http::Http::new(
            &config,
            api_key,
            timeout_secs,
            &[("anthropic-version", API_VERSION)],
        )?;
        Ok(Self { config, http })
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
        let mut body = Map::new();
        body.insert("model".into(), json!(self.config.model));
        body.insert("max_tokens".into(), json!(DEFAULT_MAX_TOKENS));
        body.insert("stream".into(), json!(false));
        if !tools.is_empty() {
            body.insert("tools".into(), Value::Array(convert_tools(tools)));
            body.insert("tool_choice".into(), json!({"type": "auto"}));
        }
        body.extend(self.config.extra_body.clone());
        if options.disable_thinking {
            self.config.disable_thinking(&mut body);
        }
        if let Some(tokens) = options.max_output_tokens {
            self.config.set_max_output_tokens(&mut body, tokens);
        }
        let thinking = body
            .get("thinking")
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "disabled");
        let wire = wire_messages(messages, self.config.supports_images());
        let (system, messages) = convert_messages(messages, wire, thinking);
        if !system.is_empty() {
            body.insert("system".into(), Value::Array(system));
        }
        body.insert("messages".into(), Value::Array(messages));
        Value::Object(body)
    }
}

/// OpenAI function tools → Messages tools (`input_schema`).
fn convert_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let Some(function) = tool.get("function").filter(|_| tool["type"] == "function") else {
                return tool.clone();
            };
            let mut out = Map::new();
            out.insert("name".into(), function["name"].clone());
            if let Some(description) = function.get("description").filter(|d| !d.is_null()) {
                out.insert("description".into(), description.clone());
            }
            let schema = function
                .get("parameters")
                .filter(|p| p.is_object())
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            out.insert("input_schema".into(), schema);
            Value::Object(out)
        })
        .collect()
}

/// A `content` value from `wire_messages` (a string, or text/image_url
/// parts) → Messages content blocks. Empty text is dropped: the API rejects
/// empty text blocks.
fn content_blocks(content: &Value) -> Vec<Value> {
    let text = |text: &str| (!text.is_empty()).then(|| json!({"type": "text", "text": text}));
    match content {
        Value::String(s) => text(s).into_iter().collect(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => text(part["text"].as_str().unwrap_or_default()),
                Some("image_url") => image_block(part["image_url"]["url"].as_str()?),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `data:<media type>;base64,<data>` → a base64 image block.
fn image_block(url: &str) -> Option<Value> {
    let (media_type, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    Some(
        json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}}),
    )
}

/// History → (`system` blocks, `messages`). `wire` is `wire_messages(messages)`,
/// index-aligned with `messages` (images already expanded or replaced by
/// notes). Consecutive messages of the same role are merged, so tool results
/// of one batch form a single user turn as the API expects. Thinking blocks
/// are replayed only when this request has thinking on.
fn convert_messages(
    messages: &[Message],
    wire: Vec<Value>,
    thinking: bool,
) -> (Vec<Value>, Vec<Value>) {
    let mut system = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    for (message, wire) in messages.iter().zip(wire) {
        let (role, blocks) = match message.role.as_str() {
            "system" => {
                system.extend(content_blocks(&wire["content"]));
                continue;
            }
            "tool" => (
                "user",
                vec![json!({
                    "type": "tool_result",
                    "tool_use_id": message.tool_call_id.clone().unwrap_or_default(),
                    "content": message.content.clone().unwrap_or_default(),
                })],
            ),
            "assistant" => {
                let mut blocks = Vec::new();
                if thinking {
                    if let Some(Value::Array(saved)) = message.extra.get(THINKING_KEY) {
                        blocks.extend(saved.iter().cloned());
                    }
                }
                blocks.extend(content_blocks(&wire["content"]));
                for call in &message.tool_calls {
                    // The agent already answered unparsable arguments with an
                    // error result; send an empty object so the turn stays valid.
                    let input = serde_json::from_str::<Value>(&call.function.arguments)
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| json!({}));
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.function.name,
                        "input": input,
                    }));
                }
                ("assistant", blocks)
            }
            _ => ("user", content_blocks(&wire["content"])),
        };
        if blocks.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last["role"] == role => {
                last["content"].as_array_mut().unwrap().extend(blocks);
            }
            _ => out.push(json!({"role": role, "content": blocks})),
        }
    }
    // Prompt caching is explicit in this protocol. Mark the end of the system
    // prompt (tools come before it, so they are covered too) and the end of
    // the conversation: the next request reuses everything up to there.
    // Gateways built for Claude Code accept these markers.
    let ephemeral = json!({"type": "ephemeral"});
    if let Some(block) = system.last_mut() {
        block["cache_control"] = ephemeral.clone();
    }
    if let Some(block) = out
        .last_mut()
        .and_then(|m| m["content"].as_array_mut())
        .and_then(|blocks| blocks.last_mut())
        .filter(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")))
    {
        block["cache_control"] = ephemeral;
    }
    (system, out)
}

/// Messages usage → the same object plus the OpenAI-style totals the runtime
/// reads (`prompt_tokens` counts cache reads and writes, which Anthropic
/// keeps outside `input_tokens`).
fn normalize_usage(mut usage: Map<String, Value>) -> Value {
    let n = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let prompt =
        n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
    let completion = n("output_tokens");
    if usage.is_empty() {
        return Value::Null;
    }
    usage.insert("prompt_tokens".into(), json!(prompt));
    usage.insert("completion_tokens".into(), json!(completion));
    usage.insert("total_tokens".into(), json!(prompt + completion));
    Value::Object(usage)
}

enum Block {
    Text(String),
    /// A `thinking` or `redacted_thinking` block, kept verbatim for replay.
    Thinking(Map<String, Value>),
    ToolUse {
        id: String,
        name: String,
        /// Concatenated `input_json_delta.partial_json`.
        json: String,
        /// `input` from `content_block_start` (used when no delta arrives).
        initial: Value,
    },
    /// Block types this client does not use (server tools, citations...).
    Other,
}

#[derive(Default)]
struct Accumulator {
    blocks: BTreeMap<usize, Block>,
    usage: Map<String, Value>,
    stop: Option<String>,
    started: bool,
    done: bool,
    /// Whether any answer text was emitted, to separate later text blocks.
    emitted_text: bool,
    /// Model output kept in memory; bounded by `MAX_RESPONSE_BYTES`.
    kept: usize,
}

impl Accumulator {
    fn keep(&mut self, bytes: usize) -> Result<()> {
        self.kept += bytes;
        ensure!(self.kept <= MAX_RESPONSE_BYTES, response_too_large());
        Ok(())
    }

    fn merge_usage(&mut self, usage: &Value) {
        if let Some(fields) = usage.as_object() {
            for (key, value) in fields {
                if !value.is_null() {
                    self.usage.insert(key.clone(), value.clone());
                }
            }
        }
    }

    fn start_block(
        &mut self,
        index: usize,
        block: &Value,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<()> {
        ensure!(index < 256, "流式内容块超过 256 个");
        self.keep(block.to_string().len())?;
        let entry = match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or_default().to_owned();
                self.text_started(&text, emit);
                Block::Text(text)
            }
            Some("thinking" | "redacted_thinking") => {
                let fields = block.as_object().cloned().unwrap_or_default();
                if let Some(text) = fields
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
                {
                    emit(StreamDelta::Reasoning(text));
                }
                Block::Thinking(fields)
            }
            Some("tool_use") => {
                let tools = self
                    .blocks
                    .values()
                    .filter(|b| matches!(b, Block::ToolUse { .. }))
                    .count();
                ensure!(tools < 32, "流式工具超过 32 个");
                Block::ToolUse {
                    id: block["id"].as_str().unwrap_or_default().to_owned(),
                    name: block["name"].as_str().unwrap_or_default().to_owned(),
                    json: String::new(),
                    initial: block["input"].clone(),
                }
            }
            _ => Block::Other,
        };
        self.blocks.insert(index, entry);
        Ok(())
    }

    /// Emit the start of a text block, separated from earlier answer text
    /// (text blocks around tool calls would otherwise run together).
    fn text_started(
        &mut self,
        text: &str,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) {
        if text.is_empty() {
            return;
        }
        if self.emitted_text {
            emit(StreamDelta::Text("\n\n"));
        }
        self.emitted_text = true;
        emit(StreamDelta::Text(text));
    }

    fn delta(
        &mut self,
        index: usize,
        delta: &Value,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<()> {
        let piece = |key: &str| delta[key].as_str().unwrap_or_default();
        let kind = delta["type"].as_str().unwrap_or_default();
        let size = match kind {
            "text_delta" => piece("text").len(),
            "thinking_delta" => piece("thinking").len(),
            "signature_delta" => piece("signature").len(),
            "input_json_delta" => piece("partial_json").len(),
            _ => 0,
        };
        self.keep(size)?;
        let separate = self.emitted_text;
        let Some(block) = self.blocks.get_mut(&index) else {
            bail!("模型流的内容块 {index} 未开始就收到增量");
        };
        match (kind, block) {
            ("text_delta", Block::Text(text)) => {
                let fragment = piece("text");
                if fragment.is_empty() {
                    return Ok(());
                }
                let first = text.is_empty();
                text.push_str(fragment);
                if first && separate {
                    emit(StreamDelta::Text("\n\n"));
                }
                self.emitted_text = true;
                emit(StreamDelta::Text(fragment));
            }
            ("thinking_delta", Block::Thinking(fields)) => {
                let fragment = piece("thinking");
                append(fields, "thinking", fragment);
                if !fragment.is_empty() {
                    emit(StreamDelta::Reasoning(fragment));
                }
            }
            ("signature_delta", Block::Thinking(fields)) => {
                append(fields, "signature", piece("signature"));
            }
            ("input_json_delta", Block::ToolUse { json, .. }) => {
                json.push_str(piece("partial_json"));
            }
            (_, Block::Other) => {}
            // citations_delta and future delta types carry nothing we keep.
            _ if !matches!(
                kind,
                "text_delta" | "thinking_delta" | "signature_delta" | "input_json_delta"
            ) => {}
            _ => bail!("模型流的增量类型 {kind} 与内容块不匹配"),
        }
        Ok(())
    }

    /// One SSE event's JSON. Returns whether the reply is complete.
    fn event(
        &mut self,
        data: &str,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<bool> {
        let value: Value = serde_json::from_str(data).context("无效的流式 JSON")?;
        let index = || -> Result<usize> {
            Ok(value["index"].as_u64().context("流式内容块缺少 index")? as usize)
        };
        match value["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let message = &value["message"];
                if let Some(role) = message["role"].as_str() {
                    ensure!(role == "assistant", "流式消息不是 assistant");
                }
                self.started = true;
                self.merge_usage(&message["usage"]);
            }
            "content_block_start" => self.start_block(index()?, &value["content_block"], emit)?,
            "content_block_delta" => self.delta(index()?, &value["delta"], emit)?,
            "content_block_stop" | "ping" => {}
            "message_delta" => {
                if let Some(stop) = value["delta"]["stop_reason"].as_str() {
                    self.stop = Some(stop.into());
                }
                self.merge_usage(&value["usage"]);
            }
            "message_stop" => self.done = true,
            "error" => return Err(stream_error(&value["error"])),
            // Unknown event types are allowed by the protocol's versioning policy.
            _ => {}
        }
        Ok(self.done)
    }

    /// A whole non-streamed Messages response.
    fn from_response(value: &Value) -> Result<Self> {
        ensure!(
            value["type"] == "message" || value.get("content").is_some(),
            "模型响应不是 Messages 格式"
        );
        if let Some(role) = value["role"].as_str() {
            ensure!(role == "assistant", "模型返回的 role 必须为 assistant");
        }
        let mut acc = Self {
            started: true,
            done: true,
            stop: value["stop_reason"].as_str().map(str::to_owned),
            ..Self::default()
        };
        acc.merge_usage(&value["usage"]);
        let blocks = value["content"]
            .as_array()
            .context("模型响应缺少 content")?;
        for (index, block) in blocks.iter().enumerate() {
            acc.start_block(index, block, &|_| {})?;
        }
        Ok(acc)
    }

    fn complete(self, streaming: bool) -> Result<Completion> {
        if !self.done && self.stop.is_none() {
            // The server closed the body cleanly but mid-reply.
            return Err(StreamInterrupted {
                message: "模型流在 message_stop 前中断，未执行本轮工具".into(),
            }
            .into());
        }
        ensure!(self.done, "模型流在 message_stop 前中断，未执行本轮工具");
        let stop = self.stop.context("模型响应缺少 stop_reason")?;
        match stop.as_str() {
            "end_turn" | "stop_sequence" | "tool_use" => {}
            "max_tokens" => return Err(OutputTruncated { streaming }.into()),
            "model_context_window_exceeded" => {
                bail!("模型未正常完成（{stop}：超出模型上下文窗口），未执行本轮工具")
            }
            other => bail!("模型未正常完成（{other}），未执行本轮工具"),
        }
        let mut content = String::new();
        let mut thinking = Vec::new();
        let mut calls = Vec::new();
        for block in self.blocks.into_values() {
            match block {
                Block::Text(text) if !text.is_empty() => {
                    if !content.is_empty() {
                        content.push_str("\n\n");
                    }
                    content.push_str(&text);
                }
                Block::Thinking(fields) => thinking.push(Value::Object(fields)),
                Block::ToolUse {
                    id,
                    name,
                    json,
                    initial,
                } => {
                    ensure!(
                        !id.is_empty() && !name.is_empty(),
                        "模型返回的工具缺少 id 或 name"
                    );
                    let arguments = if !json.is_empty() {
                        json
                    } else if initial.is_object() {
                        initial.to_string()
                    } else {
                        "{}".into()
                    };
                    calls.push(ToolCall {
                        id,
                        kind: "function".into(),
                        function: FunctionCall { name, arguments },
                    });
                }
                _ => {}
            }
        }
        ensure!(
            stop != "tool_use" || !calls.is_empty(),
            "模型返回 tool_use 结束标识但未提供工具"
        );
        let mut extra = Map::new();
        if !thinking.is_empty() {
            extra.insert(THINKING_KEY.into(), Value::Array(thinking));
        }
        Ok(Completion {
            message: Message {
                role: "assistant".into(),
                content: (!content.is_empty()).then_some(content),
                tool_calls: calls,
                tool_call_id: None,
                images: Vec::new(),
                extra,
            },
            usage: normalize_usage(self.usage),
        })
    }
}

fn append(fields: &mut Map<String, Value>, key: &str, fragment: &str) {
    match fields.get_mut(key) {
        Some(Value::String(text)) => text.push_str(fragment),
        _ => {
            fields.insert(key.into(), json!(fragment));
        }
    }
}

/// An `error` event inside a stream. Overload and internal errors are
/// transient, so they are typed as interruptions the agent may retry.
fn stream_error(error: &Value) -> anyhow::Error {
    let kind = error["type"].as_str().unwrap_or("error");
    let message = crate::tools::truncate(error["message"].as_str().unwrap_or_default(), 500);
    let text = format!("模型流返回错误 {kind}: {message}");
    if matches!(kind, "overloaded_error" | "api_error") {
        StreamInterrupted { message: text }.into()
    } else {
        anyhow::anyhow!(text)
    }
}

impl AnthropicMessages {
    async fn send(
        &self,
        body: Value,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<Completion> {
        let streaming = body["stream"] == true;
        let mut sent = self.http.post(&self.config.endpoint(), &body).await?;
        if !sent.sse {
            let bytes = self.http.read_body(&mut sent.response).await?;
            if !sent.status.is_success() {
                return Err(self.http.status_error(sent.status, &bytes));
            }
            let value: Value = serde_json::from_slice(&bytes).context("模型未返回有效 JSON")?;
            return Accumulator::from_response(&value)?.complete(false);
        }
        let mut acc = Accumulator::default();
        self.http
            .read_sse(&mut sent.response, |data| acc.event(data, emit))
            .await?;
        acc.complete(streaming)
    }
}

#[async_trait]
impl ModelProvider for AnthropicMessages {
    async fn complete_streaming(
        &self,
        messages: &[Message],
        tools: &[Value],
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<Completion> {
        let mut body = self.request_body(messages, tools);
        if self.config.streaming {
            body["stream"] = json!(true);
        }
        self.send(body, emit).await
    }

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
        self.complete_streaming(messages, tools, &text).await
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
        let body = self.request_body_with(messages, tools, options);
        self.send(body, &|_| {}).await
    }

    fn supports_images(&self) -> bool {
        self.config.supports_images()
    }

    fn context_window(&self) -> Option<usize> {
        self.config.context_window()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(extra: Value) -> AnthropicMessages {
        let config = ProviderConfig {
            protocol: Protocol::Anthropic,
            base_url: "https://api.example.com/anthropic".into(),
            model: "m1".into(),
            models: Vec::new(),
            streaming: true,
            api_key_env: "K".into(),
            extra_body: extra.as_object().cloned().unwrap_or_default(),
            vision_models: Some(vec!["*".into()]),
            context_window: None,
            auth_header: None,
            headers: Default::default(),
        };
        AnthropicMessages::new(config, "secret".into(), 5).unwrap()
    }

    fn call(id: &str, name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: FunctionCall {
                name: name.into(),
                arguments: args.into(),
            },
        }
    }

    fn history() -> Vec<Message> {
        let mut assistant = Message::text("assistant", "我先看看");
        assistant.tool_calls = vec![
            call("t1", "read_file", r#"{"path":"a.rs"}"#),
            call("t2", "read_file", "{broken"),
        ];
        assistant.extra.insert(
            THINKING_KEY.into(),
            json!([{"type":"thinking","thinking":"想","signature":"sig"}]),
        );
        vec![
            Message::text("system", "sys"),
            Message::text("user", "读文件"),
            assistant,
            Message::tool("t1", "内容".into()),
            Message::tool("t2", "错误".into()),
            Message::text("user", "继续"),
        ]
    }

    #[test]
    fn history_becomes_alternating_messages_with_system_tools_and_cache_marks() {
        let tool = json!({"type":"function","function":{"name":"read_file","description":"读","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}});
        let body = provider(json!({})).request_body(&history(), &[tool]);
        assert_eq!(body["model"], "m1");
        assert_eq!(body["max_tokens"], DEFAULT_MAX_TOKENS);
        assert_eq!(
            body["system"],
            json!([{"type":"text","text":"sys","cache_control":{"type":"ephemeral"}}])
        );
        assert_eq!(
            body["tools"],
            json!([{"name":"read_file","description":"读","input_schema":{"type":"object","properties":{"path":{"type":"string"}}}}])
        );
        assert_eq!(body["tool_choice"], json!({"type":"auto"}));
        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<_> = messages
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
        // Thinking is off for this request: saved thinking blocks are not replayed.
        assert_eq!(
            messages[1]["content"],
            json!([
                {"type":"text","text":"我先看看"},
                {"type":"tool_use","id":"t1","name":"read_file","input":{"path":"a.rs"}},
                {"type":"tool_use","id":"t2","name":"read_file","input":{}},
            ])
        );
        // Both results and the next user text form one user turn.
        let last = messages[2]["content"].as_array().unwrap();
        assert_eq!(
            last[0],
            json!({"type":"tool_result","tool_use_id":"t1","content":"内容"})
        );
        assert_eq!(last[1]["tool_use_id"], "t2");
        assert_eq!(
            last[2],
            json!({"type":"text","text":"继续","cache_control":{"type":"ephemeral"}})
        );
        assert!(body.get("stream_options").is_none());
    }

    #[test]
    fn thinking_blocks_are_replayed_only_when_thinking_is_on() {
        let thinking =
            json!({"thinking":{"type":"enabled","budget_tokens":4000},"max_tokens":16000});
        let p = provider(thinking);
        let body = p.request_body(&history(), &[]);
        assert_eq!(body["max_tokens"], 16000);
        assert_eq!(
            body["messages"][1]["content"][0],
            json!({"type":"thinking","thinking":"想","signature":"sig"})
        );
        // Internal requests (summaries) turn thinking off and set their own limit.
        let options = RequestOptions {
            disable_thinking: true,
            max_output_tokens: Some(2048),
            ..Default::default()
        };
        let body = p.request_body_with(&history(), &[], &options);
        assert_eq!(body["thinking"], json!({"type":"disabled"}));
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(body["messages"][1]["content"][0]["type"], "text");
        assert!(!body.to_string().contains("sig"));
    }

    #[test]
    fn images_become_base64_blocks() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let image = crate::image::ImageRef::from_bytes("a.png", png.clone()).unwrap();
        let body = provider(json!({}))
            .request_body(&[Message::user_with_images("看图", vec![image])], &[]);
        let content = &body["messages"][0]["content"];
        assert_eq!(content[0], json!({"type":"text","text":"看图"}));
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], crate::image::base64(&png));
    }

    fn feed(events: &[Value]) -> (Result<Completion>, Vec<String>) {
        let seen = std::sync::Mutex::new(Vec::new());
        let emit = |delta: StreamDelta| {
            seen.lock().unwrap().push(match delta {
                StreamDelta::Text(t) => format!("T:{t}"),
                StreamDelta::Reasoning(r) => format!("R:{r}"),
            })
        };
        let mut acc = Accumulator::default();
        for event in events {
            if let Err(error) = acc.event(&event.to_string(), &emit) {
                return (Err(error), seen.into_inner().unwrap());
            }
        }
        (acc.complete(true), seen.into_inner().unwrap())
    }

    fn tool_stream(stop: bool) -> Vec<Value> {
        let mut events = vec![
            json!({"type":"message_start","message":{"role":"assistant","usage":{"input_tokens":10,"cache_read_input_tokens":90,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"先读"}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"ping"}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"好的"}}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu1","name":"write_file","input":{}}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"x\"}"}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":30}}),
        ];
        if stop {
            events.push(json!({"type":"message_stop"}));
        }
        events
    }

    #[test]
    fn streamed_tool_use_keeps_thinking_with_signature_and_usage() {
        let (result, seen) = feed(&tool_stream(true));
        assert_eq!(seen, ["R:先读", "T:好的"]);
        let completion = result.unwrap();
        let message = completion.message;
        assert_eq!(message.content.as_deref(), Some("好的"));
        assert_eq!(message.tool_calls[0].id, "tu1");
        assert_eq!(message.tool_calls[0].function.arguments, r#"{"path":"x"}"#);
        assert_eq!(
            message.extra[THINKING_KEY],
            json!([{"type":"thinking","thinking":"先读","signature":"abc"}])
        );
        assert_eq!(completion.usage["prompt_tokens"], 100);
        assert_eq!(completion.usage["completion_tokens"], 30);
        let cache = PromptCache::from_usage(&completion.usage).unwrap();
        assert_eq!((cache.prompt_tokens, cache.cached_tokens), (100, 90));
    }

    #[test]
    fn incomplete_or_truncated_streams_never_yield_tools() {
        // Stop reason seen but no message_stop: not complete.
        let (result, _) = feed(&tool_stream(false));
        assert!(result.unwrap_err().to_string().contains("message_stop"));
        // Body ended before any stop reason: a typed, retryable interruption.
        let (result, _) = feed(&tool_stream(true)[..9]);
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<StreamInterrupted>()
                .is_some()
        );
        let truncated = [
            json!({"type":"message_start","message":{"role":"assistant","usage":{}}}),
            json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"}}),
            json!({"type":"message_stop"}),
        ];
        let (result, _) = feed(&truncated);
        assert_eq!(
            result.unwrap_err().downcast_ref::<OutputTruncated>(),
            Some(&OutputTruncated { streaming: true })
        );
        let overloaded =
            [json!({"type":"error","error":{"type":"overloaded_error","message":"busy"}})];
        let (result, _) = feed(&overloaded);
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<StreamInterrupted>()
                .is_some()
        );
        let invalid =
            [json!({"type":"error","error":{"type":"invalid_request_error","message":"bad"}})];
        let (result, _) = feed(&invalid);
        let error = result.unwrap_err();
        assert!(error.downcast_ref::<StreamInterrupted>().is_none());
        assert!(error.to_string().contains("invalid_request_error"));
    }

    #[test]
    fn separate_text_blocks_are_separated() {
        let events = [
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"一"}}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"二"}}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
            json!({"type":"message_stop"}),
        ];
        let (result, seen) = feed(&events);
        assert_eq!(seen, ["T:一", "T:\n\n", "T:二"]);
        assert_eq!(result.unwrap().message.content.as_deref(), Some("一\n\n二"));
    }

    #[test]
    fn non_streamed_response_is_parsed_with_the_same_rules() {
        let value = json!({"type":"message","role":"assistant","content":[
            {"type":"thinking","thinking":"t","signature":"s"},
            {"type":"text","text":"答"},
            {"type":"tool_use","id":"a","name":"read_file","input":{"path":"x"}}
        ],"stop_reason":"tool_use","usage":{"input_tokens":5,"output_tokens":2}});
        let completion = Accumulator::from_response(&value)
            .unwrap()
            .complete(false)
            .unwrap();
        assert_eq!(completion.message.content.as_deref(), Some("答"));
        assert_eq!(
            completion.message.tool_calls[0].function.arguments,
            r#"{"path":"x"}"#
        );
        assert_eq!(completion.usage["prompt_tokens"], 5);
        let mut value = value;
        value["stop_reason"] = json!("max_tokens");
        let error = Accumulator::from_response(&value)
            .unwrap()
            .complete(false)
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<OutputTruncated>(),
            Some(&OutputTruncated { streaming: false })
        );
    }

    #[test]
    fn openai_requests_never_carry_anthropic_thinking() {
        let mut message = Message::text("assistant", "x");
        message
            .extra
            .insert(THINKING_KEY.into(), json!([{"type":"thinking"}]));
        message
            .extra
            .insert("reasoning_content".into(), json!("kept"));
        let wire = wire_messages(&[message], false);
        assert!(wire[0].get(THINKING_KEY).is_none());
        assert_eq!(wire[0]["reasoning_content"], "kept");
    }
}
