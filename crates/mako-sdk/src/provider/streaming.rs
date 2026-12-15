use super::*;
use std::collections::BTreeMap;
#[derive(Default)]
struct Accumulator {
    content: String,
    extra: Map<String, Value>,
    calls: BTreeMap<usize, ToolCall>,
    finish: Option<String>,
    usage: Value,
    done: bool,
    /// Bytes of model output kept in memory (text, reasoning, tool arguments,
    /// other extra fields). This is what `MAX_RESPONSE_BYTES` bounds, not the
    /// SSE bytes on the wire: each token arrives wrapped in a ~200-byte JSON
    /// envelope, so wire bytes are 50-100x the content.
    kept: usize,
}
impl Accumulator {
    fn event(
        &mut self,
        data: &str,
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<()> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let value: Value = serde_json::from_str(data).context("无效的流式 JSON")?;
        ensure!(value.get("error").is_none(), "流式响应包含 API 错误");
        if !value["usage"].is_null() {
            self.usage = value["usage"].clone();
        }
        let Some(choice) = value["choices"].as_array().and_then(|a| a.first()) else {
            return Ok(());
        };
        // Older Moonshot streams put the final usage inside the choice.
        if self.usage.is_null() && !choice["usage"].is_null() {
            self.usage = choice["usage"].clone();
        }
        if let Some(finish) = choice["finish_reason"].as_str() {
            self.finish = Some(finish.into());
        }
        let delta = &choice["delta"];
        if let Some(role) = delta["role"].as_str() {
            ensure!(role == "assistant", "流式消息不是 assistant");
        }
        // Some providers (e.g. Qwen) send `"content": ""` in every reasoning chunk.
        // An empty fragment is not the start of the answer: do not report it.
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.keep(text.len())?;
            self.content.push_str(text);
            emit(StreamDelta::Text(text));
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for part in calls {
                let index = part["index"].as_u64().context("流式工具缺少 index")? as usize;
                ensure!(index < 32, "流式工具超过 32 个");
                let function = &part["function"];
                self.keep(
                    [&part["id"], &function["name"], &function["arguments"]]
                        .iter()
                        .filter_map(|v| v.as_str())
                        .map(str::len)
                        .sum(),
                )?;
                let call = self.calls.entry(index).or_insert_with(|| ToolCall {
                    id: String::new(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: String::new(),
                        arguments: String::new(),
                    },
                });
                if let Some(id) = part["id"].as_str() {
                    call.id.push_str(id);
                }
                if let Some(kind) = part["type"].as_str() {
                    ensure!(kind == "function", "不支持的流式工具类型");
                }
                if let Some(name) = part["function"]["name"].as_str() {
                    call.function.name.push_str(name);
                }
                if let Some(args) = part["function"]["arguments"].as_str() {
                    call.function.arguments.push_str(args);
                }
            }
        }
        if let Some(fields) = delta.as_object() {
            for (key, value) in fields {
                if matches!(key.as_str(), "role" | "content" | "tool_calls") || value.is_null() {
                    continue;
                }
                self.keep(match value {
                    Value::String(text) => text.len(),
                    other => other.to_string().len(),
                })?;
                if let ("reasoning_content" | "reasoning", Some(text)) =
                    (key.as_str(), value.as_str().filter(|t| !t.is_empty()))
                {
                    emit(StreamDelta::Reasoning(text));
                }
                if let (Some(Value::String(previous)), Some(text)) =
                    (self.extra.get_mut(key), value.as_str())
                {
                    previous.push_str(text);
                } else {
                    self.extra.insert(key.clone(), value.clone());
                }
            }
        }
        Ok(())
    }
    fn keep(&mut self, bytes: usize) -> Result<()> {
        self.kept += bytes;
        ensure!(self.kept <= MAX_RESPONSE_BYTES, response_too_large());
        Ok(())
    }
    fn complete(self) -> Result<Completion> {
        if !self.done && self.finish.is_none() {
            // The server closed the body cleanly but mid-reply.
            return Err(StreamInterrupted {
                message: "模型流在 [DONE] 前中断，未执行本轮工具".into(),
            }
            .into());
        }
        ensure!(self.done, "模型流在 [DONE] 前中断，未执行本轮工具");
        let finish = self.finish.context("模型流缺少 finish_reason")?;
        if finish == "length" {
            return Err(OutputTruncated { streaming: true }.into());
        }
        ensure!(
            matches!(finish.as_str(), "stop" | "tool_calls"),
            "模型流未正常完成（{finish}），未执行本轮工具"
        );
        ensure!(
            finish != "tool_calls" || !self.calls.is_empty(),
            "流式工具结果为空"
        );
        Ok(Completion {
            message: Message {
                role: "assistant".into(),
                content: if self.content.is_empty() {
                    None
                } else {
                    Some(self.content)
                },
                tool_calls: self.calls.into_values().collect(),
                tool_call_id: None,
                images: Vec::new(),
                extra: self.extra,
            },
            usage: self.usage,
        })
    }
}
impl OpenAiCompatible {
    pub(super) async fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[Value],
        emit: &(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync),
    ) -> Result<Completion> {
        if !self.config.streaming {
            return self.complete(messages, tools).await;
        }
        let endpoint = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let mut body = self.request_body(messages, tools);
        body["stream"] = json!(true);
        // OpenAI-compatible streams carry no usage (and so no cache hits)
        // unless asked. `extra_body.stream_options` overrides this.
        if body.get("stream_options").is_none() {
            body["stream_options"] = json!({"include_usage": true});
        }
        for attempt in 0..3u32 {
            let mut response = self
                .client
                .post(&endpoint)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| self.send_error(e, "模型连接失败："))?;
            let status = response.status();
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < 2 {
                let delay = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(1 << attempt)
                    .min(30);
                tokio::time::sleep(Duration::from_secs(delay)).await;
                continue;
            }
            let sse = status.is_success()
                && response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|s| s.contains("text/event-stream"));
            let mut all = Vec::new();
            let mut pending = Vec::new();
            let mut event = String::new();
            let mut acc = Accumulator::default();
            let mut wire = 0usize;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| self.body_error(e, "读取模型流失败: "))?
            {
                // Runaway guard only: memory is bounded by `kept` and the event
                // buffers below, not by the raw byte count.
                wire += chunk.len();
                ensure!(
                    wire <= MAX_STREAM_WIRE_BYTES,
                    "模型流超过 {} MiB，已中止",
                    MAX_STREAM_WIRE_BYTES >> 20
                );
                if !sse {
                    ensure!(
                        all.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                        response_too_large()
                    );
                    all.extend_from_slice(&chunk);
                    continue;
                }
                pending.extend_from_slice(&chunk);
                ensure!(
                    pending.len() + event.len() <= MAX_RESPONSE_BYTES,
                    "单个流式事件超过 {} MiB",
                    MAX_RESPONSE_BYTES >> 20
                );
                while let Some(index) = pending.iter().position(|b| *b == b'\n') {
                    let bytes = pending.drain(..=index).collect::<Vec<_>>();
                    let line = std::str::from_utf8(&bytes)?.trim_end_matches(['\n', '\r']);
                    if line.is_empty() {
                        if !event.is_empty() {
                            acc.event(event.trim_end(), emit)?;
                            event.clear();
                        }
                    } else if let Some(data) = line.strip_prefix("data:") {
                        event.push_str(data.strip_prefix(' ').unwrap_or(data));
                        event.push('\n');
                    }
                }
                if acc.done {
                    break;
                }
            }
            if !status.is_success() {
                bail!(
                    "模型 API HTTP {}: {}",
                    status.as_u16(),
                    crate::tools::truncate(&self.redact(&String::from_utf8_lossy(&all)), 2000)
                );
            }
            if sse {
                return acc.complete();
            }
            // Some compatible services ignore stream:true and send ordinary JSON.
            return parse_completion(serde_json::from_slice(&all).context("模型未返回有效 JSON")?);
        }
        unreachable!()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments_preserve_tools_and_thinking_but_incomplete_stream_cannot_execute() {
        let mut a = Accumulator::default();
        a.event(r#"{"choices":[{"delta":{"role":"assistant","reasoning_content":"opaque","tool_calls":[{"index":0,"id":"a","function":{"name":"write_file","arguments":"{\"path\":"}}]}}]}"#,&|_|{}).unwrap();
        a.event(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]},"finish_reason":"tool_calls"}]}"#,&|_|{}).unwrap();
        assert!(a.complete().is_err());
        let mut a = Accumulator::default();
        a.event(
            r#"{"choices":[{"delta":{"content":"你好"},"finish_reason":"stop"}]}"#,
            &|_| {},
        )
        .unwrap();
        a.event("[DONE]", &|_| {}).unwrap();
        assert_eq!(
            a.complete().unwrap().message.content.as_deref(),
            Some("你好")
        );
    }

    #[test]
    fn reasoning_is_streamed_separately_and_still_kept_for_replay() {
        let seen = std::sync::Mutex::new(Vec::new());
        let emit = |delta: StreamDelta| {
            seen.lock().unwrap().push(match delta {
                StreamDelta::Text(t) => format!("T:{t}"),
                StreamDelta::Reasoning(r) => format!("R:{r}"),
            })
        };
        let mut a = Accumulator::default();
        for data in [
            r#"{"choices":[{"delta":{"role":"assistant","reasoning_content":"先看"}}]}"#,
            // Qwen style: an empty answer fragment rides along with each reasoning chunk.
            r#"{"choices":[{"delta":{"content":"","reasoning_content":"文件"}}]}"#,
            r#"{"choices":[{"delta":{"content":"","reasoning_content":""}}]}"#,
            r#"{"choices":[{"delta":{"content":"答案"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ] {
            a.event(data, &emit).unwrap();
        }
        assert_eq!(*seen.lock().unwrap(), ["R:先看", "R:文件", "T:答案"]);
        let message = a.complete().unwrap().message;
        assert_eq!(message.extra["reasoning_content"], "先看文件");
        assert_eq!(message.content.as_deref(), Some("答案"));
    }

    #[test]
    fn limit_counts_kept_output_not_the_sse_envelope() {
        // 20 MiB of DeepSeek-style chunks whose content is one byte each:
        // the old wire-byte limit failed here, the content is only ~100 KB.
        let chunk = r#"{"id":"0c6a5e1f-4a1d-4b8e-9f2a-3c1d2e3f4a5b","object":"chat.completion.chunk","created":1765720000,"model":"deepseek-flash","system_fingerprint":"fp_a1b2c3d4e5_prod0820_fp8_kvcache","choices":[{"index":0,"delta":{"content":"x"},"logprobs":null,"finish_reason":null}],"usage":null}"#;
        let mut a = Accumulator::default();
        let mut wire = 0;
        while wire < 20 << 20 {
            a.event(chunk, &|_| {}).unwrap();
            wire += chunk.len() + 8;
        }
        assert!(a.content.len() < 200_000);
        // Output itself is still bounded: text, reasoning and tool arguments together.
        let mut a = Accumulator::default();
        let half = "y".repeat(MAX_RESPONSE_BYTES / 2);
        let reasoning = json!({"choices":[{"delta":{"reasoning_content":half}}]}).to_string();
        a.event(&reasoning, &|_| {}).unwrap();
        let args = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"write_file","arguments":half}}]}}]}).to_string();
        let error = a.event(&args, &|_| {}).unwrap_err().to_string();
        assert!(error.contains("模型响应内容超过 16 MiB"), "{error}");
    }

    #[test]
    fn length_finish_is_a_typed_truncation() {
        let mut a = Accumulator::default();
        a.event(
            r#"{"choices":[{"delta":{"content":"写到一半"},"finish_reason":"length"}]}"#,
            &|_| {},
        )
        .unwrap();
        a.event("[DONE]", &|_| {}).unwrap();
        let error = a.complete().unwrap_err();
        assert_eq!(
            error.downcast_ref::<OutputTruncated>(),
            Some(&OutputTruncated { streaming: true })
        );
        assert!(error.to_string().contains("length"));
        let error = parse_completion(json!({"choices":[{"finish_reason":"length","message":{"role":"assistant","content":"半"}}]})).unwrap_err();
        assert_eq!(
            error.downcast_ref::<OutputTruncated>(),
            Some(&OutputTruncated { streaming: false })
        );
    }

    #[test]
    fn usage_arrives_in_a_trailing_chunk_without_choices() {
        // DeepSeek/DashScope with include_usage: every chunk carries "usage": null,
        // then a final chunk has empty choices and the totals.
        let mut a = Accumulator::default();
        for data in [
            r#"{"choices":[{"delta":{"role":"assistant","content":"好"}}],"usage":null}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":null}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":3019,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":2048}}}"#,
            "[DONE]",
        ] {
            a.event(data, &|_| {}).unwrap();
        }
        let usage = a.complete().unwrap().usage;
        assert_eq!(PromptCache::from_usage(&usage).unwrap().cached_tokens, 2048);
        // Older Moonshot: usage inside the final choice.
        let mut a = Accumulator::default();
        a.event(
            r#"{"choices":[{"delta":{"content":"x"},"finish_reason":"stop","usage":{"prompt_tokens":10,"cached_tokens":8}}]}"#,
            &|_| {},
        )
        .unwrap();
        a.event("[DONE]", &|_| {}).unwrap();
        assert_eq!(a.complete().unwrap().usage["cached_tokens"], 8);
    }
}
