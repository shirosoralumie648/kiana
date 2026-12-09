use std::sync::Arc;
use std::time::Duration;

use kiana_ai::api::anthropic_messages::{AnthropicOptions, stream as stream_anthropic};
use kiana_ai::api::openai_responses::openai_responses_api;
use kiana_ai::api::upstream_gateway::{
    UpstreamFailoverDecision, UpstreamGateway, UpstreamGatewayEndpoint, UpstreamGatewayError,
    UpstreamGatewayHeaders, UpstreamGatewayKind, UpstreamGatewayMetrics, UpstreamGatewayPool,
    UpstreamGatewaySecret, UpstreamQuotaSnapshot, classify_upstream_status, parse_quota_snapshot,
};
use kiana_ai::models::{
    CreateModelsOptions, CreateProviderOptions, create_models, create_provider,
};
use kiana_ai::types::{
    AssistantContentBlock, Context, Message, Model, ProviderHeaders, SimpleStreamOptions,
    StopReason, StreamOptions, UserContent, UserMessage, UserRole,
};
use kiana_ai::utils::transcript::normalize_context;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn endpoint(kind: UpstreamGatewayKind, base_url: &str, priority: u16) -> UpstreamGatewayEndpoint {
    UpstreamGatewayEndpoint {
        kind,
        base_url: base_url.into(),
        channel_group: Some("test-group".into()),
        timeout_ms: 1_500,
        priority,
    }
}

#[tokio::test]
async fn unsupported_chat_adapters_reject_gateway_configuration() {
    use kiana_ai::api::{
        azure_openai_responses::azure_openai_responses_api,
        bedrock_converse_stream::bedrock_converse_stream_api, google_vertex::google_vertex_api,
        kiana_messages::kiana_messages_api, mistral_conversations::mistral_conversations_api,
        openai_codex_responses::openai_codex_responses_api,
    };

    let pool = UpstreamGatewayPool::new(
        vec![endpoint(
            UpstreamGatewayKind::NewApi,
            "https://gateway.example",
            0,
        )],
        60_000,
    )
    .unwrap();
    let gateway = Arc::new(
        UpstreamGateway::new(pool, vec![UpstreamGatewaySecret::new("fixture").unwrap()]).unwrap(),
    );
    let context = normalize_context(&Context::default());

    for (api, provider) in [
        ("google-vertex", google_vertex_api()),
        ("bedrock-converse-stream", bedrock_converse_stream_api()),
        ("azure-openai-responses", azure_openai_responses_api()),
        ("openai-codex-responses", openai_codex_responses_api()),
        ("mistral-conversations", mistral_conversations_api()),
        ("kiana-messages", kiana_messages_api()),
    ] {
        let model = Model {
            id: "gateway-model".into(),
            provider: "gateway-fixture".into(),
            api: api.into(),
            ..Default::default()
        };
        let options = || StreamOptions {
            upstream_gateway: Some(Arc::clone(&gateway)),
            ..Default::default()
        };
        for stream in [
            provider.stream(&model, &context, options()),
            provider.stream_simple(
                &model,
                &context,
                SimpleStreamOptions {
                    base: options(),
                    ..Default::default()
                },
            ),
        ] {
            let message = stream.result().await.unwrap();
            assert_eq!(message.stop_reason, StopReason::Error, "{api}");
            let error = message.error_message.unwrap();
            assert!(
                error.contains("does not support upstream gateways"),
                "{api}: {error}"
            );
        }
    }
}

#[test]
fn gateway_paths_match_the_protocols() {
    use UpstreamGatewayKind::*;

    assert_eq!(NewApi.quota_path(), Some("/api/usage/token/"));
    assert_eq!(Sub2Api.quota_path(), Some("/v1/usage"));
    assert_eq!(OpenAiCompatible.quota_path(), None);
    for kind in [NewApi, Sub2Api, OpenAiCompatible] {
        assert_eq!(kind.chat_completions_path(), "/v1/chat/completions");
        assert_eq!(kind.models_path(), "/v1/models");
    }
}

