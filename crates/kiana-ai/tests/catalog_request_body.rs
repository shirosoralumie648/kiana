//! 目录请求体测试：对内置模型目录里的每个聊天模型用 `High` 调用对应适配器，
//! 直接检查发出去的请求体里的模型名与思考强度。
//!
//! 模型名必须原样等于用户选中的目录 id；思考强度必须等于按该模型能力钳制后的
//! 档位（`clamp_thinking_level(model, High)`）映射出的 provider 取值。不支持推理
//! 或没有思考字段方言的模型必须不发任何思考字段。

use crate::api_anthropic_codex as harness;

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use harness::{MockHttpClient, MockResponse, context};
use kiana_ai::api::anthropic_messages::{
    map_thinking_level_to_effort as anthropic_effort, stream_simple as anthropic_stream,
};
use kiana_ai::api::azure_openai_responses::stream_simple as azure_stream;
use kiana_ai::api::bedrock_converse_stream::{
    BedrockOptions, build_command_input, get_model_match_candidates, is_anthropic_claude_model,
    map_thinking_level_to_effort as bedrock_effort, supports_adaptive_thinking,
};
use kiana_ai::api::google_generative_ai::stream_simple as google_stream;
use kiana_ai::api::google_shared::{
    resolve_google_thinking_level, to_google_thinking_level, uses_google_thinking_level,
};
use kiana_ai::api::google_vertex::stream_simple as vertex_stream;
use kiana_ai::api::kiana_messages::stream_simple as kiana_stream;
use kiana_ai::api::mistral_conversations::stream_simple as mistral_stream;
use kiana_ai::api::openai_codex_responses::stream_simple as codex_stream;
use kiana_ai::api::openai_completions::{get_compat, stream_simple as completions_stream};
use kiana_ai::api::openai_responses::stream_simple as responses_stream;
use kiana_ai::api::simple_options::{
    adjust_max_tokens_for_thinking_budget, clamp_max_tokens_to_context,
    clamp_thinking_budget_to_answer_room, thinking_budget_for_model_level,
};
use kiana_ai::models::clamp_thinking_level;
use kiana_ai::providers::catalog::{get_models, provider_ids};
use kiana_ai::types::{
    CacheRetention, Message, Model, ModelThinkingLevel, ModelType, ProviderEnv,
    SimpleStreamOptions, StreamOptions, ThinkingLevel, TranscriptContext, Transport, UserContent,
    UserMessage, UserRole,
};
use serde_json::Value;

fn mock_token() -> String {
    let payload = base64::engine::general_purpose::STANDARD.encode(
        serde_json::json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acc_test" } })
            .to_string(),
    );
    format!("aaa.{payload}.bbb")
}

fn user() -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text("Hello".into()),
        timestamp: 0,
    })
}

fn simple_options(fetch: Arc<MockHttpClient>) -> SimpleStreamOptions {
    SimpleStreamOptions {
        base: StreamOptions {
            api_key: Some("sk-test-key".into()),
            fetch: Some(fetch),
            max_retries: Some(0),
            env: Some(ProviderEnv::new()),
            ..Default::default()
        },
        reasoning: Some(ThinkingLevel::High),
        ..Default::default()
    }
}

