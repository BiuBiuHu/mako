//! Context compaction. Design and rationale: docs/context-compaction/04-engineering/technical-design.md
use super::*;
use mako_sdk::provider::{OutputTruncated, RequestOptions};

/// Compact automatically once the estimate reaches this share of `context_budget()`.
pub(crate) const COMPACT_RATIO: f64 = 0.8;
/// Automatic compactions allowed per task before falling back to the hard limit.
pub(crate) const MAX_AUTO_COMPACTIONS: usize = 3;
/// The most recent tool results are always kept verbatim.
const KEEP_RECENT_TOOL_RESULTS: usize = 8;
/// Older tool results above this size are replaced with a short stub.
const PRUNE_MIN_BYTES: usize = 1000;
const PRUNE_HEAD_CHARS: usize = 400;
/// Share of the token budget kept as verbatim tail when summarizing.
const TAIL_RATIO: f64 = 0.3;
/// Per-message cap when rendering old messages for the summarizer.
const SUMMARY_MESSAGE_CHARS: usize = 2000;

const SUMMARY_PROMPT: &str = "You compress the earlier part of a coding agent's conversation so the agent can continue the same task with a much smaller context.\n\
Write the summary in the user's language. Be factual and specific; never invent results. Keep, in this order:\n\
1. The user's requests and constraints, close to their original wording.\n\
2. Decisions made and why.\n\
3. Files read, created or changed (relative paths) and what changed.\n\
4. Commands run and their outcomes, especially failures and error messages.\n\
5. Current progress and the remaining steps.\n\
Omit greetings, tool call mechanics and content that was superseded. Output only the summary.";

/// Added to the prompt on the retry after a truncated summary.
const SUMMARY_RETRY_NOTE: &str = "\nYour previous summary was cut off by the output limit. This time cover less history and stay under about 2000 words.";

/// Output limit for the summary request. A summary is a few thousand tokens;
/// the headroom covers models that cannot turn thinking off.
pub(crate) const SUMMARY_MAX_OUTPUT_TOKENS: u32 = 32_768;

const SUMMARY_HEADER: &str = "[以下是此前对话的自动摘要；完整原文已归档。请基于它继续当前任务。]";