#[test]
fn endpoint_allows_https_and_only_explicit_http_development_hosts() {
    use UpstreamGatewayKind::NewApi;

    for allowed in [
        "https://gateway.example/relay/v1/",
        "http://localhost:3000",
        "http://127.0.0.1:3000/relay",
        "http://[::1]:3000",
    ] {
        assert!(
            endpoint(NewApi, allowed, 0).validate_url().is_ok(),
            "{allowed}"
        );
    }
    for rejected in [
        "http://gateway.example",
        "http://localhost.example",
        "http://localhost.",
        "http://127.0.0.2",
        "http://2130706433",
        "http://127.1",
        "http://[0:0:0:0:0:0:0:1]",
        "http://localhost:65536",
        "http://localhost@127.0.0.1",
        "https://user:sk-private@gateway.example",
        "https://@gateway.example",
        "https://%40gateway.example",
        "https://gateway.example?api_key=sk-private",
        "https://gateway.example/#sk-private",
        "https://gateway.example\\@localhost",
        "https:///gateway.example",
        "https://gate\nway.example",
        "ftp://localhost",
        "//gateway.example",
    ] {
        assert_eq!(
            endpoint(NewApi, rejected, 0).validate_url(),
            Err(UpstreamGatewayError::InvalidBaseUrl),
            "{rejected}"
        );
    }
}

#[test]
fn credentials_are_validated_and_redacted_in_debug_and_display() {
    let token = "sk-private.a_~+/==";
    let secret = UpstreamGatewaySecret::new(token).unwrap();
    let headers = UpstreamGatewayHeaders::new(&secret);
    for formatted in [
        format!("{secret}"),
        format!("{secret:?}"),
        format!("{secret:#?}"),
        format!("{headers}"),
        format!("{headers:?}"),
        format!("{headers:#?}"),
    ] {
        assert_eq!(formatted, "<redacted>");
    }
    assert_eq!(
        headers.as_pairs(),
        [
            ("authorization", "Bearer sk-private.a_~+/=="),
            ("content-type", "application/json")
        ]
    );
    assert!(
        !format!(
            "{:?}",
            endpoint(
                UpstreamGatewayKind::NewApi,
                "https://user:sk-private@gateway.example",
                1
            )
        )
        .contains("sk-private")
    );
    for invalid in ["", "=", "a=b", "sk-private\nattack", "sk-private ", "é"] {
        let error = UpstreamGatewaySecret::new(invalid).unwrap_err();
        assert_eq!(error, UpstreamGatewayError::InvalidApiKey);
        assert!(!format!("{error} {error:?}").contains("sk-private"));
    }
}

#[test]
fn configured_failover_statuses_only_open_cooldown_for_retryable_failures() {
    use UpstreamFailoverDecision::*;
    use UpstreamGatewayKind::*;

    let mut pool = UpstreamGatewayPool::new(
        vec![
            endpoint(OpenAiCompatible, "https://third.example", 20),
            endpoint(NewApi, "https://primary.example", 10),
            endpoint(Sub2Api, "https://backup.example", 10),
        ],
        20,
    )
    .unwrap();

    assert_eq!(pool.select_endpoint(100).map(|(index, _)| index), Some(1));
    assert_eq!(pool.record_failure(1, 100, 401), Ok(AbortAuthError));
    assert_eq!(pool.record_failure(1, 100, 403), Ok(AbortAuthError));
    assert_eq!(pool.select_endpoint(100).map(|(index, _)| index), Some(1));
    assert_eq!(pool.record_failure(1, 100, 429), Ok(RetryNextEndpoint));
    assert_eq!(pool.select_endpoint(101).map(|(index, _)| index), Some(2));
    assert_eq!(pool.record_failure(2, 101, 503), Ok(RetryNextEndpoint));
    assert_eq!(pool.select_endpoint(119).map(|(index, _)| index), Some(0));
    assert_eq!(pool.record_failure(0, 119, 502), Ok(RetryNextEndpoint));
    assert!(pool.select_endpoint(119).is_none());
    assert_eq!(pool.select_endpoint(120).map(|(index, _)| index), Some(1));
    assert_eq!(pool.record_failure(1, 120, 429), Ok(RetryNextEndpoint));
    assert_eq!(pool.record_success(1), Ok(()));
    assert_eq!(pool.select_endpoint(120).map(|(index, _)| index), Some(1));

    for status in [402, 429, 500, 502, 503, 504, 599] {
        assert_eq!(classify_upstream_status(status), RetryNextEndpoint);
    }
    for status in [200, 204, 299] {
        assert_eq!(classify_upstream_status(status), Succeed);
    }
    for status in [302, 400, 404, 422] {
        assert_eq!(classify_upstream_status(status), AbortClientError);
    }
}