async fn capture_payload(model: &Model, ctx: &TranscriptContext) -> Result<Value, String> {
    match model.api.as_str() {
        "anthropic-messages" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = anthropic_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "openai-completions" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = completions_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "openai-responses" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = responses_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "azure-openai-responses" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = azure_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "openai-codex-responses" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let mut options = simple_options(fetch.clone());
            options.base.api_key = Some(mock_token());
            options.base.transport = Some(Transport::Sse);
            let stream = codex_stream(model, ctx, options).map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "mistral-conversations" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = mistral_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "kiana-messages" => {
            let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
            let stream = kiana_stream(model, ctx, simple_options(fetch.clone()))
                .map_err(|error| error.to_string())?;
            let _ = stream.result().await;
            fetch
                .first_json_body()
                .ok_or_else(|| "no request body".to_string())
        }
        "google-generative-ai" | "google-vertex" => {
            let mut local = model.clone();
            local.base_url = if model.api.as_str() == "google-generative-ai" {
                "http://127.0.0.1:1/v1beta".into()
            } else {
                "http://127.0.0.1:1/v1".into()
            };
            let payload: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
            let captured = Arc::clone(&payload);
            let base = StreamOptions {
                api_key: Some("test".into()),
                on_payload: Some(Arc::new(move |request, _model| {
                    *captured.lock().unwrap() = Some(request.clone());
                    None
                })),
                max_retries: Some(0),
                env: Some(ProviderEnv::new()),
                ..Default::default()
            };
            let options = SimpleStreamOptions {
                base,
                reasoning: Some(ThinkingLevel::High),
                ..Default::default()
            };
            let result = if model.api.as_str() == "google-generative-ai" {
                google_stream(&local, ctx, options)
            } else {
                vertex_stream(&local, ctx, options)
            }
            .map_err(|error| error.to_string())?;
            let _ = result.result().await;
            payload
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| "no payload captured".to_string())
        }
        "bedrock-converse-stream" => {
            let options = BedrockOptions {
                base: StreamOptions {
                    env: Some(ProviderEnv::new()),
                    ..Default::default()
                },
                region: Some("us-east-1".into()),
                reasoning: Some(ThinkingLevel::High),
                ..Default::default()
            };
            build_command_input(model, ctx, CacheRetention::None, &options, false)
                .map_err(|error| error.to_string())
        }
        other => Err(format!("unhandled api {other}")),
    }
}

fn clamped_high(model: &Model) -> ModelThinkingLevel {
    clamp_thinking_level(model, ModelThinkingLevel::High)
}

fn mapped(model: &Model, level: ThinkingLevel) -> Option<Option<String>> {
    model
        .thinking_level_map
        .as_ref()
        .and_then(|map| map.get(&ModelThinkingLevel::from(level)))
        .cloned()
}

fn mapped_off(model: &Model) -> Option<Option<String>> {
    model
        .thinking_level_map
        .as_ref()
        .and_then(|map| map.get(&ModelThinkingLevel::Off))
        .cloned()
}

fn level_name(level: ThinkingLevel) -> &'static str {
    match level {
        ThinkingLevel::Minimal => "minimal",
        ThinkingLevel::Low => "low",
        ThinkingLevel::Medium => "medium",
        ThinkingLevel::High => "high",
        ThinkingLevel::Xhigh => "xhigh",
        ThinkingLevel::Max => "max",
    }
}

fn model_level_name(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "none",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}

/// 映射值优先；缺键或（`omit_null` 时）显式 null 按各自方言的规则回退。
fn expected_effort(model: &Model, level: ThinkingLevel, omit_null: bool) -> Option<String> {
    match mapped(model, level) {
        Some(Some(value)) => Some(value),
        Some(None) if omit_null => None,
        _ => Some(level_name(level).to_string()),
    }
}

fn compat_bool(model: &Model, key: &str) -> bool {
    model
        .compat
        .as_ref()
        .and_then(|compat| compat.get(key))
        .and_then(Value::as_bool)
        == Some(true)
}

fn check_str(actual: Option<&Value>, expected: &str, field: &str) -> Result<(), String> {
    match actual.and_then(Value::as_str) {
        Some(value) if value == expected => Ok(()),
        Some(value) => Err(format!("{field}: expected {expected:?}, got {value:?}")),
        None => Err(format!("{field}: missing, expected {expected:?}")),
    }
}

fn check_optional_str(
    actual: Option<&Value>,
    expected: Option<&str>,
    field: &str,
) -> Result<(), String> {
    match (actual.and_then(Value::as_str), expected) {
        (None, None) => Ok(()),
        (Some(value), Some(expected)) if value == expected => Ok(()),
        (actual, expected) => Err(format!("{field}: expected {expected:?}, got {actual:?}")),
    }
}

fn check_u64(actual: Option<&Value>, expected: u64, field: &str) -> Result<(), String> {
    match actual.and_then(Value::as_u64) {
        Some(value) if value == expected => Ok(()),
        actual => Err(format!("{field}: expected {expected}, got {actual:?}")),
    }
}

