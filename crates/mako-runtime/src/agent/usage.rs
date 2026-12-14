//! Context usage for the status bar and `/context`.
//! Design and rationale: docs/context-usage/04-engineering/technical-design.md
use super::*;
use compaction::estimate_tokens;
use std::collections::HashMap;

const LARGEST: usize = 5;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    /// The same number automatic compaction compares against `compact_at`.
    pub estimated_tokens: usize,
    pub max_tokens: usize,
    pub compact_at: usize,
    /// Prompt tokens the provider reported for the last request, if any.
    pub provider_prompt_tokens: Option<usize>,
    pub system_tokens: usize,
    pub tool_definition_tokens: usize,
    pub user_tokens: usize,
    pub assistant_tokens: usize,
    pub tool_result_tokens: usize,
    pub messages: usize,
    pub largest_tool_results: Vec<ToolResultSize>,
    /// Provider prompt-cache hits; see docs/cache-hit-rate.
    pub cache: CacheStats,
}

/// Prompt-cache hits of the lead agent's model requests in this conversation.
/// Runtime state only: reset by `/new` and `/resume`, never persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    /// The most recent request, `None` when it reported no cache fields.
    pub last: Option<mako_sdk::PromptCache>,
    /// Requests that reported cache fields, and their summed tokens.
    pub requests: usize,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
}

impl CacheStats {
    pub(crate) fn record(&mut self, usage: &Value) {
        self.last = mako_sdk::PromptCache::from_usage(usage);
        if let Some(cache) = self.last {
            self.requests += 1;
            self.prompt_tokens += cache.prompt_tokens;
            self.cached_tokens += cache.cached_tokens;
            self.cache_write_tokens += cache.cache_write_tokens;
        }
    }

    /// Token-weighted hit rate of the whole conversation, `None` before any report.
    pub fn session_percent(&self) -> Option<u64> {
        (self.requests > 0).then(|| {
            (self.cached_tokens * 100)
                .checked_div(self.prompt_tokens)
                .unwrap_or(0)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResultSize {
    pub name: String,
    pub summary: String,
    pub tokens: usize,
}

impl ContextUsage {
    pub fn percent(&self) -> usize {
        (self.estimated_tokens * 100)
            .checked_div(self.max_tokens)
            .unwrap_or(0)
    }
}

impl Agent {
    pub fn context_usage(&self) -> Result<ContextUsage> {
        let definitions = self.tool_definitions();
        let size = |m: &Message| {
            serde_json::to_vec(m).map(|b| {
                estimate_tokens(b.len()) + compaction::image_tokens(std::slice::from_ref(m))
            })
        };
        let mut calls: HashMap<&str, (&str, &str)> = HashMap::new();
        let mut usage = ContextUsage {
            estimated_tokens: self.estimated_tokens(&definitions)?,
            max_tokens: self.max_context_tokens,
            compact_at: self.compact_threshold(),
            provider_prompt_tokens: self.last_prompt.map(|(tokens, _)| tokens),
            tool_definition_tokens: estimate_tokens(serde_json::to_vec(&definitions)?.len()),
            messages: self.session.messages.len(),
            cache: self.cache,
            ..Default::default()
        };
        let mut results = Vec::new();
        for message in &self.session.messages {
            let tokens = size(message)?;
            match message.role.as_str() {
                "system" => usage.system_tokens += tokens,
                "user" => usage.user_tokens += tokens,
                "assistant" => {
                    usage.assistant_tokens += tokens;
                    for call in &message.tool_calls {
                        calls.insert(&call.id, (&call.function.name, &call.function.arguments));
                    }
                }
                _ => {
                    usage.tool_result_tokens += tokens;
                    let (name, arguments) = message
                        .tool_call_id
                        .as_deref()
                        .and_then(|id| calls.get(id).copied())
                        .unwrap_or(("unknown", ""));
                    results.push(ToolResultSize {
                        name: name.into(),
                        summary: summarize(arguments),
                        tokens,
                    });
                }
            }
        }
        results.sort_by_key(|r| std::cmp::Reverse(r.tokens));
        results.truncate(LARGEST);
        usage.largest_tool_results = results;
        Ok(usage)
    }

    pub(crate) fn emit_context_usage(&self, emit: &(dyn Fn(ProgressEvent) + Send + Sync)) {
        if self.depth == 0 {
            if let Ok(usage) = self.context_usage() {
                emit(ProgressEvent::ContextUsage { usage });
            }
        }
    }
}

/// A short human label for a tool call: its path, command or pattern.
fn summarize(arguments: &str) -> String {
    let value: Value = serde_json::from_str(arguments).unwrap_or_default();
    let text = ["path", "command", "pattern", "name", "query"]
        .iter()
        .find_map(|key| value[key].as_str())
        .unwrap_or_default();
    let mut summary: String = text.chars().take(60).collect();
    if text.chars().count() > 60 {
        summary.push('…');
    }
    summary
}
