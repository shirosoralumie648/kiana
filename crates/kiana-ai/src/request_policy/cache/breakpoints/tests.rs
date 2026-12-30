use std::sync::{Arc, Mutex};

use super::*;
use crate::api::{anthropic_messages, openai_completions};
use crate::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use crate::types::{
    AssistantContentBlock, AssistantMessage, Context, Message, Model, StopReason, TextContent,
    Tool, ToolCall, ToolResultMessage, TranscriptContext, UserContent, UserContentBlock,
    UserMessage,
};
use crate::utils::transcript::normalize_context;

#[test]
fn fallback_counts_existing_markers_and_keeps_ttl_and_scope() {
    let marker = json!({ "type": "ephemeral", "ttl": "1h", "scope": "global" });
    let mut payload = json!({
        "system": [{"type": "text", "text": "system", "cache_control": marker}],
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hello", "cache_control": marker}]},
            {"role": "user", "content": [{"type": "tool_result", "content": "done"}]}
        ],
        "tools": [{"type": "function", "function": {"name": "lookup", "cache_control": marker}}]
    });
    let semantics = CacheSemantics::ExplicitBreakpoints { max_breakpoints: 4 };
    assert_eq!(apply_cache_breakpoints(&mut payload, semantics), 1);
    assert_eq!(count_payload_breakpoints(&payload), 4);
    assert_eq!(apply_cache_breakpoints(&mut payload, semantics), 0);
    assert_eq!(payload["system"][0]["cache_control"], marker);
    assert_eq!(
        payload["messages"][0]["content"][0]["cache_control"],
        marker
    );
    assert_eq!(
        payload["messages"][1]["content"][0]["cache_control"],
        json!({ "type": "ephemeral" })
    );
    assert_eq!(payload["tools"][0]["function"]["cache_control"], marker);
}

#[test]
fn generic_fallback_keeps_turn_local_system_content_uncached() {
    let prompt = format!("Stable\n\n{DYNAMIC_BOUNDARY}\n\nDynamic");
    let mut payload = json!({
        "messages": [
            {"role": "system", "content": prompt},
            {"role": "user", "content": "hello"}
        ],
    });
    let semantics = CacheSemantics::ExplicitBreakpoints { max_breakpoints: 4 };
    assert_eq!(apply_cache_breakpoints(&mut payload, semantics), 2);
    assert_eq!(apply_cache_breakpoints(&mut payload, semantics), 0);
    assert_eq!(
        payload["messages"][0]["content"],
        json!([
            {"type": "text", "text": "Stable", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "Dynamic"}
        ])
    );
}

#[derive(Default)]
struct CaptureRequest(Mutex<Option<Value>>);

impl HttpClient for CaptureRequest {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        let body = request.body.expect("request body");
        let payload = serde_json::from_slice(&body).expect("JSON request");
        assert!(self.0.lock().unwrap().replace(payload).is_none());
        Box::pin(async { Err(HttpError::new("captured request")) })
    }
}