fn check_payload(model: &Model, ctx: &TranscriptContext, payload: &Value) -> Result<(), String> {
    if model.api.as_str() == "bedrock-converse-stream" {
        check_str(payload.get("modelId"), &model.id, "modelId")?;
        return check_bedrock(model, ctx, payload);
    }
    check_str(payload.get("model"), &model.id, "model")?;
    match model.api.as_str() {
        "anthropic-messages" => check_anthropic(model, ctx, payload),
        "openai-completions" => check_openai_completions(model, payload),
        "openai-responses" | "azure-openai-responses" | "openai-codex-responses" => {
            check_responses(model, payload)
        }
        "mistral-conversations" => check_mistral(model, payload),
        "kiana-messages" => check_kiana(model, payload),
        "google-generative-ai" | "google-vertex" => check_google(model, ctx, payload),
        other => Err(format!("unhandled api {other}")),
    }
}

fn check_anthropic(model: &Model, ctx: &TranscriptContext, payload: &Value) -> Result<(), String> {
    let reasoning = clamped_high(model).as_reasoning();
    if model.reasoning != Some(true) {
        if payload.get("thinking").is_some() || payload.get("output_config").is_some() {
            return Err("non-reasoning model sent thinking fields".into());
        }
        return Ok(());
    }
    let Some(level) = reasoning else {
        if matches!(mapped_off(model), Some(None)) {
            if payload.get("thinking").is_some() {
                return Err("off mapped to null but thinking was sent".into());
            }
        } else {
            check_str(
                payload.pointer("/thinking/type"),
                "disabled",
                "thinking.type",
            )?;
        }
        if payload.get("output_config").is_some() {
            return Err("off model sent output_config".into());
        }
        return Ok(());
    };
    if compat_bool(model, "supportsMidConvoEffort") {
        check_str(
            payload.pointer("/thinking/type"),
            "adaptive",
            "thinking.type",
        )?;
        check_str(
            payload.pointer("/output_config/effort"),
            "low",
            "output_config.effort",
        )?;
        return Ok(());
    }
    if compat_bool(model, "forceAdaptiveThinking") {
        check_str(
            payload.pointer("/thinking/type"),
            "adaptive",
            "thinking.type",
        )?;
        let expected = anthropic_effort(model, Some(level));
        check_str(
            payload.pointer("/output_config/effort"),
            &expected,
            "output_config.effort",
        )?;
        return Ok(());
    }
    let base_max_tokens = model
        .max_tokens
        .map(|tokens| clamp_max_tokens_to_context(model, ctx, tokens));
    if model.max_tokens.is_none() && base_max_tokens.is_none() {
        check_str(
            payload.pointer("/thinking/type"),
            "enabled",
            "thinking.type",
        )?;
        check_u64(
            payload.pointer("/thinking/budget_tokens"),
            1024,
            "thinking.budget_tokens",
        )?;
        return Ok(());
    }
    let budget = thinking_budget_for_model_level(model, level, None);
    let adjusted = adjust_max_tokens_for_thinking_budget(
        base_max_tokens,
        model.max_tokens.or(base_max_tokens).unwrap_or(0),
        budget,
    );
    let max_tokens = clamp_max_tokens_to_context(model, ctx, adjusted.max_tokens);
    let budget_tokens = clamp_thinking_budget_to_answer_room(adjusted.thinking_budget, max_tokens);
    if budget_tokens < 1024 {
        if matches!(mapped_off(model), Some(None)) {
            if payload.get("thinking").is_some() {
                return Err("disabled off-mapped model sent thinking".into());
            }
        } else {
            check_str(
                payload.pointer("/thinking/type"),
                "disabled",
                "thinking.type",
            )?;
        }
    } else {
        check_str(
            payload.pointer("/thinking/type"),
            "enabled",
            "thinking.type",
        )?;
        let expected = if budget_tokens != 0 {
            budget_tokens
        } else {
            1024
        };
        check_u64(
            payload.pointer("/thinking/budget_tokens"),
            expected,
            "thinking.budget_tokens",
        )?;
    }
    if payload.get("output_config").is_some() {
        return Err("budget thinking sent output_config".into());
    }
    Ok(())
}

