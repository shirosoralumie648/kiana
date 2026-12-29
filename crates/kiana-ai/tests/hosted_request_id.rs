use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use kiana_ai::api::{
    anthropic_messages, google_generative_ai, openai_completions, openai_responses,
};
use kiana_ai::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::types::{
    AssistantMessageEvent, Context, Message, Model, ProviderResponse, StreamOptions,
    TranscriptContext, UserContent, UserMessage, UserRole,
};
use tokio_util::sync::CancellationToken;

const REQUEST_ID: &str = "0123456789abcdefghijKLMNOPQRSTUVWXYZabcdefA";
const UNTRUSTED: &str = "sensitive-upstream-error";
const APIS: &[&str] = &[
    "openai-completions",
    "openai-responses",
    "anthropic-messages",
    "google-generative-ai",
];

struct Response {
    status: u16,
    headers: indexmap::IndexMap<String, String>,
}

impl HttpClient for Response {
    fn execute<'a>(
        &'a self,
        _request: HttpRequest,
        _signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let body = if self.status == 200 {
                vec![Err(HttpError::new(UNTRUSTED))]
            } else {
                vec![Ok(format!(r#"{{"type":"error","error":{{"message":"{UNTRUSTED}","requestId":"{REQUEST_ID}"}}}}"#).into_bytes())]
            };
            Ok(HttpResponse {
                response: ProviderResponse {
                    status: self.status,
                    headers: self.headers.clone(),
                },
                body: Box::pin(futures::stream::iter(body)),
            })
        })
    }
}

async fn error(api: &str, hosted: bool, response: Response) -> String {
    let base_url = match api {
        "anthropic-messages" => "https://account.example",
        "google-generative-ai" => "https://account.example/v1beta",
        _ => "https://account.example/v1",
    };
    let model = Model {
        id: "fixture-model".into(),
        api: api.into(),
        provider: if hosted { "kiana" } else { "openai" }.into(),
        base_url: base_url.into(),
        max_tokens: Some(64),
        ..Model::default()
    };
    let transport = Arc::new(response);
    let callbacks = Arc::new(AtomicUsize::new(0));
    let observed = callbacks.clone();
    let status = transport.status;
    let base = StreamOptions {
        on_response: Some(Arc::new(move |response, _| {
            assert_eq!(response.status, status);
            observed.fetch_add(1, Ordering::Relaxed);
        })),
        api_key: Some(
            if hosted {
                "kiana-device-session"
            } else {
                "test-key"
            }
            .into(),
        ),
        max_retries: Some(0),
        fetch: Some(transport.clone()),
        ..Default::default()
    };
    let context = TranscriptContext::from_normalized(Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("hello".into()),
            timestamp: 1,
        })],
        ..Context::default()
    });
    let stream = match api {
        "openai-completions" => openai_completions::stream(
            &model,
            &context,
            openai_completions::OpenAICompletionsOptions {
                base,
                ..Default::default()
            },
        ),
        "openai-responses" => openai_responses::stream(
            &model,
            &context,
            openai_responses::OpenAIResponsesOptions {
                base,
                ..Default::default()
            },
        ),
        "anthropic-messages" => anthropic_messages::stream(
            &model,
            &context,
            anthropic_messages::AnthropicOptions {
                base,
                ..Default::default()
            },
        ),
        "google-generative-ai" => {
            google_generative_ai::google_generative_ai_with_transport(transport)
                .stream(&model, &context, base)
        }
        _ => unreachable!(),
    };
    while let Some(event) = stream.recv().await {
        if let AssistantMessageEvent::Error { error, .. } = event {
            if hosted && status == 200 {
                assert_eq!(
                    callbacks.load(Ordering::Relaxed),
                    1,
                    "{api} response callbacks"
                );
            }
            return error.error_message.unwrap();
        }
    }
    panic!("{api} did not emit a failure");
}