#[tokio::test]
async fn response_stream_fails_over_to_secondary_and_respects_cooldown() {
    let primary = MockServer::start().await;
    let secondary = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/relay/v1/responses"))
        .and(header("authorization", "Bearer primary-token"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&primary)
        .await;
    Mock::given(method("POST"))
        .and(path("/backup/v1/responses"))
        .and(header("authorization", "Bearer secondary-token"))
        .and(header("content-type", "application/json"))
        .and(header("x-request-tag", "gateway-test"))
        .respond_with(responses_sse())
        .expect(2)
        .mount(&secondary)
        .await;

    let pool = UpstreamGatewayPool::new(
        vec![
            endpoint(
                UpstreamGatewayKind::Sub2Api,
                &format!("{}/backup", secondary.uri()),
                20,
            ),
            endpoint(
                UpstreamGatewayKind::NewApi,
                &format!("{}/relay/v1/", primary.uri()),
                10,
            ),
        ],
        60_000,
    )
    .unwrap();
    let credentials = ["secondary-token", "primary-token"]
        .into_iter()
        .map(|key| UpstreamGatewaySecret::new(key).unwrap())
        .collect();
    let gateway = Arc::new(UpstreamGateway::new(pool, credentials).unwrap());
    let models = create_models(CreateModelsOptions::default());
    let model = Model {
        id: "gateway-model".into(),
        provider: "gateway-test".into(),
        api: "openai-responses".into(),
        base_url: "a direct URL is not needed".into(),
        ..Default::default()
    };
    models.set_provider(
        create_provider(CreateProviderOptions {
            id: model.provider.clone(),
            api: Some(openai_responses_api().into()),
            ..Default::default()
        })
        .unwrap(),
    );
    let context = Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("Hello".into()),
            timestamp: 0,
        })],
        ..Default::default()
    };
    let options = StreamOptions {
        upstream_gateway: Some(Arc::clone(&gateway)),
        headers: Some(ProviderHeaders::from([
            ("x-request-tag".into(), Some("gateway-test".into())),
            ("x-api-key".into(), Some("direct-provider-only".into())),
        ])),
        max_retries: Some(0),
        ..Default::default()
    };

    let streamed = models
        .complete(&model, &context, options.duplicate().into())
        .await;
    let simple = models
        .complete_simple(
            &model,
            &context,
            SimpleStreamOptions {
                base: options,
                ..Default::default()
            }
            .into(),
        )
        .await;
    for response in [streamed, simple] {
        assert_eq!(
            response.stop_reason,
            StopReason::Stop,
            "{:?}",
            response.error_message
        );
        assert!(
            matches!(response.content.as_slice(), [AssistantContentBlock::Text(text)] if text.text == "Hello")
        );
    }
    assert_eq!(
        gateway.metrics(),
        [
            UpstreamGatewayMetrics {
                successes: 2,
                failures: 0
            },
            UpstreamGatewayMetrics {
                successes: 0,
                failures: 1
            },
        ]
    );

    let primary_requests = primary.received_requests().await.unwrap();
    let secondary_requests = secondary.received_requests().await.unwrap();
    assert_eq!(primary_requests.len(), 1);
    assert_eq!(secondary_requests.len(), 2);
    let first = &primary_requests[0];
    let second = &secondary_requests[0];
    assert_eq!(first.body, second.body);
    assert_eq!(
        second.body_json::<Value>().unwrap()["model"],
        "gateway-model"
    );
    assert!(!first.headers.contains_key("x-api-key"));
    assert!(!second.headers.contains_key("x-api-key"));
}