fn check_openai_completions(model: &Model, payload: &Value) -> Result<(), String> {
    let compat = get_compat(model);
    let reasoning = clamped_high(model).as_reasoning();
    let model_reasoning = model.reasoning == Some(true);
    let format = compat.thinking_format.as_str();
    let supports = compat.supports_reasoning_effort;
    if !model_reasoning {
        for field in [
            "reasoning_effort",
            "thinking",
            "reasoning",
            "enable_thinking",
            "chat_template_kwargs",
            "chat_template_args",
        ] {
            if payload.get(field).is_some() {
                return Err(format!("non-reasoning model sent {field}"));
            }
        }
        return Ok(());
    }
    match format {
        "zai" => {
            if let Some(level) = reasoning {
                check_str(
                    payload.pointer("/thinking/type"),
                    "enabled",
                    "thinking.type",
                )?;
                if payload
                    .pointer("/thinking/clear_thinking")
                    .and_then(Value::as_bool)
                    != Some(false)
                {
                    return Err("zai clear_thinking should be false".into());
                }
                let expected = if supports {
                    expected_effort(model, level, true)
                } else {
                    None
                };
                check_optional_str(
                    payload.get("reasoning_effort"),
                    expected.as_deref(),
                    "reasoning_effort",
                )?;
            } else {
                check_str(
                    payload.pointer("/thinking/type"),
                    "disabled",
                    "thinking.type",
                )?;
                let expected = if supports {
                    mapped_off(model).flatten()
                } else {
                    None
                };
                check_optional_str(
                    payload.get("reasoning_effort"),
                    expected.as_deref(),
                    "reasoning_effort",
                )?;
            }
        }
        "qwen" => {
            if payload.get("enable_thinking").and_then(Value::as_bool) != Some(reasoning.is_some())
            {
                return Err(format!(
                    "qwen enable_thinking mismatch: {:?}",
                    payload.get("enable_thinking")
                ));
            }
            let expected = if supports {
                reasoning.and_then(|level| expected_effort(model, level, true))
            } else {
                None
            };
            check_optional_str(
                payload.get("reasoning_effort"),
                expected.as_deref(),
                "reasoning_effort",
            )?;
        }
        "qwen-chat-template" => {
            if payload
                .pointer("/chat_template_kwargs/enable_thinking")
                .and_then(Value::as_bool)
                != Some(reasoning.is_some())
            {
                return Err("qwen-chat-template enable_thinking mismatch".into());
            }
            if payload
                .pointer("/chat_template_kwargs/preserve_thinking")
                .and_then(Value::as_bool)
                != Some(true)
            {
                return Err("qwen-chat-template preserve_thinking should be true".into());
            }
            if payload.get("reasoning_effort").is_some() {
                return Err("qwen-chat-template sent reasoning_effort".into());
            }
        }
        "baseten" => {
            let expected = if supports {
                match reasoning {
                    Some(level) => expected_effort(model, level, true),
                    None => mapped_off(model).flatten(),
                }
            } else {
                None
            };
            check_optional_str(
                payload.get("reasoning_effort"),
                expected.as_deref(),
                "reasoning_effort",
            )?;
        }
        "deepseek" => {
            if let Some(level) = reasoning {
                check_str(
                    payload.pointer("/thinking/type"),
                    "enabled",
                    "thinking.type",
                )?;
                let expected = if supports {
                    expected_effort(model, level, false)
                } else {
                    None
                };
                check_optional_str(
                    payload.get("reasoning_effort"),
                    expected.as_deref(),
                    "reasoning_effort",
                )?;
            } else {
                if mapped_off(model) == Some(None) {
                    if payload.get("thinking").is_some() {
                        return Err("deepseek off mapped to null but thinking was sent".into());
                    }
                } else {
                    check_str(
                        payload.pointer("/thinking/type"),
                        "disabled",
                        "thinking.type",
                    )?;
                }
                if payload.get("reasoning_effort").is_some() {
                    return Err("deepseek off model sent reasoning_effort".into());
                }
            }
        }
        "openrouter" => {
            let expected = match reasoning {
                Some(level) => expected_effort(model, level, false),
                None if mapped_off(model) != Some(None) => Some(
                    mapped_off(model)
                        .flatten()
                        .unwrap_or_else(|| "none".to_string()),
                ),
                None => None,
            };
            check_optional_str(
                payload.pointer("/reasoning/effort"),
                expected.as_deref(),
                "reasoning.effort",
            )?;
            if payload.get("reasoning_effort").is_some() {
                return Err("openrouter sent reasoning_effort".into());
            }
        }
        "ant-ling" => {
            let expected = match reasoning {
                Some(level) => match mapped(model, level) {
                    Some(Some(value)) => Some(value),
                    _ => None,
                },
                None => None,
            };
            check_optional_str(
                payload.pointer("/reasoning/effort"),
                expected.as_deref(),
                "reasoning.effort",
            )?;
            if payload.get("reasoning_effort").is_some() {
                return Err("ant-ling sent reasoning_effort".into());
            }
        }
        "together" => {
            if payload
                .pointer("/reasoning/enabled")
                .and_then(Value::as_bool)
                != Some(reasoning.is_some())
            {
                return Err("together reasoning.enabled mismatch".into());
            }
            let expected = if supports {
                reasoning.and_then(|level| expected_effort(model, level, false))
            } else {
                None
            };
            check_optional_str(
                payload.get("reasoning_effort"),
                expected.as_deref(),
                "reasoning_effort",
            )?;
        }
        "string-thinking" => {
            let expected = match reasoning {
                Some(level) => expected_effort(model, level, false),
                None if mapped_off(model) != Some(None) => Some(
                    mapped_off(model)
                        .flatten()
                        .unwrap_or_else(|| "none".to_string()),
                ),
                None => None,
            };
            check_optional_str(payload.get("thinking"), expected.as_deref(), "thinking")?;
        }
        "chat-template" => {
            if payload.get("reasoning_effort").is_some() {
                return Err("chat-template sent reasoning_effort".into());
            }
        }
        _ => {
            let expected = if let Some(level) = reasoning {
                if supports {
                    expected_effort(model, level, false)
                } else {
                    None
                }
            } else if supports {
                match mapped_off(model) {
                    Some(Some(value)) => Some(value),
                    _ => None,
                }
            } else {
                None
            };
            check_optional_str(
                payload.get("reasoning_effort"),
                expected.as_deref(),
                "reasoning_effort",
            )?;
            for field in ["thinking", "reasoning", "enable_thinking"] {
                if payload.get(field).is_some() {
                    return Err(format!("default dialect sent {field}"));
                }
            }
        }
    }
    Ok(())
}

