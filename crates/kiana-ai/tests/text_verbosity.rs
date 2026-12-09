#[path = "support/api_anthropic_codex.rs"]
mod harness;

use base64::Engine as _;
use harness::{MockHttpClient, MockResponse, context};
use kiana_ai::api::text_verbosity::{TextVerbosity, resolve_text_verbosity};
use kiana_ai::api::{
    anthropic_messages, openai_codex_responses, openai_completions, openai_responses,
};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    Message, Model, SimpleStreamOptions, StopReason, StreamOptions, TranscriptContext, Transport,
    UserContent, UserMessage, UserRole,
};
use serde_json::{Value, json};

fn model(api: &str, provider: &str, compat: Option<Value>) -> Model {
    Model {
        api: api.into(),
        compat,
        ..harness::model("test-model", provider, "https://example.test")
    }
}

fn prompt() -> TranscriptContext {
    context(
        None,
        vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("Hello".into()),
            timestamp: 1,
        })],
    )
}

fn options(requested: Option<Value>) -> StreamOptions {
    let mut options = StreamOptions {
        api_key: Some("test-key".into()),
        session_id: Some("test-session".into()),
        ..Default::default()
    };
    if let Some(requested) = requested {
        options.extra.insert("textVerbosity".into(), requested);
    }
    options
}

fn responses_mock() -> std::sync::Arc<MockHttpClient> {
    MockHttpClient::fixed(MockResponse::sse(concat!(
        "data: {\"type\":\"response.completed\",\"sequence_number\":0,",
        "\"response\":{\"id\":\"resp_test\",\"status\":\"completed\",\"output\":[],",
        "\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\n\n",
    )))
}

async fn request_body(fetch: &MockHttpClient, stream: AssistantMessageEventStream) -> Value {
    let result = harness::run_to_result(stream).await;
    assert_eq!(
        result.stop_reason,
        StopReason::Stop,
        "{:?}",
        result.error_message
    );
    assert_eq!(fetch.requests().len(), 1);
    fetch.first_json_body().expect("JSON request body")
}

async fn responses_body(model: &Model, mut base: StreamOptions) -> Value {
    let fetch = responses_mock();
    base.fetch = Some(fetch.clone());
    let stream = openai_responses::stream_simple(
        model,
        &prompt(),
        SimpleStreamOptions {
            base,
            ..Default::default()
        },
    )
    .expect("Responses stream");
    request_body(&fetch, stream).await
}

#[tokio::test]
async fn settings_verbosity_reaches_openai_responses_body() {
    let model = model(
        "openai-responses",
        "openai",
        Some(json!({"supportsVerbosity": true})),
    );
    for level in [
        TextVerbosity::Low,
        TextVerbosity::Medium,
        TextVerbosity::High,
    ] {
        let raw = json!(level);
        assert_eq!(raw, level.as_str());
        let body = responses_body(&model, options(Some(raw))).await;
        assert_eq!(body["text"], json!({"verbosity": level.as_str()}));
    }

    let mut with_text = options(Some(json!("high")));
    with_text.sampling_params =
        Some(serde_json::from_value(json!({"text": {"format": {"type": "text"}}})).unwrap());
    let body = responses_body(&model, with_text).await;
    assert_eq!(
        body["text"],
        json!({"format": {"type": "text"}, "verbosity": "high"})
    );

    let body = responses_body(&model, options(None)).await;
    assert!(body.get("text").is_none());
    for invalid in [json!("verbose"), json!(42), Value::Null] {
        let resolved = resolve_text_verbosity(&model, Some(&invalid), None);
        assert_eq!(resolved.value, None);
        let warning = resolved.warning.expect("invalid setting warning");
        assert!(warning.contains("textVerbosity"));
        assert!(!warning.contains(&invalid.to_string()));
        let body = responses_body(&model, options(Some(invalid))).await;
        assert!(body.get("text").is_none());
    }
}

#[tokio::test]
async fn model_default_used_when_settings_absent() {
    let compat = json!({"defaultVerbosity": "medium"});
    let model = model("openai-responses", "openai", Some(compat));
    let body = responses_body(&model, options(None)).await;
    assert_eq!(body["text"]["verbosity"], "medium");
    let body = responses_body(&model, options(Some(json!("verbose")))).await;
    assert_eq!(body["text"]["verbosity"], "medium");
}

#[tokio::test]
async fn settings_override_model_default() {
    let model = model(
        "openai-responses",
        "openai",
        Some(json!({"defaultVerbosity": "medium"})),
    );
    let body = responses_body(&model, options(Some(json!("low")))).await;
    assert_eq!(body["text"]["verbosity"], "low");
}

