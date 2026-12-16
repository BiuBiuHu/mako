use mako_sdk::provider::RequestOptions;
use mako_sdk::{Config, Message, OpenAiCompatible};
use serde_json::json;

#[test]
fn token_plan_compaction_request_respects_model_thinking_restrictions() {
    for model in [
        "glm-5.4",
        "glm-5.3",
        "glm-5.2",
        "deepseek-v4-pro",
        "qwen3.8-max",
        "qwen4-max",
    ] {
        let mut config = Config::default().select("qwen-token-plan").unwrap();
        config.model = model.into();
        let provider = OpenAiCompatible::new(config, "fixture-only".into(), 5).unwrap();
        let body = provider.request_body_with(
            &[Message::text("user", "Summarize prior work")],
            &[],
            &RequestOptions {
                disable_thinking: true,
                max_output_tokens: Some(32768),
                ..RequestOptions::default()
            },
        );
        assert_eq!(
            body["enable_thinking"],
            json!(matches!(model, "glm-5.4" | "glm-5.3")),
            "{model}"
        );
        assert!(body.get("thinking_display").is_none(), "{model}");
        assert!(body.get("tools").is_none(), "{model}");
        assert!(body.get("tool_choice").is_none(), "{model}");
        assert_eq!(body["max_completion_tokens"], 32768, "{model}");
    }
}

#[test]
fn token_plan_metadata_does_not_apply_to_lookalike_hosts() {
    for host in [
        "token-plan.maas.qianwenaiapi.com.example.org",
        "custom.example.org",
    ] {
        let mut config = Config::default().select("qwen-token-plan").unwrap();
        config.base_url = format!("https://{host}/compatible-mode/v1");
        assert_eq!(config.model_choices(), vec!["qwen4-max".to_string()]);
        assert_eq!(config.context_window(), None);
        let provider = OpenAiCompatible::new(config, "fixture-only".into(), 5).unwrap();
        let body = provider.request_body(&[Message::text("user", "hello")], &[]);
        assert_eq!(body["thinking_display"], "summarized");
    }
}
