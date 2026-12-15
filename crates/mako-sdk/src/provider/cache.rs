//! Prompt-cache statistics read from a provider's `usage` object.
//! Design and rationale: docs/cache-hit-rate/04-engineering/technical-design.md
//!
//! Providers report the same fact under different names:
//! - DeepSeek: `prompt_cache_hit_tokens` / `prompt_cache_miss_tokens`
//!   (`prompt_tokens = hit + miss`; it also mirrors the hit count in
//!   `prompt_tokens_details.cached_tokens`).
//! - OpenAI-compatible (Qwen/DashScope, GLM, Kimi, OpenAI):
//!   `prompt_tokens_details.cached_tokens`, a subset of `prompt_tokens`.
//!   DashScope explicit cache writes: `prompt_tokens_details.cache_creation_input_tokens`;
//!   Kimi: `prompt_tokens_details.cache_write_tokens`.
//! - Older Kimi responses: top-level `cached_tokens`.
//! - Anthropic-style: `cache_read_input_tokens` / `cache_creation_input_tokens`,
//!   where `input_tokens` excludes both.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Cache figures of one request. Only built when the provider reported a
/// cache field at all: "no field" means unknown, not a 0% hit rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptCache {
    /// All input tokens of the request, cached or not.
    pub prompt_tokens: u64,
    /// Input tokens served from the provider's cache.
    pub cached_tokens: u64,
    /// Input tokens written to a new explicit cache entry (0 when not reported).
    pub cache_write_tokens: u64,
}

impl PromptCache {
    pub fn from_usage(usage: &Value) -> Option<Self> {
        let number = |value: &Value| value.as_u64();
        let details = &usage["prompt_tokens_details"];
        let cached = number(&usage["prompt_cache_hit_tokens"])
            .or_else(|| number(&details["cached_tokens"]))
            .or_else(|| number(&usage["cached_tokens"]));
        let anthropic_read = number(&usage["cache_read_input_tokens"]);
        let anthropic_write = number(&usage["cache_creation_input_tokens"]);
        let cached_tokens = cached.or(anthropic_read)?;
        let cache_write_tokens = number(&details["cache_creation_input_tokens"])
            .or_else(|| number(&details["cache_write_tokens"]))
            .or(anthropic_write)
            .unwrap_or(0);
        let prompt_tokens = number(&usage["prompt_tokens"])
            .or_else(|| {
                let miss = number(&usage["prompt_cache_miss_tokens"])?;
                Some(cached_tokens + miss)
            })
            .or_else(|| {
                // Anthropic counts cache reads and writes outside `input_tokens`.
                let input = number(&usage["input_tokens"])?;
                Some(input + anthropic_read.unwrap_or(0) + anthropic_write.unwrap_or(0))
            })?;
        (prompt_tokens > 0).then(|| Self {
            prompt_tokens,
            cached_tokens: cached_tokens.min(prompt_tokens),
            cache_write_tokens: cache_write_tokens.min(prompt_tokens),
        })
    }

    /// Hit rate in whole percent, rounded down so 100% means every token hit.
    pub fn hit_percent(&self) -> u64 {
        percent(self.cached_tokens, self.prompt_tokens)
    }
}

pub(crate) fn percent(part: u64, whole: u64) -> u64 {
    (part * 100).checked_div(whole).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deepseek_hit_and_miss_fields() {
        let usage = json!({"prompt_tokens": 1200, "prompt_cache_hit_tokens": 1024,
            "prompt_cache_miss_tokens": 176, "prompt_tokens_details": {"cached_tokens": 1024}});
        let cache = PromptCache::from_usage(&usage).unwrap();
        assert_eq!((cache.prompt_tokens, cache.cached_tokens), (1200, 1024));
        assert_eq!(cache.hit_percent(), 85);
        // Without prompt_tokens the total is hit + miss.
        let usage = json!({"prompt_cache_hit_tokens": 0, "prompt_cache_miss_tokens": 64});
        let cache = PromptCache::from_usage(&usage).unwrap();
        assert_eq!((cache.prompt_tokens, cache.hit_percent()), (64, 0));
    }

    #[test]
    fn openai_compatible_details() {
        // DashScope implicit cache, as in the Model Studio documentation.
        let usage = json!({"prompt_tokens": 3019, "completion_tokens": 104, "total_tokens": 3123,
            "prompt_tokens_details": {"cached_tokens": 2048}});
        let cache = PromptCache::from_usage(&usage).unwrap();
        assert_eq!((cache.cached_tokens, cache.hit_percent()), (2048, 67));
        // DashScope explicit cache creation and Kimi cache writes.
        let usage = json!({"prompt_tokens": 1700, "prompt_tokens_details":
            {"cached_tokens": 0, "cache_creation_input_tokens": 1605}});
        assert_eq!(
            PromptCache::from_usage(&usage).unwrap().cache_write_tokens,
            1605
        );
        let usage = json!({"prompt_tokens": 900, "prompt_tokens_details":
            {"cached_tokens": 100, "cache_write_tokens": 800}});
        assert_eq!(
            PromptCache::from_usage(&usage).unwrap().cache_write_tokens,
            800
        );
        // Legacy Kimi top-level field.
        let usage = json!({"prompt_tokens": 400, "cached_tokens": 400});
        assert_eq!(PromptCache::from_usage(&usage).unwrap().hit_percent(), 100);
    }

    #[test]
    fn anthropic_style_counts_cache_outside_input() {
        let usage = json!({"input_tokens": 50, "cache_read_input_tokens": 900,
            "cache_creation_input_tokens": 50});
        let cache = PromptCache::from_usage(&usage).unwrap();
        assert_eq!((cache.prompt_tokens, cache.cached_tokens), (1000, 900));
        assert_eq!(cache.hit_percent(), 90);
    }

    #[test]
    fn missing_cache_fields_mean_unknown() {
        for usage in [
            json!(null),
            json!({"prompt_tokens": 100, "completion_tokens": 5}),
            json!({"prompt_tokens_details": {"cached_tokens": 10}}),
            json!({"prompt_tokens": 0, "prompt_tokens_details": {"cached_tokens": 0}}),
            json!({"prompt_tokens": 100, "prompt_tokens_details": {"cached_tokens": "10"}}),
        ] {
            assert_eq!(PromptCache::from_usage(&usage), None, "{usage}");
        }
    }

    #[test]
    fn cached_never_exceeds_prompt() {
        let usage = json!({"prompt_tokens": 100, "prompt_tokens_details": {"cached_tokens": 500}});
        assert_eq!(PromptCache::from_usage(&usage).unwrap().hit_percent(), 100);
    }
}