fn responses_sse() -> ResponseTemplate {
    let body: String = [
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg_test","role":"assistant","status":"in_progress","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"Hello"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"msg_test","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Hello"}]}}),
        json!({"type":"response.completed","response":{"id":"resp_test","status":"completed","usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}),
    ]
    .iter()
    .map(|event| format!("data: {}\n\n", kiana_json::js_object::stringify(event)))
    .collect();
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

#[tokio::test]
async fn anthropic_stream_fails_over_when_primary_transport_times_out() {
    let primary = MockServer::start().await;
    let secondary = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(query_param("beta", "true"))
        .and(header("authorization", "Bearer primary-token"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
        .expect(1)
        .mount(&primary)
        .await;
    let response = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_test\",\"usage\":{\"input_tokens\":1}}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(query_param("beta", "true"))
        .and(header("authorization", "Bearer secondary-token"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(response, "text/event-stream"))
        .expect(1)
        .mount(&secondary)
        .await;
    let pool = UpstreamGatewayPool::new(
        vec![
            endpoint(UpstreamGatewayKind::NewApi, &primary.uri(), 0),
            endpoint(UpstreamGatewayKind::Sub2Api, &secondary.uri(), 1),
        ],
        60_000,
    )
    .unwrap();
    let tokens = ["primary-token", "secondary-token"]
        .into_iter()
        .map(|token| UpstreamGatewaySecret::new(token).unwrap())
        .collect();
    let gateway = Arc::new(UpstreamGateway::new(pool, tokens).unwrap());
    let model = Model {
        id: "gateway-model".into(),
        provider: "anthropic".into(),
        api: "anthropic-messages".into(),
        max_tokens: Some(1024),
        ..Default::default()
    };
    let stream = stream_anthropic(
        &model,
        &normalize_context(&Context::default()),
        AnthropicOptions {
            base: StreamOptions {
                upstream_gateway: Some(Arc::clone(&gateway)),
                timeout_ms: Some(300),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let message = stream.result().await.unwrap();
    assert_eq!(
        message.stop_reason,
        StopReason::Stop,
        "{:?}",
        message.error_message
    );
    let metrics = gateway.metrics();
    assert_eq!(metrics[0].failures, 1);
    assert_eq!(metrics[1].successes, 1);
}

#[test]
fn cooldown_handles_out_of_order_reports_and_the_clock_limit() {
    let mut pool = UpstreamGatewayPool::new(
        vec![endpoint(
            UpstreamGatewayKind::NewApi,
            "https://gateway.example",
            0,
        )],
        50,
    )
    .unwrap();
    pool.record_failure(0, u64::MAX - 49, 429).unwrap();
    pool.record_failure(0, u64::MAX - 60, 503).unwrap();
    assert!(pool.select_endpoint(u64::MAX - 60).is_none());
    assert!(pool.select_endpoint(u64::MAX).is_none());
}

#[test]
fn chat_request_uses_kiana_json_and_keeps_transport_values_out_of_debug() {
    let pool = UpstreamGatewayPool::new(
        vec![endpoint(
            UpstreamGatewayKind::NewApi,
            "https://gateway.example/relay/v1/",
            0,
        )],
        50,
    )
    .unwrap();
    let token = "sk-private";
    let secret = UpstreamGatewaySecret::new(token).unwrap();
    let payload = json!({"10": 1.0, "2": -0.0, "query": "\n你好", "private": token});
    let request = pool.build_chat_request(0, &secret, &payload).unwrap();
    assert_eq!(
        request.url.as_str(),
        "https://gateway.example/relay/v1/chat/completions"
    );
    assert_eq!(request.endpoint_index, 0);
    assert_eq!(request.timeout_ms, 1_500);
    assert_eq!(
        request.headers.as_pairs()[0],
        ("authorization", "Bearer sk-private")
    );
    assert_eq!(
        request.body,
        r#"{"2":0,"10":1,"query":"\n你好","private":"sk-private"}"#
    );
    let formatted = format!("{request:#?}");
    assert!(formatted.contains("<redacted>"));
    assert!(!formatted.contains(token));
    for invalid in [Value::Null, json!([1, 2]), json!("{}")] {
        assert_eq!(
            pool.build_chat_request(0, &secret, &invalid).unwrap_err(),
            UpstreamGatewayError::ExpectedQueryObject
        );
    }
    assert_eq!(
        pool.build_chat_request(3, &secret, &payload).unwrap_err(),
        UpstreamGatewayError::UnknownEndpoint(3)
    );
}

#[test]
fn new_api_quota_normalizes_available_usage_and_unlimited() {
    use UpstreamGatewayKind::NewApi;

    let finite = parse_quota_snapshot(
        NewApi,
        r#"{"code":true,"data":{"total_available":24,"total_used":8,"unlimited_quota":false}}"#,
        42,
    )
    .unwrap();
    assert_eq!(
        finite,
        UpstreamQuotaSnapshot {
            remaining_quota: Some(24.0),
            used_quota: Some(8.0),
            currency_unit: "quota".into(),
            rate_limit_rpm: None,
            checked_at_ms: 42,
            unlimited: false,
        }
    );
    let unlimited = parse_quota_snapshot(
        NewApi,
        r#"{"data":{"total_available":0,"total_used":8,"unlimited_quota":true}}"#,
        42,
    )
    .unwrap();
    assert_eq!(unlimited.remaining_quota, None);
    assert!(unlimited.unlimited);
    let owner_capped = parse_quota_snapshot(NewApi, r#"{"data":{"total_available":24,"total_used":8,"unlimited_quota":true,"user_quota":{"total_available":3}}}"#, 42).unwrap();
    assert_eq!(owner_capped.remaining_quota, Some(3.0));
    assert!(!owner_capped.unlimited);
}

#[test]
fn sub2api_quota_accepts_normalized_and_native_usage_shapes() {
    use UpstreamGatewayKind::Sub2Api;

    let explicit = parse_quota_snapshot(Sub2Api, r#"{"remaining_quota":12.75,"used_quota":"5.25","currency_unit":"EUR","rate_limit_rpm":60}"#, 456).unwrap();
    assert_eq!(
        explicit,
        UpstreamQuotaSnapshot {
            remaining_quota: Some(12.75),
            used_quota: Some(5.25),
            currency_unit: "EUR".into(),
            rate_limit_rpm: Some(60),
            checked_at_ms: 456,
            unlimited: false,
        }
    );
    let native = parse_quota_snapshot(
        Sub2Api,
        r#"{"data":{"balance":20,"remaining":"12.75","isValid":true,"unit":"USD"}}"#,
        456,
    )
    .unwrap();
    assert_eq!(native.remaining_quota, Some(12.75));
    assert_eq!(native.used_quota, None);
    assert_eq!(native.currency_unit, "USD");
    let alias = parse_quota_snapshot(Sub2Api, r#"{"remain_quota":"6.5"}"#, 456).unwrap();
    assert_eq!(alias.remaining_quota, Some(6.5));
    let negative = parse_quota_snapshot(Sub2Api, r#"{"balance":-1,"isValid":true}"#, 456).unwrap();
    assert_eq!(negative.remaining_quota, Some(-1.0));
    let unlimited = parse_quota_snapshot(
        Sub2Api,
        r#"{"remaining":-1,"isValid":true,"subscription":{"daily_limit_usd":null}}"#,
        456,
    )
    .unwrap();
    assert_eq!(unlimited.remaining_quota, None);
    assert!(unlimited.unlimited);
}

#[test]
fn malformed_and_rejected_quota_responses_return_sanitized_errors() {
    use UpstreamGatewayKind::*;

    for body in [
        "invalid JSON containing sk-private",
        r#"{"code":false,"message":"sk-private","data":{"total_available":24}}"#,
        r#"{"data":{"isValid":false,"remaining_quota":1}}"#,
        r#"{"data":{"total_available":"Infinity"}}"#,
        r#"{"data":{"total_available":1e400}}"#,
        r#"{"data":{"total_available":" "}}"#,
        r#"{"data":{"total_available":"\ufeff"}}"#,
        "[]",
    ] {
        let error = parse_quota_snapshot(NewApi, body, 0).unwrap_err();
        assert_eq!(error, UpstreamGatewayError::InvalidQuotaData);
        assert!(!format!("{error} {error:?}").contains("sk-private"));
    }
    assert_eq!(
        parse_quota_snapshot(OpenAiCompatible, "{}", 0),
        Err(UpstreamGatewayError::UnsupportedQuota)
    );
    let invalid_optional_fields = parse_quota_snapshot(
        Sub2Api,
        r#"{"remaining_quota":1,"currency_unit":"not a currency","rate_limit_rpm":4294967296}"#,
        0,
    )
    .unwrap();
    assert_eq!(invalid_optional_fields.rate_limit_rpm, None);
    assert_eq!(invalid_optional_fields.currency_unit, "USD");
}
