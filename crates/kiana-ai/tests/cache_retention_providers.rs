//! 长缓存保留（`cacheRetention: "1h"`）的请求体抓包。
//!
//! 支持长保留的适配器要写出对应参数（Bedrock `cachePoint.ttl:"1h"`、
//! kiana-messages `options.cacheRetention:"long"`）；不支持的适配器（google、
//! mistral）请求体里不出现 `ttl`/`cacheRetention` 这类多余字段。

use crate::api_anthropic_codex as harness;

use std::sync::{Arc, Mutex};

use harness::{MockHttpClient, MockResponse, context};
use kiana_ai::api::bedrock_converse_stream::{BedrockOptions, stream as bedrock_stream};
use kiana_ai::api::google_generative_ai::stream_simple as google_stream;
use kiana_ai::api::kiana_messages::{KianaMessagesOptions, stream as kiana_stream};
use kiana_ai::api::mistral_conversations::stream_simple as mistral_stream;
use kiana_ai::types::{
    CacheRetention, Message, Model, ModelInputModality, ProviderEnv, SimpleStreamOptions,
    StreamOptions, UserContent, UserMessage, UserRole,
};
use serde_json::{Value, json};

fn user_message(text: &str) -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.into()),
        timestamp: 1,
    })
}

fn has_key(value: &Value, needle: &str) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key == needle || has_key(item, needle)),
        Value::Array(items) => items.iter().any(|item| has_key(item, needle)),
        _ => false,
    }
}

#[tokio::test]
async fn bedrock_long_retention_writes_ttl_one_hour_cache_points() {
    let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
    let model = Model {
        id: "us.anthropic.claude-opus-4-8".into(),
        name: "Claude Opus 4.8".into(),
        api: "bedrock-converse-stream".into(),
        provider: "amazon-bedrock".into(),
        base_url: "http://127.0.0.1:1".into(),
        reasoning: Some(true),
        input: vec![ModelInputModality::Text],
        context_window: Some(200_000),
        max_tokens: Some(64_000),
        ..Model::default()
    };
    let options = BedrockOptions {
        base: StreamOptions {
            cache_retention: Some(CacheRetention::Long),
            env: Some(
                [("AWS_BEDROCK_SKIP_AUTH".to_string(), "1".to_string())]
                    .into_iter()
                    .collect(),
            ),
            fetch: Some(fetch.clone()),
            max_retries: Some(0),
            ..Default::default()
        },
        region: Some("us-east-1".into()),
        ..Default::default()
    };
    let ctx = context(Some("system prompt"), vec![user_message("hello")]);
    let _ = bedrock_stream(&model, &ctx, options).result().await;
    let body = fetch.first_json_body().expect("request body");

    assert_eq!(
        body["system"][1]["cachePoint"],
        json!({ "type": "default", "ttl": "1h" })
    );
    let last = body["messages"]
        .as_array()
        .expect("messages array")
        .last()
        .expect("last message");
    assert_eq!(last["role"], "user");
    assert_eq!(
        last["content"]
            .as_array()
            .expect("content array")
            .last()
            .expect("last content block")["cachePoint"],
        json!({ "type": "default", "ttl": "1h" })
    );
}

#[tokio::test]
async fn kiana_messages_long_retention_writes_cache_retention_long() {
    let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
    let model = Model {
        id: "auto".into(),
        name: "Radius Auto".into(),
        api: "kiana-messages".into(),
        provider: "radius".into(),
        base_url: "http://127.0.0.1:1".into(),
        reasoning: Some(false),
        input: vec![ModelInputModality::Text],
        context_window: Some(128_000),
        max_tokens: Some(16_384),
        ..Model::default()
    };
    let options = KianaMessagesOptions {
        base: StreamOptions {
            cache_retention: Some(CacheRetention::Long),
            api_key: Some("test".into()),
            fetch: Some(fetch.clone()),
            max_retries: Some(0),
            ..Default::default()
        },
        ..Default::default()
    };
    let ctx = context(None, vec![user_message("hello")]);
    let _ = kiana_stream(&model, &ctx, options).result().await;
    let body = fetch.first_json_body().expect("request body");
    assert_eq!(body["options"]["cacheRetention"], "long");
}

#[tokio::test]
async fn google_does_not_get_long_retention_parameters() {
    let payload: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&payload);
    let model = Model {
        id: "gemini-2.5-pro".into(),
        name: "Gemini 2.5 Pro".into(),
        api: "google-generative-ai".into(),
        provider: "google".into(),
        base_url: "http://127.0.0.1:1/v1beta".into(),
        reasoning: Some(false),
        input: vec![ModelInputModality::Text],
        context_window: Some(128_000),
        max_tokens: Some(4096),
        ..Model::default()
    };
    let options = SimpleStreamOptions {
        base: StreamOptions {
            api_key: Some("test".into()),
            cache_retention: Some(CacheRetention::Long),
            on_payload: Some(Arc::new(move |request, _model| {
                *captured.lock().unwrap() = Some(request);
                None
            })),
            max_retries: Some(0),
            env: Some(ProviderEnv::new()),
            ..Default::default()
        },
        ..Default::default()
    };
    let ctx = context(None, vec![user_message("hello")]);
    let _ = google_stream(&model, &ctx, options)
        .expect("stream")
        .result()
        .await;
    let payload = payload.lock().unwrap().clone().expect("payload captured");
    assert!(!has_key(&payload, "cacheRetention"), "{payload}");
    assert!(!has_key(&payload, "ttl"), "{payload}");
}

#[tokio::test]
async fn mistral_does_not_get_long_retention_parameters() {
    let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
    let model = Model {
        id: "mistral-large-latest".into(),
        name: "Mistral Large".into(),
        api: "mistral-conversations".into(),
        provider: "mistral".into(),
        base_url: "https://api.mistral.ai".into(),
        reasoning: Some(false),
        input: vec![ModelInputModality::Text],
        context_window: Some(128_000),
        max_tokens: Some(16_384),
        ..Model::default()
    };
    let options = SimpleStreamOptions {
        base: StreamOptions {
            api_key: Some("test".into()),
            cache_retention: Some(CacheRetention::Long),
            fetch: Some(fetch.clone()),
            max_retries: Some(0),
            env: Some(ProviderEnv::new()),
            ..Default::default()
        },
        ..Default::default()
    };
    let ctx = context(None, vec![user_message("hello")]);
    let _ = mistral_stream(&model, &ctx, options)
        .expect("stream")
        .result()
        .await;
    let body = fetch.first_json_body().expect("request body");
    assert!(!has_key(&body, "cacheRetention"), "{body}");
    assert!(!has_key(&body, "ttl"), "{body}");
}