fn multi_round_tool_context(model: &Model) -> TranscriptContext {
    let mut messages = vec![Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text("Look this up".into()),
        timestamp: 0,
    })];
    for turn in 0..12 {
        let call_id = format!("call_{turn}");
        messages.push(Message::Assistant(AssistantMessage {
            content: vec![AssistantContentBlock::ToolCall(ToolCall {
                name: "lookup".into(),
                id: call_id.clone(),
                ..Default::default()
            })],
            stop_reason: StopReason::ToolUse,
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            ..Default::default()
        }));
        messages.push(Message::ToolResult(ToolResultMessage {
            role: Default::default(),
            tool_call_id: call_id,
            tool_name: "lookup".into(),
            content: vec![UserContentBlock::Text(TextContent {
                text: format!("result {turn}"),
                ..Default::default()
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        }));
    }
    normalize_context(&Context {
        system_prompt: Some("system prompt".into()),
        messages,
        tools: Some(vec![Tool {
            name: "lookup".into(),
            description: "Look up a value".into(),
            parameters: json!({"type": "object", "properties": {}}),
            constrained_sampling: None,
        }]),
    })
}

fn options(client: Arc<CaptureRequest>, key: &str, retention: CacheRetention) -> StreamOptions {
    StreamOptions {
        fetch: Some(client),
        api_key: Some(key.into()),
        cache_retention: Some(retention),
        max_retries: Some(0),
        on_payload_async: Some(Arc::new(|mut payload, model| {
            let semantics = CacheSemantics::for_model(&model.provider, &model.id);
            Box::pin(async move {
                // This mirrors the call made by the session policy after a pending user callback.
                tokio::task::yield_now().await;
                payload["temperature"] = json!(0.25);
                apply_cache_breakpoints(&mut payload, semantics);
                Some(payload)
            })
        })),
        ..Default::default()
    }
}

fn assert_retention(payload: &Value, retention: CacheRetention, expected_count: usize) {
    fn collect<'a>(value: &'a Value, markers: &mut Vec<&'a Value>) {
        match value {
            Value::Array(values) => {
                for value in values {
                    collect(value, markers);
                }
            }
            Value::Object(map) => {
                for (key, value) in map {
                    if key == "cache_control" {
                        markers.push(value);
                    } else {
                        collect(value, markers);
                    }
                }
            }
            _ => {}
        }
    }

    let mut markers = Vec::new();
    collect(payload, &mut markers);
    assert!(markers.len() <= 4);
    assert_eq!(markers.len(), expected_count, "{payload}");
    assert_eq!(payload["temperature"], 0.25, "the callback must still run");
    if retention == CacheRetention::Long {
        assert!(markers.iter().all(|marker| marker["ttl"] == "1h"));
    }
}

#[tokio::test]
async fn anthropic_multi_round_tool_payload_preserves_its_breakpoints_with_policy_hook() {
    let model = Model {
        id: "claude-test".into(),
        provider: "anthropic".into(),
        api: "anthropic-messages".into(),
        base_url: "https://api.anthropic.com".into(),
        max_tokens: Some(1024),
        ..Default::default()
    };
    let context = multi_round_tool_context(&model);
    let key = "test-key";
    for (retention, expected_count) in [(CacheRetention::Long, 4), (CacheRetention::None, 0)] {
        let client = Arc::new(CaptureRequest::default());
        let base = options(client.clone(), key, retention);
        let request = anthropic_messages::stream(
            &model,
            &context,
            anthropic_messages::AnthropicOptions {
                base,
                ..Default::default()
            },
        );
        let result = request.result().await.unwrap();
        let payload = client
            .0
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| panic!("the request must reach the HTTP boundary: {result:?}"));
        assert_retention(&payload, retention, expected_count);
        if retention == CacheRetention::Long {
            let tail = payload["messages"].as_array().unwrap().last().unwrap();
            assert_eq!(tail["content"][0]["type"], "tool_result");
            assert_eq!(tail["content"][0]["cache_control"]["ttl"], "1h");
        }
    }
}

#[tokio::test]
async fn openrouter_anthropic_completions_does_not_duplicate_tool_markers() {
    let model = Model {
        id: "anthropic/claude-test".into(),
        provider: "openrouter".into(),
        api: "openai-completions".into(),
        base_url: "https://openrouter.ai/api/v1".into(),
        max_tokens: Some(1024),
        ..Default::default()
    };
    let context = multi_round_tool_context(&model);
    for (retention, expected_count) in [(CacheRetention::Long, 3), (CacheRetention::None, 0)] {
        let client = Arc::new(CaptureRequest::default());
        let base = options(client.clone(), "test-key", retention);
        openai_completions::stream(
            &model,
            &context,
            openai_completions::OpenAICompletionsOptions {
                base,
                ..Default::default()
            },
        )
        .result()
        .await
        .unwrap();
        let payload = client.0.lock().unwrap().take().expect("HTTP request");
        assert_retention(&payload, retention, expected_count);
        assert!(
            payload["tools"][0]["function"]
                .get("cache_control")
                .is_none()
        );
    }
}

#[test]
fn long_cache_retention_is_gated_by_api_and_compat() {
    let with_api = |api: &str| {
        let mut m = Model::default();
        m.api = api.into();
        m
    };
    assert!(supports_long_cache_retention(&with_api(
        "anthropic-messages"
    )));
    assert!(supports_long_cache_retention(&with_api("openai-responses")));
    assert!(supports_long_cache_retention(&with_api(
        "bedrock-converse-stream"
    )));
    assert!(supports_long_cache_retention(&with_api("kiana-messages")));
    let mut completions = with_api("openai-completions");
    completions.compat = Some(json!({ "supportsLongCacheRetention": true }));
    assert!(supports_long_cache_retention(&completions));
    for api in ["mistral-conversations", "google-generative-ai"] {
        assert!(!supports_long_cache_retention(&with_api(api)), "{api}");
    }
    let mut anthropic_off = with_api("anthropic-messages");
    anthropic_off.compat = Some(json!({ "supportsLongCacheRetention": false }));
    assert!(!supports_long_cache_retention(&anthropic_off));
    let mut responses_off = with_api("openai-responses");
    responses_off.compat = Some(json!({ "supportsLongCacheRetention": false }));
    assert!(!supports_long_cache_retention(&responses_off));
}
