//! `openai-completions-raw-stop-reason.test.ts`。

use crate::mock_http;

use kiana_ai::types::StopReason;
use serde_json::json;

fn model() -> kiana_ai::types::Model {
    let mut model = mock_http::catalog_model("openai", "gpt-4o-mini");
    model.api = "openai-completions".into();
    model.compat = None;
    model
}

#[tokio::test]
async fn preserves_raw_finish_reasons_for_successful_stops() {
    let mock = mock_http::MockHttp::single(mock_http::MockResponse::sse(&[json!({
        "id": "chatcmpl-1",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
    })]));
    let message = mock_http::run_completions_simple(
        &model(),
        &mock_http::text_context("hello"),
        mock_http::simple_options(&mock, "test"),
    )
    .await;

    assert_eq!(message.stop_reason, StopReason::Stop);
    assert_eq!(message.raw_stop_reason.as_deref(), Some("stop"));
    assert_eq!(message.error_message, None);
}

#[tokio::test]
async fn preserves_raw_finish_reasons_for_provider_error_stops() {
    let mock = mock_http::MockHttp::single(mock_http::MockResponse::sse(&[json!({
        "id": "chatcmpl-2",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "content_filter" }],
    })]));
    let message = mock_http::run_completions_simple(
        &model(),
        &mock_http::text_context("hello"),
        mock_http::simple_options(&mock, "test"),
    )
    .await;

    assert_eq!(message.stop_reason, StopReason::Error);
    assert_eq!(message.raw_stop_reason.as_deref(), Some("content_filter"));
    assert_eq!(
        message.error_message.as_deref(),
        Some("Provider finish_reason: content_filter")
    );
}

#[tokio::test]
async fn streams_explicit_refusal_separately_and_keeps_the_provider_finish_reason() {
    use kiana_ai::model_refusal::MODEL_REFUSAL_DIAGNOSTIC;
    use kiana_ai::types::AssistantMessageEvent;

    for (reason, expected) in [
        ("stop", StopReason::Error),
        ("content_filter", StopReason::Error),
        ("length", StopReason::Length),
    ] {
        let mock = mock_http::MockHttp::single(mock_http::MockResponse::sse(&[
            json!({"choices":[{"delta":{"role":"assistant","content":""}}]}),
            json!({"choices":[{"delta":{"content":"Partial answer.","refusal":"无法完成"}}]}),
            json!({"choices":[{"delta":{"refusal":"这个虚构请求。"}}]}),
            json!({"choices":[{"delta":{},"finish_reason":reason}]}),
        ]));
        let stream = kiana_ai::api::openai_completions::stream_simple(
            &model(),
            &mock_http::text_context("hello"),
            mock_http::simple_options(&mock, "test"),
        )
        .unwrap();
        let mut deltas = Vec::new();
        while let Some(event) = stream.recv().await {
            if let AssistantMessageEvent::TextDelta {
                content_index,
                delta,
                ..
            } = event
            {
                deltas.push((content_index, delta));
            }
        }
        assert_eq!(
            deltas,
            [
                (0, "Partial answer.".to_owned()),
                (1, "\n\n模型拒答：无法完成".to_owned()),
                (1, "这个虚构请求。".to_owned()),
            ],
        );
        let message = stream.result().await.unwrap();
        assert_eq!(mock.requests().len(), 1);
        assert_eq!(message.stop_reason, expected);
        assert_eq!(message.raw_stop_reason.as_deref(), Some(reason));
        assert!(message.is_model_refusal());

        let replay = json!(message);
        assert_eq!(replay["diagnostics"][0]["type"], MODEL_REFUSAL_DIAGNOSTIC);
        assert_eq!(replay["diagnostics"][0]["details"]["contentIndex"], 1);
        assert_eq!(replay["content"][0]["text"], "Partial answer.");
        assert_eq!(
            replay["content"][1]["text"],
            "\n\n模型拒答：无法完成这个虚构请求。"
        );
        if reason == "content_filter" {
            assert_eq!(
                replay["errorMessage"],
                "Provider finish_reason: content_filter"
            );
        }
    }
}

#[tokio::test]
async fn empty_and_null_refusals_leave_the_response_empty() {
    let mock = mock_http::MockHttp::single(mock_http::MockResponse::sse(&[
        json!({"choices":[{"delta":{"refusal":null}}]}),
        json!({"choices":[{"delta":{"refusal":""},"finish_reason":"stop"}]}),
    ]));
    let message = mock_http::run_completions_simple(
        &model(),
        &mock_http::text_context("hello"),
        mock_http::simple_options(&mock, "test"),
    )
    .await;

    assert_eq!(message.stop_reason, StopReason::Stop);
    assert!(message.content.is_empty());
    assert!(!message.is_model_refusal());
}