fn check_responses(model: &Model, payload: &Value) -> Result<(), String> {
    let reasoning = clamped_high(model).as_reasoning();
    if model.reasoning != Some(true) {
        if payload.get("reasoning").is_some() {
            return Err("non-reasoning model sent reasoning".into());
        }
        return Ok(());
    }
    match reasoning {
        Some(level) => {
            let expected = expected_effort(model, level, false).expect("level fallback");
            let mid_convo =
                model.api == "openai-responses" && compat_bool(model, "supportsMidConvoEffort");
            if mid_convo {
                // 中途换档开启时，顶层固定写 medium，真实档位放在 input 末尾的
                // `configuration_update` 项里。
                check_str(
                    payload.pointer("/reasoning/effort"),
                    "medium",
                    "reasoning.effort",
                )?;
                let update = payload
                    .get("input")
                    .and_then(Value::as_array)
                    .and_then(|items| items.last())
                    .filter(|item| {
                        item.get("type").and_then(Value::as_str) == Some("configuration_update")
                    })
                    .ok_or_else(|| {
                        "missing trailing configuration_update input item".to_string()
                    })?;
                check_str(
                    update.pointer("/reasoning/effort"),
                    &expected,
                    "configuration_update.reasoning.effort",
                )?;
            } else {
                check_str(
                    payload.pointer("/reasoning/effort"),
                    &expected,
                    "reasoning.effort",
                )?;
            }
            check_str(
                payload.pointer("/reasoning/summary"),
                "auto",
                "reasoning.summary",
            )?;
        }
        None => {
            let suppressed = mapped_off(model) == Some(None) || model.provider == "github-copilot";
            if suppressed {
                if payload.get("reasoning").is_some() {
                    return Err("off reasoning should be omitted".into());
                }
            } else {
                let expected = mapped_off(model)
                    .flatten()
                    .unwrap_or_else(|| "none".to_string());
                check_str(
                    payload.pointer("/reasoning/effort"),
                    &expected,
                    "reasoning.effort",
                )?;
            }
        }
    }
    Ok(())
}