/// Estimated token count from serialized bytes. CJK text is ~3 bytes per token in
/// UTF-8; ASCII is ~4, so this overestimates English and compacts slightly early.
pub(crate) fn estimate_tokens(bytes: usize) -> usize {
    bytes.div_ceil(3)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompactionReport {
    pub before_tokens: usize,
    pub after_tokens: usize,
    pub pruned_tool_results: usize,
    pub summarized_messages: usize,
    pub manual: bool,
}

impl Agent {
    /// Tokens the next request is expected to use: the provider's own count from the
    /// last call plus an estimate for messages appended since, or a full estimate.
    pub(crate) fn estimated_tokens(&self, definitions: &[Value]) -> Result<usize> {
        if let Some((tokens, count)) = self.last_prompt {
            if count <= self.session.messages.len() {
                let added = &self.session.messages[count..];
                let bytes = serde_json::to_vec(added)?.len();
                return Ok(tokens + estimate_tokens(bytes) + image_tokens(added));
            }
        }
        Ok(estimate_tokens(
            serde_json::to_vec(&self.session.messages)?.len()
                + serde_json::to_vec(definitions)?.len(),
        ) + image_tokens(&self.session.messages))
    }

    pub(crate) fn compact_threshold(&self) -> usize {
        (self.context_budget() as f64 * COMPACT_RATIO) as usize
    }

    /// Record the provider-reported prompt size for the request that just completed.
    pub(crate) fn record_usage(&mut self, usage: &Value, sent_messages: usize) {
        self.last_prompt = usage["prompt_tokens"]
            .as_u64()
            .or_else(|| usage["input_tokens"].as_u64())
            .map(|tokens| (tokens as usize, sent_messages));
        self.cache.record(usage);
    }

    /// Compact the conversation. Automatic runs stop after pruning when that is
    /// enough; manual runs (`/compact`) always summarize.
    pub(crate) async fn compact(
        &mut self,
        definitions: &[Value],
        focus: Option<&str>,
        manual: bool,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Result<CompactionReport> {
        self.pre_compact_hooks(manual, focus, cancellation, emit)
            .await?;
        let before_tokens = self.estimated_tokens(definitions)?;
        let original = self.session.clone();
        let mut candidate = original.clone();

        let pruned_tool_results = prune_tool_results(&mut candidate.messages);
        let pruned_tokens = estimate_tokens(
            serde_json::to_vec(&candidate.messages)?.len() + serde_json::to_vec(definitions)?.len(),
        );
        let mut summarized_messages = 0;
        if manual || pruned_tokens >= self.compact_threshold() {
            let tail_budget = (self.context_budget() as f64 * TAIL_RATIO) as usize * 3;
            if let Some(cut) = cut_point(&candidate.messages, tail_budget) {
                let (summary, cut) = self
                    .summarize(&candidate.messages, cut, focus, cancellation)
                    .await?;
                summarized_messages = cut - 1;
                let summary = format!("{SUMMARY_HEADER}\n\n{}", summary.trim());
                let mut tail = candidate.messages.split_off(cut);
                candidate.messages.truncate(1);
                if tail.first().is_some_and(|m| m.role == "user") {
                    let first = &mut tail[0];
                    let rest = first.content.take().unwrap_or_default();
                    first.content = Some(format!("{summary}\n\n---\n\n{rest}"));
                } else {
                    candidate.messages.push(Message::text("user", summary));
                }
                candidate.messages.extend(tail);
            }
        }
        if pruned_tool_results == 0 && summarized_messages == 0 {
            // Nothing could be removed; leave the session untouched.
            return Ok(CompactionReport {
                before_tokens,
                after_tokens: before_tokens,
                manual,
                ..Default::default()
            });
        }
        candidate.validate()?;
        if let Some(path) = &self.session_path {
            original.save(&archive_path(path))?;
        }
        self.session = candidate;
        self.last_prompt = None;
        self.checkpoint()?;
        let report = CompactionReport {
            before_tokens,
            after_tokens: self.estimated_tokens(definitions)?,
            pruned_tool_results,
            summarized_messages,
            manual,
        };
        emit(ProgressEvent::ContextCompacted {
            report: report.clone(),
        });
        Ok(report)
    }

    /// Summarize `messages[1..cut]`. Returns the summary and the cut it covers.
    ///
    /// The request turns thinking off and sets its own output limit: reasoning
    /// tokens count toward the limit, and a long history can make the model
    /// think until it runs out before writing the summary. If the summary is
    /// still cut off (`finish_reason: "length"`), retry once over roughly the
    /// older half of that range, asking for a shorter summary; the newer half
    /// then stays verbatim in the tail.
    async fn summarize(
        &self,
        messages: &[Message],
        cut: usize,
        focus: Option<&str>,
        cancellation: &CancellationToken,
    ) -> Result<(String, usize)> {
        let mut cut = cut;
        let mut retry = false;
        loop {
            let transcript = render_transcript(&messages[1..cut], self.context_budget() / 2 * 3);
            let mut prompt = SUMMARY_PROMPT.to_owned();
            if let Some(focus) = focus.filter(|f| !f.trim().is_empty()) {
                prompt.push_str(&format!("\nThe user asked to focus on: {}", focus.trim()));
            }
            if retry {
                prompt.push_str(SUMMARY_RETRY_NOTE);
            }
            let request = [
                Message::text("system", prompt),
                Message::text("user", transcript),
            ];
            let options = RequestOptions {
                disable_thinking: true,
                max_output_tokens: Some(SUMMARY_MAX_OUTPUT_TOKENS),
                ..RequestOptions::default()
            };
            let response = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(Cancelled.into()),
                response = self.provider.complete_with_options(&request, &[], &options) => response,
            };
            let completion = match response {
                Ok(completion) => completion,
                Err(error) if !retry && error.downcast_ref::<OutputTruncated>().is_some() => {
                    match retry_cut(messages, cut) {
                        Some(smaller) => {
                            cut = smaller;
                            retry = true;
                            continue;
                        }
                        None => {
                            return Err(error.context("上下文压缩：生成摘要失败，会话保持不变"));
                        }
                    }
                }
                Err(error) if retry => {
                    return Err(error.context(
                        "上下文压缩：缩小范围重试后摘要仍未完成，会话保持不变；可用 /compact 手动重试或换模型",
                    ));
                }
                Err(error) => return Err(error.context("上下文压缩：生成摘要失败，会话保持不变")),
            };
            let summary = completion
                .message
                .content
                .filter(|s| !s.trim().is_empty())
                .context("上下文压缩：模型返回空摘要，会话保持不变")?;
            return Ok((summary, cut));
        }
    }

    /// Handle `/compact [focus]`: summarize without adding a user turn.
    pub(crate) async fn manual_compact(
        &mut self,
        focus: &str,
        definitions: &[Value],
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Result<RunResult> {
        let report = self
            .compact(definitions, Some(focus), true, cancellation, emit)
            .await?;
        let text = if report.pruned_tool_results == 0 && report.summarized_messages == 0 {
            "上下文已经很短，无需压缩。".to_owned()
        } else {
            format!(
                "已压缩上下文：约 {} → {} token（裁剪 {} 条工具输出，摘要 {} 条消息）。",
                report.before_tokens,
                report.after_tokens,
                report.pruned_tool_results,
                report.summarized_messages
            )
        };
        Ok(RunResult {
            text,
            ..RunResult::default()
        })
    }
}

/// Replace older, large tool results with a stub; keep the most recent ones verbatim.
/// Byte-based estimates miss images (sessions store only a reference).
pub(crate) fn image_tokens(messages: &[Message]) -> usize {
    messages.iter().map(|m| m.images.len()).sum::<usize>() * mako_sdk::image::IMAGE_TOKEN_ESTIMATE
}

fn prune_tool_results(messages: &mut [Message]) -> usize {
    let tool_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role == "tool")
        .map(|(i, _)| i)
        .collect();
    let keep_from = tool_indices.len().saturating_sub(KEEP_RECENT_TOOL_RESULTS);
    let mut pruned = 0;
    for &index in &tool_indices[..keep_from] {
        let message = &mut messages[index];
        let Some(content) = &message.content else {
            continue;
        };
        if content.len() <= PRUNE_MIN_BYTES || content.starts_with("{\"pruned\":true") {
            continue;
        }
        let head: String = content.chars().take(PRUNE_HEAD_CHARS).collect();
        message.content = Some(
            json!({"pruned":true,"original_bytes":content.len(),"head":head,"note":"旧的工具输出已在上下文压缩中裁剪；需要时请重新读取。"})
                .to_string(),
        );
        pruned += 1;
    }
    pruned
}

/// First index whose suffix fits in `tail_bytes`, never splitting a tool call from its
/// results (only non-tool messages are valid cut points). Returns None when there is
/// nothing before the tail to summarize.
fn cut_point(messages: &[Message], tail_bytes: usize) -> Option<usize> {
    let sizes: Vec<usize> = messages
        .iter()
        .map(|m| serde_json::to_vec(m).map_or(0, |v| v.len()))
        .collect();
    let mut tail = 0;
    let mut best = None;
    for index in (2..messages.len()).rev() {
        tail += sizes[index];
        if messages[index].role == "tool" {
            continue;
        }
        if best.is_none() || tail <= tail_bytes {
            // Always keep at least the latest turn, even when it alone is over budget.
            best = Some(index);
        }
        if tail > tail_bytes {
            break;
        }
    }
    best
}

/// A valid cut point covering roughly the older half (by bytes) of
/// `messages[1..cut]`, for the retry after a truncated summary. None when the
/// range cannot be split (a single turn).
fn retry_cut(messages: &[Message], cut: usize) -> Option<usize> {
    let sizes: Vec<usize> = messages[..cut]
        .iter()
        .map(|m| serde_json::to_vec(m).map_or(0, |v| v.len()))
        .collect();
    let half = sizes[1..].iter().sum::<usize>() / 2;
    let mut seen = 0;
    let mut best = None;
    for index in 2..cut {
        seen += sizes[index - 1];
        if messages[index].role == "tool" {
            continue;
        }
        best = Some(index);
        if seen >= half {
            break;
        }
    }
    best
}

fn render_transcript(messages: &[Message], max_chars: usize) -> String {
    let clip = |text: &str| -> String {
        let mut out: String = text.chars().take(SUMMARY_MESSAGE_CHARS).collect();
        if text.chars().count() > SUMMARY_MESSAGE_CHARS {
            out.push_str(" …[已截断]");
        }
        out
    };
    let mut parts: Vec<String> = messages
        .iter()
        .map(|m| {
            let mut part = format!("[{}]", m.role);
            if let Some(content) = &m.content {
                part.push('\n');
                part.push_str(&clip(content));
            }
            for call in &m.tool_calls {
                part.push_str(&format!(
                    "\n调用工具 {}：{}",
                    call.function.name,
                    clip(&call.function.arguments)
                ));
            }
            part
        })
        .collect();
    // Drop the oldest middle parts (never the first request) until it fits.
    let mut total: usize = parts.iter().map(|p| p.chars().count() + 2).sum();
    let mut omitted = 0;
    while total > max_chars && parts.len() > 2 {
        total -= parts[1].chars().count() + 2;
        parts.remove(1);
        omitted += 1;
    }
    if omitted > 0 {
        parts.insert(1, format!("[省略了 {omitted} 条更早的消息]"));
    }
    parts.join("\n\n")
}

fn archive_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "session.json".into());
    (1..)
        .map(|n| path.with_file_name(format!("{name}.compact-{n}.json")))
        .find(|candidate| !candidate.exists())
        .expect("unbounded range")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_sdk::provider::{FunctionCall, ToolCall};

    fn call(id: &str) -> Message {
        Message {
            tool_calls: vec![ToolCall {
                id: id.into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "read_file".into(),
                    arguments: "{}".into(),
                },
            }],
            ..Message::text("assistant", "")
        }
    }

    #[test]
    fn cut_point_never_splits_tool_results() {
        let big = "x".repeat(500);
        let messages = vec![
            Message::text("system", "s"),
            Message::text("user", "task"),
            call("a"),
            Message::tool("a", big.clone()),
            call("b"),
            Message::tool("b", big.clone()),
            Message::tool("b2", big.clone()),
            Message::text("assistant", "done"),
        ];
        for budget in [0, 100, 700, 1300, 2000, 100_000] {
            if let Some(cut) = cut_point(&messages, budget) {
                assert!(cut >= 2, "{budget}");
                assert_ne!(messages[cut].role, "tool", "{budget}");
            }
        }
        // Tiny budget keeps only the latest turn.
        assert_eq!(cut_point(&messages, 0), Some(7));
        // Huge budget leaves nothing before the tail except the first request.
        assert_eq!(cut_point(&messages, 100_000), Some(2));
    }

    #[test]
    fn prune_keeps_recent_and_small_results() {
        let mut messages = vec![Message::text("system", "s")];
        for i in 0..12 {
            messages.push(call(&i.to_string()));
            messages.push(Message::tool(&i.to_string(), "y".repeat(5000)));
        }
        messages.push(Message::tool("small", "ok".into()));
        let pruned = prune_tool_results(&mut messages);
        // 13 tool results, the last 8 kept; of the 5 older ones all are large.
        assert_eq!(pruned, 5);
        assert!(
            messages[2]
                .content
                .as_ref()
                .unwrap()
                .contains("\"pruned\":true")
        );
        assert_eq!(messages[24].content.as_ref().unwrap().len(), 5000);
        // Idempotent.
        assert_eq!(prune_tool_results(&mut messages), 0);
    }

    #[test]
    fn transcript_drops_oldest_middle_but_keeps_first_request() {
        let messages: Vec<Message> = (0..50)
            .map(|i| Message::text("user", format!("msg{i} {}", "z".repeat(100))))
            .collect();
        let text = render_transcript(&messages, 1000);
        assert!(text.contains("msg0 "));
        assert!(text.contains("msg49"));
        assert!(text.contains("省略了"));
        assert!(text.chars().count() <= 1200);
    }

    #[test]
    fn estimate_rounds_up() {
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(1), 1);
        assert_eq!(estimate_tokens(9), 3);
    }
}
