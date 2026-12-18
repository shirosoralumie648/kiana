//! Explain the same defaults and per-model overrides consumed by the HTTP
//! adapters. This is a local capability report, not a successful API probe.
//! Only emit fixed names and booleans. Never dump arbitrary compatibility
//! values (which may contain templates, routing details or private strings).
use super::*;
use kiana_ai::api::{anthropic_messages, openai_completions, openai_responses};
use serde_json::Value;

pub(super) fn capabilities(model: &Model) -> Option<Value> {
    match model.api.as_str() {
        "openai-completions" => {
            let c = openai_completions::get_compat(model);
            let field = match c.max_tokens_field.as_str() {
                field @ ("max_tokens" | "max_completion_tokens") => field,
                _ => "custom",
            };
            Some(json!({
                "outputLimitField":field,
                "supportsStrictTools":c.supports_strict_mode,
                "supportsLongCacheRetention":c.supports_long_cache_retention,
                "supportsMidConvoSystemMessages":c.supports_mid_convo_system_messages,
                "supportsMidConvoToolAdditions":c.supports_mid_convo_tool_additions,
                "supportsUsageInStreaming":c.supports_usage_in_streaming,
                "supportsDeveloperRole":c.supports_developer_role,
                "supportsReasoningEffort":c.supports_reasoning_effort,
                "requiresToolResultName":c.requires_tool_result_name,
            }))
        }
        "openai-responses" => {
            let c = openai_responses::get_compat(model);
            Some(json!({
                "outputLimitField":c.supports_max_output_tokens.then_some("max_output_tokens"),
                "supportsStrictTools":c.supports_strict_mode,
                "supportsLongCacheRetention":c.supports_long_cache_retention,
                "supportsMidConvoSystemMessages":c.supports_mid_convo_system_messages,
                "supportsAdditionalTools":c.supports_additional_tools,
                "supportsToolSearch":c.supports_tool_search,
                "supportsDeveloperRole":c.supports_developer_role,
                "supportsExplicitPromptCacheMode":c.supports_explicit_prompt_cache_mode,
            }))
        }
        "anthropic-messages" => {
            let c = anthropic_messages::get_anthropic_compat(model);
            Some(json!({
                "outputLimitField":"max_tokens",
                "supportsStrictTools":c.supports_strict_tools,
                "supportsLongCacheRetention":c.supports_long_cache_retention,
                "supportsMidConvoSystemMessages":c.supports_mid_convo_system_messages,
                "supportsMidConvoToolChanges":c.supports_mid_convo_tool_changes,
                "supportsEagerToolInputStreaming":c.supports_eager_tool_input_streaming,
                "supportsCacheControlOnTools":c.supports_cache_control_on_tools,
                "supportsTemperature":c.supports_temperature,
            }))
        }
        _ => None,
    }
}

pub(super) fn describe(text: &mut String, compat: &Value) {
    let field = compat["outputLimitField"].as_str().unwrap_or("omitted");
    let _ = write!(
        text,
        "\nAdapter · output limit {field} · strict tools {} · long cache {}",
        compat["supportsStrictTools"], compat["supportsLongCacheRetention"]
    );
    for (name, key) in [
        ("stream usage", "supportsUsageInStreaming"),
        ("tool search", "supportsToolSearch"),
        ("temperature", "supportsTemperature"),
    ] {
        if let Some(value) = compat[key].as_bool() {
            let _ = write!(text, " · {name} {value}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_resolved_options_are_visible() {
        let mut model = Model {
            api: "openai-completions".into(),
            base_url: "https://PRIVATE_ENDPOINT.invalid".into(),
            compat: Some(json!({
                "maxTokensField":"PRIVATE_FIELD",
                "chatTemplateKwargs":{"template":"PRIVATE_TEMPLATE"},
                "supportsUsageInStreaming":false,
                "supportsToolSearch":true,
                "supportsStrictMode":true,
                "supportsTemperature":false,
                "supportsMaxOutputTokens":false,
            })),
            ..Default::default()
        };
        let chat = capabilities(&model).unwrap();
        assert_eq!(chat["outputLimitField"], "custom");
        assert_eq!(chat["supportsUsageInStreaming"], false);
        assert_eq!(chat["supportsStrictTools"], true);
        assert!(chat.get("supportsToolSearch").is_none());
        model.api = "openai-responses".into();
        let responses = capabilities(&model).unwrap();
        assert_eq!(responses["outputLimitField"], Value::Null);
        assert_eq!(responses["supportsToolSearch"], true);
        model.api = "anthropic-messages".into();
        let messages = capabilities(&model).unwrap();
        assert_eq!(messages["supportsTemperature"], false);
        assert_eq!(messages["supportsStrictTools"], false);
        assert_eq!(messages["outputLimitField"], "max_tokens");
        for value in [chat, responses, messages] {
            let mut text = String::new();
            describe(&mut text, &value);
            assert!(!text.contains("PRIVATE_"));
            assert!(!kiana_json::stringify_native(&value).contains("PRIVATE_"));
        }
        model.api = "custom-local-adapter".into();
        assert!(capabilities(&model).is_none());
    }
}