fn check_mistral(model: &Model, payload: &Value) -> Result<(), String> {
    let clamped = clamped_high(model);
    let reasoning = clamped.as_reasoning();
    let effort_map = model
        .thinking_level_map
        .as_ref()
        .filter(|_| model.reasoning == Some(true));
    if let Some(map) = effort_map {
        let expected = match reasoning {
            Some(_) => map
                .get(&clamped)
                .and_then(|value| value.clone())
                .or_else(|| Some(model_level_name(clamped).to_string())),
            None => map
                .get(&ModelThinkingLevel::Off)
                .and_then(|value| value.clone()),
        };
        check_optional_str(
            payload.get("reasoning_effort"),
            expected.as_deref(),
            "reasoning_effort",
        )?;
        if payload.get("prompt_mode").is_some() {
            return Err("mistral model with thinking_level_map sent prompt_mode".into());
        }
    } else {
        if payload.get("reasoning_effort").is_some() {
            return Err("mistral model without thinking_level_map sent reasoning_effort".into());
        }
        let expected = if model.reasoning == Some(true) && reasoning.is_some() {
            Some("reasoning")
        } else {
            None
        };
        check_optional_str(payload.get("prompt_mode"), expected, "prompt_mode")?;
    }
    Ok(())
}

fn check_kiana(model: &Model, payload: &Value) -> Result<(), String> {
    let reasoning = clamped_high(model).as_reasoning();
    let expected = reasoning.map(|level| serde_json::to_value(level).expect("serialize level"));
    let actual = payload.pointer("/options/reasoning");
    match (actual, expected) {
        (None, None) => Ok(()),
        (Some(actual), Some(expected)) if *actual == expected => Ok(()),
        (actual, expected) => Err(format!(
            "options.reasoning: expected {expected:?}, got {actual:?}"
        )),
    }
}

fn check_google(model: &Model, ctx: &TranscriptContext, payload: &Value) -> Result<(), String> {
    let reasoning = clamped_high(model).as_reasoning();
    if model.reasoning != Some(true) {
        if payload.pointer("/config/thinkingConfig").is_some() {
            return Err("non-reasoning google model sent thinkingConfig".into());
        }
        return Ok(());
    }
    let Some(level) = reasoning else {
        if let Some(config) = payload.pointer("/config/thinkingConfig") {
            if config.get("thinkingLevel").is_some()
                || config.get("includeThoughts").and_then(Value::as_bool) == Some(true)
            {
                return Err(format!(
                    "off google model sent enabled thinkingConfig: {config}"
                ));
            }
        }
        return Ok(());
    };
    let config = payload
        .pointer("/config/thinkingConfig")
        .ok_or_else(|| "missing config.thinkingConfig".to_string())?;
    if config.get("includeThoughts").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "google includeThoughts expected true, got {config}"
        ));
    }
    if uses_google_thinking_level(model) {
        let resolved =
            resolve_google_thinking_level(model, level).map_err(|error| error.to_string())?;
        let expected = to_google_thinking_level(resolved).as_str();
        check_str(
            config.get("thinkingLevel"),
            expected,
            "thinkingConfig.thinkingLevel",
        )?;
        if config.get("thinkingBudget").is_some() {
            return Err("google level model also sent thinkingBudget".into());
        }
    } else {
        let requested = thinking_budget_for_model_level(model, level, None);
        let capped = if model.id.contains("gemini-2.5-pro") {
            requested.min(32_768)
        } else if model.id.contains("gemini-2.5-flash") {
            requested.min(24_576)
        } else {
            requested
        };
        let ceiling = model.max_tokens.unwrap_or(u64::MAX);
        let max_tokens = clamp_max_tokens_to_context(model, ctx, ceiling);
        let budget = clamp_thinking_budget_to_answer_room(capped, max_tokens);
        check_u64(
            config.get("thinkingBudget"),
            budget,
            "thinkingConfig.thinkingBudget",
        )?;
        if config.get("thinkingLevel").is_some() {
            return Err("google budget model also sent thinkingLevel".into());
        }
    }
    Ok(())
}