#[tokio::test]
async fn verbosity_on_unsupported_model_warns_and_omits() {
    let explicitly_unsupported = model(
        "openai-responses",
        "openai",
        Some(json!({"supportsVerbosity": false, "defaultVerbosity": "medium"})),
    );
    let without_compat = model("openai-responses", "openai", None);
    for model in [explicitly_unsupported, without_compat] {
        let mut warning = None;
        for raw in [json!("high"), json!("low")] {
            let resolved = resolve_text_verbosity(&model, Some(&raw), None);
            assert_eq!(resolved.value, None);
            let resolved_warning = resolved.warning.expect("unsupported model warning");
            assert!(resolved_warning.contains(&model.id));
            assert!(resolved_warning.contains("does not support verbosity"));
            assert_eq!(
                warning.get_or_insert(resolved_warning.clone()),
                &resolved_warning
            );

            let body = responses_body(&model, options(Some(raw))).await;
            assert!(body.get("text").is_none());
        }
    }
}

#[tokio::test]
async fn responses_stream_reports_verbosity_as_a_message_diagnostic() {
    let model = model("openai-responses", "openai", None);
    let mut base = options(Some(json!("high")));
    base.session_id = Some("verbosity-message-diagnostic".into());
    base.fetch = Some(responses_mock());
    let response = harness::run_to_result(
        openai_responses::stream_simple(
            &model,
            &prompt(),
            SimpleStreamOptions {
                base,
                ..Default::default()
            },
        )
        .expect("Responses stream"),
    )
    .await;
    assert_eq!(response.stop_reason, StopReason::Stop);
    let diagnostics = response.diagnostics.expect("verbosity warning");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].kind, "text_verbosity_warning");
    let message = diagnostics[0].details.as_ref().unwrap()["message"]
        .as_str()
        .expect("warning message");
    assert!(message.contains(&model.id));
    assert!(message.contains("Clear textVerbosity"));
}

#[tokio::test]
async fn codex_adapter_default_stays_low_after_refactor() {
    let mut model = model("openai-codex-responses", "openai-codex", None);
    let token_payload = base64::engine::general_purpose::STANDARD.encode(
        json!({"https://api.openai.com/auth": {"chatgpt_account_id": "acc_test"}}).to_string(),
    );
    for (compat, requested, expected) in [
        (None, None, "low"),
        (None, Some(json!("high")), "high"),
        (Some(json!({"defaultVerbosity": "medium"})), None, "medium"),
    ] {
        model.compat = compat;
        let fetch = responses_mock();
        let base = StreamOptions {
            api_key: Some(format!("aaa.{token_payload}.bbb")),
            fetch: Some(fetch.clone()),
            transport: Some(Transport::Sse),
            ..options(requested)
        };
        let stream = openai_codex_responses::stream_simple(
            &model,
            &prompt(),
            SimpleStreamOptions {
                base,
                ..Default::default()
            },
        )
        .expect("Codex Responses stream");
        assert_eq!(
            request_body(&fetch, stream).await["text"]["verbosity"],
            expected
        );
    }

    let fetch = responses_mock();
    let base = StreamOptions {
        api_key: Some(format!("aaa.{token_payload}.bbb")),
        fetch: Some(fetch.clone()),
        transport: Some(Transport::Sse),
        ..options(Some(json!("low")))
    };
    let stream = openai_codex_responses::stream(
        &model,
        &prompt(),
        openai_codex_responses::OpenAICodexResponsesOptions {
            base,
            text_verbosity: Some("high".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        request_body(&fetch, stream).await["text"]["verbosity"],
        "high"
    );
}

#[tokio::test]
async fn verbosity_never_sent_to_anthropic() {
    let model = model(
        "anthropic-messages",
        "anthropic",
        Some(json!({"supportsVerbosity": true})),
    );
    let fetch = MockHttpClient::fixed(MockResponse::sse(concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":",
        "{\"id\":\"msg_test\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":",
        "{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    )));
    let base = StreamOptions {
        fetch: Some(fetch.clone()),
        ..options(Some(json!("high")))
    };
    let stream = anthropic_messages::stream(
        &model,
        &prompt(),
        anthropic_messages::AnthropicOptions::from_stream_options(base),
    );
    let body = request_body(&fetch, stream).await;
    assert!(
        !body.to_string().to_ascii_lowercase().contains("verbosity"),
        "{body}"
    );
}

#[tokio::test]
async fn verbosity_ignored_for_completions_api() {
    let model = model(
        "openai-completions",
        "openai",
        Some(json!({"supportsVerbosity": true})),
    );
    let fetch = MockHttpClient::fixed(MockResponse::sse(concat!(
        "data: {\"id\":\"chatcmpl-test\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\",",
        "\"index\":0}]}\n\n",
        "data: [DONE]\n\n",
    )));
    let base = StreamOptions {
        fetch: Some(fetch.clone()),
        ..options(Some(json!("high")))
    };
    let stream = openai_completions::stream(&model, &prompt(), base);
    let body = request_body(&fetch, stream).await;
    assert!(
        !body.to_string().to_ascii_lowercase().contains("verbosity"),
        "{body}"
    );
}
