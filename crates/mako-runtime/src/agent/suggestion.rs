//! Next-prompt suggestions: after a turn ends, ask the same model for the
//! message the user is most likely to type next, shown as grey text in the
//! input box. Design and rationale: docs/prompt-suggestion/04-engineering/technical-design.md
//!
//! The request is the conversation exactly as the last model call sent it
//! (same system prompt, same messages, same tool definitions) plus one extra
//! user message. Keeping that prefix byte-identical is what lets the
//! provider's prompt cache serve almost all of the input, so the extra request
//! costs mostly cache reads and a few output tokens.
use super::*;
use mako_sdk::provider::RequestOptions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Appended as the last user message of the suggestion request.
pub(crate) const SUGGESTION_PROMPT: &str = "[MAKO SUGGESTION MODE] This is not a message from the user. \
Predict the next message the USER would most likely type to you, based on the conversation so far.\n\
Rules:\n\
- Write it as the user, in the user's own language and style, not as the assistant.\n\
- One short line, at most 40 characters for Chinese or 15 words for other languages.\n\
- Prefer a concrete next step the user is likely to want (for example: run the tests, commit, fix the remaining issue, continue with the next item).\n\
- Do not call any tools. Do not explain. No quotes, no markdown, no prefix.\n\
- If there is no obvious next step, reply with exactly NONE.";

/// Output limit for the suggestion. A line needs a few dozen tokens; the rest
/// is headroom for models that cannot turn thinking off.
pub(crate) const SUGGESTION_MAX_OUTPUT_TOKENS: u32 = 2048;

/// Give up on a suggestion that takes longer than this; the user has likely
/// started typing by then anyway.
pub(crate) const SUGGESTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest suggestion shown, in characters.
pub(crate) const MAX_SUGGESTION_CHARS: usize = 80;

/// Everything a suggestion request needs, cloned out of the agent so the
/// request can run after the agent lock is released.
pub struct SuggestionRequest {
    provider: Arc<dyn ModelProvider>,
    messages: Vec<Message>,
    definitions: Vec<Value>,
}

/// A suggestion the model produced, with the request's `usage` (for cost display).
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub text: String,
    pub usage: Value,
}

impl Agent {
    /// The suggestion request for the conversation as it stands, or `None` when
    /// a suggestion does not fit: plan mode (the next step is /approve or
    /// feedback on the plan), or the last message is not a finished answer.
    pub fn suggestion_request(&self) -> Option<SuggestionRequest> {
        if self.plan_mode {
            return None;
        }
        let last = self.session.messages.last()?;
        if last.role != "assistant"
            || !last.tool_calls.is_empty()
            || last
                .content
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            return None;
        }
        let mut messages = self.session.messages.clone();
        messages.push(Message::text("user", SUGGESTION_PROMPT));
        Some(SuggestionRequest {
            provider: self.provider.clone(),
            messages,
            // The same definitions as the main loop: tools are part of the
            // cached prefix on OpenAI-compatible providers.
            definitions: self.tool_definitions(),
        })
    }
}

impl SuggestionRequest {
    /// Run the request. `Ok(None)` means the model had nothing useful to say
    /// (NONE, a tool call, an assistant-voice reply...).
    ///
    /// The request keeps the provider's thinking-history setting so the prompt
    /// stays identical to the cached one. If a provider rejects that
    /// combination (HTTP 400), retry once without it and set `plain` so later
    /// suggestions of this runtime skip the failing variant.
    pub async fn run(
        self,
        cancellation: &CancellationToken,
        plain: &AtomicBool,
    ) -> Result<Option<Suggestion>> {
        let mut options = RequestOptions {
            disable_thinking: true,
            max_output_tokens: Some(SUGGESTION_MAX_OUTPUT_TOKENS),
            keep_thinking_history: !plain.load(Ordering::Relaxed),
        };
        let completion = loop {
            let completion = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(Cancelled.into()),
                _ = tokio::time::sleep(SUGGESTION_TIMEOUT) => bail!("下一句建议超时"),
                completion = self.provider.complete_with_options(&self.messages, &self.definitions, &options) => completion,
            };
            match completion {
                Err(error)
                    if options.keep_thinking_history
                        && format!("{error:#}").contains("HTTP 400") =>
                {
                    plain.store(true, Ordering::Relaxed);
                    options.keep_thinking_history = false;
                }
                other => break other?,
            }
        };
        if !completion.message.tool_calls.is_empty() {
            return Ok(None);
        }
        Ok(completion
            .message
            .content
            .as_deref()
            .and_then(clean_suggestion)
            .map(|text| Suggestion {
                text,
                usage: completion.usage,
            }))
    }
}

/// Openings that mean the model answered as the assistant instead of
/// predicting the user's message.
const ASSISTANT_VOICE: &[&str] = &[
    "好的",
    "我来",
    "我将",
    "我会",
    "我已",
    "让我",
    "当然",
    "没问题",
    "以下是",
    "下面是",
    "建议你",
    "你可以",
    "您可以",
    "sure",
    "okay",
    "ok,",
    "i'll",
    "i will",
    "i've",
    "let me",
    "here is",
    "here's",
    "you can",
    "you could",
    "certainly",
];

/// Turn the model's reply into a one-line suggestion, or `None` when it should
/// not be shown.
pub(crate) fn clean_suggestion(raw: &str) -> Option<String> {
    let line = raw.trim().lines().next()?.trim();
    let line = line
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '「' | '」'))
        .trim();
    if line.is_empty() || line.chars().count() > MAX_SUGGESTION_CHARS {
        return None;
    }
    let lower = line.to_lowercase();
    let bare = lower.trim_end_matches(['.', '。']);
    if matches!(bare, "none" | "无" | "没有" | "n/a") || lower.contains("suggestion mode") {
        return None;
    }
    if ASSISTANT_VOICE.iter().any(|p| lower.starts_with(p)) {
        return None;
    }
    // Slash commands and markdown are not something to put in the input box.
    if line.starts_with(['/', '#', '-', '*', '>', '[']) {
        return None;
    }
    Some(line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_short_user_voice_lines() {
        assert_eq!(
            clean_suggestion("运行测试看看"),
            Some("运行测试看看".into())
        );
        assert_eq!(
            clean_suggestion("  \"commit and push\"  \n"),
            Some("commit and push".into())
        );
        assert_eq!(
            clean_suggestion("「把剩下的两个问题也修了」"),
            Some("把剩下的两个问题也修了".into())
        );
        // Only the first line counts.
        assert_eq!(
            clean_suggestion("跑一下测试\n解释：..."),
            Some("跑一下测试".into())
        );
    }

    #[test]
    fn drops_none_assistant_voice_and_markup() {
        for raw in [
            "",
            "   ",
            "NONE",
            "none.",
            "无",
            "好的，我来运行测试",
            "Let me run the tests",
            "Sure, here is the plan",
            "你可以运行 cargo test",
            "/compact",
            "- run tests",
            "# 下一步",
            "[MAKO SUGGESTION MODE]",
        ] {
            assert_eq!(clean_suggestion(raw), None, "{raw:?}");
        }
        assert_eq!(
            clean_suggestion(&"很".repeat(MAX_SUGGESTION_CHARS + 1)),
            None
        );
    }
}