fn check_bedrock(model: &Model, ctx: &TranscriptContext, body: &Value) -> Result<(), String> {
    let reasoning = clamped_high(model).as_reasoning();
    if model.reasoning != Some(true) {
        if body.get("additionalModelRequestFields").is_some() {
            return Err("non-reasoning bedrock model sent additionalModelRequestFields".into());
        }
        return Ok(());
    }
    let Some(level) = reasoning else {
        if body.get("additionalModelRequestFields").is_some() {
            return Err("off bedrock model sent additionalModelRequestFields".into());
        }
        return Ok(());
    };
    if is_anthropic_claude_model(model) {
        if supports_adaptive_thinking(&model.id, Some(&model.name)) {
            let fields = body
                .get("additionalModelRequestFields")
                .ok_or_else(|| "missing additionalModelRequestFields".to_string())?;
            check_str(
                fields.pointer("/thinking/type"),
                "adaptive",
                "thinking.type",
            )?;
            let expected = bedrock_effort(model, Some(level));
            check_str(
                fields.pointer("/output_config/effort"),
                &expected,
                "output_config.effort",
            )?;
            return Ok(());
        }
        let requested = thinking_budget_for_model_level(model, level, None);
        let inference_max_tokens = model
            .max_tokens
            .map(|tokens| clamp_max_tokens_to_context(model, ctx, tokens));
        let ceiling = match (inference_max_tokens, model.max_tokens) {
            (Some(request_max), Some(model_max)) => request_max.min(model_max),
            (request_max, model_max) => request_max.or(model_max).unwrap_or(u64::MAX),
        };
        let budget = clamp_thinking_budget_to_answer_room(requested, ceiling);
        if budget < 1024 {
            if body.get("additionalModelRequestFields").is_some() {
                return Err("bedrock claude budget below minimum still sent fields".into());
            }
            return Ok(());
        }
        let fields = body
            .get("additionalModelRequestFields")
            .ok_or_else(|| "missing additionalModelRequestFields".to_string())?;
        check_str(fields.pointer("/thinking/type"), "enabled", "thinking.type")?;
        check_u64(
            fields.pointer("/thinking/budget_tokens"),
            budget,
            "thinking.budget_tokens",
        )?;
        return Ok(());
    }
    let candidates = get_model_match_candidates(&model.id, Some(&model.name));
    let expected = bedrock_effort(model, Some(level));
    if candidates
        .iter()
        .any(|candidate| candidate.contains("gpt-oss"))
    {
        let fields = body
            .get("additionalModelRequestFields")
            .ok_or_else(|| "missing additionalModelRequestFields".to_string())?;
        check_str(
            fields.get("reasoning_effort"),
            &expected,
            "additionalModelRequestFields.reasoning_effort",
        )?;
    } else if candidates
        .iter()
        .any(|candidate| candidate.contains("gpt-"))
    {
        let fields = body
            .get("additionalModelRequestFields")
            .ok_or_else(|| "missing additionalModelRequestFields".to_string())?;
        check_str(
            fields.pointer("/reasoning/effort"),
            &expected,
            "additionalModelRequestFields.reasoning.effort",
        )?;
    } else if body.get("additionalModelRequestFields").is_some() {
        return Err("bedrock non-claude/gpt reasoning model sent fields".into());
    }
    Ok(())
}

#[tokio::test]
async fn every_catalog_chat_model_sends_its_own_id_and_clamped_thinking_level() {
    let ctx = context(None, vec![user()]);
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for provider in provider_ids() {
        for value in get_models(provider) {
            let model: Model = match serde_json::from_value(value.clone()) {
                Ok(model) => model,
                Err(error) => {
                    failures.push(format!("{provider}: model parse failed: {error}"));
                    continue;
                }
            };
            if !matches!(model.model_type, None | Some(ModelType::Chat)) {
                continue;
            }
            checked += 1;
            let mut model = model;
            if model.base_url.trim().is_empty() {
                model.base_url = if model.api.as_str() == "azure-openai-responses" {
                    "https://example.openai.azure.com".into()
                } else {
                    "https://example.com/v1".into()
                };
            }
            let payload = match capture_payload(&model, &ctx).await {
                Ok(payload) => payload,
                Err(error) => {
                    failures.push(format!("{} ({}): capture: {error}", model.id, model.api));
                    continue;
                }
            };
            if let Err(error) = check_payload(&model, &ctx, &payload) {
                failures.push(format!("{} ({}): {error}", model.id, model.api));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} catalog model(s) sent wrong model/thinking:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        checked > 1000,
        "expected to cover every catalog chat model, only checked {checked}"
    );
}