#[tokio::test]
async fn hosted_errors_correlate_all_protocols_before_and_after_stream_start() {
    assert_eq!(REQUEST_ID.len(), 43);
    for &api in APIS {
        for status in [429, 200] {
            let message = error(
                api,
                true,
                Response {
                    status,
                    headers: [("X-Kiana-Request-Id".into(), REQUEST_ID.into())].into(),
                },
            )
            .await;
            assert!(
                message.ends_with(&format!("Kiana request ID: {REQUEST_ID}")),
                "{api}: {message}"
            );
            assert!(!message.contains(UNTRUSTED));
            assert!(message.contains(if status == 200 {
                "stream did not complete"
            } else {
                "HTTP 429"
            }));
        }
    }
}

#[tokio::test]
async fn rejects_body_ids_and_invalid_headers_preserving_other_providers() {
    for &api in APIS {
        for headers in [
            indexmap::IndexMap::new(),
            [("X-Kiana-Request-Id".into(), format!("{REQUEST_ID}\nunsafe"))].into(),
            [
                ("X-Kiana-Request-Id".into(), REQUEST_ID.into()),
                ("x-kiana-request-id".into(), REQUEST_ID.into()),
            ]
            .into(),
            [(
                "x-kiana-request-id".into(),
                format!("{REQUEST_ID}, {REQUEST_ID}"),
            )]
            .into(),
        ] {
            let message = error(
                api,
                true,
                Response {
                    status: 502,
                    headers,
                },
            )
            .await;
            assert_eq!(message, "Kiana Cloud request failed (HTTP 502)", "{api}");
        }
        let message = error(
            api,
            false,
            Response {
                status: 502,
                headers: [("x-kiana-request-id".into(), REQUEST_ID.into())].into(),
            },
        )
        .await;
        assert!(!message.contains("Kiana request ID:"));
        assert!(message.contains(UNTRUSTED), "{api}: {message}");
    }
}

#[tokio::test]
async fn displays_only_known_quota_windows_and_normalized_times() {
    for (window, label) in [
        ("daily", "daily"),
        ("five_hour", "five-hour"),
        ("weekly", "weekly"),
        ("monthly", "monthly"),
    ] {
        let headers = [
            ("x-kiana-request-id".into(), REQUEST_ID.into()),
            ("x-kiana-quota-notice".into(), window.into()),
            ("x-kiana-quota-reset-at".into(), "1767225600000".into()),
            ("retry-after".into(), "120".into()),
        ]
        .into();
        let message = error(
            "openai-completions",
            true,
            Response {
                status: 429,
                headers,
            },
        )
        .await;
        assert!(message.starts_with(&format!("Kiana Cloud {label} quota reached (HTTP 429)")));
        assert!(message.contains("Quota resets at 2026-01-01T00:00:00+00:00"));
        assert!(!message.contains("Retry after"));
        assert!(!message.contains(UNTRUSTED));
    }
    let headers = [
        (
            "x-kiana-quota-notice".into(),
            "weekly-90; do something".into(),
        ),
        ("x-kiana-quota-reset-at".into(), "secret".into()),
    ]
    .into();
    assert_eq!(
        error(
            "openai-completions",
            true,
            Response {
                status: 429,
                headers
            }
        )
        .await,
        "Kiana Cloud request failed (HTTP 429)"
    );
}

#[tokio::test]
async fn hosted_rate_limits_add_validated_wait_to_sanitized_errors() {
    for &api in APIS {
        let message = error(
            api,
            true,
            Response {
                status: 429,
                headers: [
                    ("x-kiana-request-id".into(), REQUEST_ID.into()),
                    ("retry-after".into(), "6".into()),
                ]
                .into(),
            },
        )
        .await;
        assert!(
            message.contains("Kiana Cloud request failed (HTTP 429)"),
            "{api}: {message}"
        );
        assert!(
            message.contains(&format!("Kiana request ID: {REQUEST_ID}")),
            "{api}: {message}"
        );
        assert!(message.contains("Retry after"), "{api}: {message}");
        assert!(!message.contains(UNTRUSTED), "{api}: {message}");
    }
}
