//! OpenAI Responses 服务端联网搜索（`{"type":"web_search"}`）的请求体、流式解析与
//! 用量统计测试。

use crate::mock_http;

use std::sync::Arc;

use kiana_ai::api::openai_responses::{OpenAIResponsesOptions, stream_simple};
use kiana_ai::api::openai_responses_shared::process_responses_stream;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, CitationKind, Context, Model, SimpleStreamOptions,
    StopReason, StreamOptions, Tool,
};
use serde_json::{Value, json};

fn completed_sse() -> mock_http::MockResponse {
    mock_http::MockResponse::sse(&[json!({
        "type": "response.completed",
        "sequence_number": 0,
        "response": {
            "id": "resp_test",
            "status": "completed",
            "usage": { "input_tokens": 1, "output_tokens": 1, "total_tokens": 2 },
        },
    })])
}

fn local_web_search_tool() -> Tool {
    Tool {
        name: "web_search".into(),
        description: "local search".into(),
        parameters: json!({ "type": "object", "properties": {} }),
        constrained_sampling: None,
    }
}

fn extra_with(values: Value) -> kiana_ai::types::JsonObject {
    values
        .as_object()
        .expect("object")
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

async fn capture_payload(
    model: &Model,
    context: &kiana_ai::types::TranscriptContext,
    extra: Value,
) -> Value {
    let mock = mock_http::MockHttp::single(completed_sse());
    let options = OpenAIResponsesOptions {
        base: StreamOptions {
            api_key: Some("sk-test-key".into()),
            fetch: Some(Arc::new(mock.clone())),
            extra: extra_with(extra),
            ..Default::default()
        },
        ..Default::default()
    };
    let _ = mock_http::run_responses(model, context, options).await;
    mock.last_body()
}

fn server_web_search_tool(payload: &Value) -> Option<Value> {
    payload["tools"]
        .as_array()?
        .iter()
        .find(|tool| tool["type"] == "web_search")
        .cloned()
}

#[tokio::test]
async fn stream_simple_forwards_web_search_opt_in() {
    let model = mock_http::catalog_model("openai", "gpt-5.4");
    let mock = mock_http::MockHttp::single(completed_sse());
    let options = SimpleStreamOptions {
        base: StreamOptions {
            api_key: Some("sk-test-key".into()),
            fetch: Some(Arc::new(mock.clone())),
            extra: extra_with(json!({ "webSearch": true, "webSearchMaxUses": 4 })),
            ..Default::default()
        },
        ..Default::default()
    };
    let output = stream_simple(&model, &mock_http::text_context("hi"), options)
        .expect("streamSimple returns a stream")
        .result()
        .await
        .expect("stream result");
    assert_eq!(output.stop_reason, StopReason::Stop);
    let payload = mock.last_body();
    assert_eq!(
        server_web_search_tool(&payload),
        Some(json!({ "type": "web_search" }))
    );
}

#[tokio::test]
async fn omits_server_web_search_tool_without_opt_in_or_with_local_search() {
    let model = mock_http::catalog_model("openai", "gpt-5.4");
    let context = mock_http::text_context("hi");

    let payload = capture_payload(&model, &context, json!({})).await;
    assert_eq!(server_web_search_tool(&payload), None);
    assert!(payload.get("tools").is_none());

    let payload = capture_payload(&model, &context, json!({ "webSearch": false })).await;
    assert_eq!(server_web_search_tool(&payload), None);

    let mut other = model.clone();
    other.provider = "openrouter".into();
    other.base_url = "https://openrouter.ai/api/v1".into();
    let payload = capture_payload(&other, &context, json!({ "webSearch": true })).await;
    assert_eq!(server_web_search_tool(&payload), None);

    let with_local = mock_http::context_with(&Context {
        messages: vec![mock_http::user("hi")],
        tools: Some(vec![local_web_search_tool()]),
        ..Context::default()
    });
    let payload = capture_payload(&model, &with_local, json!({ "webSearch": true })).await;
    assert_eq!(server_web_search_tool(&payload), None);
}

fn annotation(url: &str, title: &str) -> Value {
    json!({
        "type": "url_citation",
        "url": url,
        "title": title,
        "start_index": 0,
        "end_index": 2,
    })
}

fn web_search_events() -> Vec<Value> {
    let citation_a = annotation("https://example.com/a", "A");
    let citation_b = annotation("https://example.com/b", "B");
    vec![
        json!({
            "type": "response.output_item.added",
            "sequence_number": 0,
            "output_index": 0,
            "item": { "type": "web_search_call", "id": "ws_1", "status": "in_progress" },
        }),
        json!({
            "type": "response.web_search_call.in_progress",
            "sequence_number": 1,
            "output_index": 0,
            "item_id": "ws_1",
        }),
        json!({
            "type": "response.web_search_call.searching",
            "sequence_number": 2,
            "output_index": 0,
            "item_id": "ws_1",
        }),
        json!({
            "type": "response.web_search_call.completed",
            "sequence_number": 3,
            "output_index": 0,
            "item_id": "ws_1",
        }),
        json!({
            "type": "response.output_item.added",
            "sequence_number": 4,
            "output_index": 1,
            "item": {
                "type": "message",
                "id": "msg_1",
                "status": "in_progress",
                "role": "assistant",
                "content": [],
            },
        }),
        json!({
            "type": "response.output_text.delta",
            "sequence_number": 5,
            "output_index": 1,
            "content_index": 0,
            "delta": "答案",
        }),
        json!({
            "type": "response.output_text.annotation.added",
            "sequence_number": 6,
            "output_index": 1,
            "content_index": 0,
            "annotation": citation_a,
        }),
        json!({
            "type": "response.content_part.done",
            "sequence_number": 7,
            "output_index": 1,
            "content_index": 0,
            "part": {
                "type": "output_text",
                "text": "答案",
                "annotations": [citation_a.clone(), citation_b.clone()],
            },
        }),
        json!({
            "type": "response.output_item.done",
            "sequence_number": 8,
            "output_index": 0,
            "item": {
                "type": "web_search_call",
                "id": "ws_1",
                "status": "completed",
                "action": { "type": "search", "query": "kiana" },
            },
        }),
        json!({
            "type": "response.output_item.done",
            "sequence_number": 9,
            "output_index": 1,
            "item": {
                "type": "message",
                "id": "msg_1",
                "status": "completed",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "答案",
                    "annotations": [citation_a.clone(), citation_b.clone()],
                }],
            },
        }),
        json!({
            "type": "response.completed",
            "sequence_number": 10,
            "response": {
                "id": "resp_1",
                "status": "completed",
                "output": [
                    {
                        "type": "web_search_call",
                        "id": "ws_1",
                        "status": "completed",
                        "action": { "type": "search", "query": "kiana" },
                    },
                    {
                        "type": "message",
                        "id": "msg_1",
                        "status": "completed",
                        "role": "assistant",
                        "content": [{
                            "type": "output_text",
                            "text": "答案",
                            "annotations": [citation_a.clone(), citation_b.clone()],
                        }],
                    },
                ],
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 5,
                    "total_tokens": 15,
                    "tool_usage": { "web_search": { "num_requests": 2 } },
                },
            },
        }),
    ]
}

async fn run_events(events: Vec<Value>) -> AssistantMessage {
    let model = mock_http::catalog_model("openai", "gpt-5.4");
    let mut output = mock_http::responses_output(&model);
    let stream = AssistantMessageEventStream::new();
    process_responses_stream(
        mock_http::event_stream(events),
        &mut output,
        &stream,
        &model,
        None,
    )
    .await
    .expect("process");
    output
}

#[tokio::test]
async fn parses_web_search_call_citations_and_usage() {
    let output = run_events(web_search_events()).await;

    assert_eq!(output.stop_reason, StopReason::Stop);
    assert_eq!(output.usage.web_search_requests, 2);
    assert_eq!(
        output
            .content
            .iter()
            .filter(|block| matches!(block, AssistantContentBlock::WebSearchCall(_)))
            .count(),
        1,
        "{:?}",
        output.content
    );
    match output
        .content
        .iter()
        .find(|block| matches!(block, AssistantContentBlock::WebSearchCall(_)))
    {
        Some(AssistantContentBlock::WebSearchCall(call)) => {
            assert_eq!(call.id, "ws_1");
            assert_eq!(call.status.as_deref(), Some("completed"));
            assert_eq!(
                call.action,
                Some(json!({ "type": "search", "query": "kiana" }))
            );
        }
        other => panic!("expected web_search_call, got {other:?}"),
    }
    let citations: Vec<_> = output
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Citation(citation) => Some(citation),
            _ => None,
        })
        .collect();
    assert_eq!(citations.len(), 2, "重复上报的引用要去重: {citations:?}");
    assert_eq!(citations[0].kind, CitationKind::UrlCitation);
    assert_eq!(citations[0].url, "https://example.com/a");
    assert_eq!(citations[0].title.as_deref(), Some("A"));
    assert_eq!(citations[0].start_index, Some(0));
    assert_eq!(citations[0].end_index, Some(2));
    assert_eq!(citations[1].url, "https://example.com/b");
    assert!(
        output
            .content
            .iter()
            .any(|block| matches!(block, AssistantContentBlock::Text(text) if text.text == "答案"))
    );
}

#[tokio::test]
async fn terminal_response_output_backfills_search_call_and_citations() {
    let events = vec![json!({
        "type": "response.completed",
        "sequence_number": 0,
        "response": {
            "id": "resp_2",
            "status": "completed",
            "output": [
                {
                    "type": "web_search_call",
                    "id": "ws_2",
                    "status": "completed",
                    "action": { "type": "search", "query": "rust" },
                },
                {
                    "type": "message",
                    "id": "msg_2",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{
                        "type": "output_text",
                        "text": "答案",
                        "annotations": [annotation("https://example.com/c", "C")],
                    }],
                },
            ],
            "usage": {
                "input_tokens": 4,
                "output_tokens": 3,
                "total_tokens": 7,
                "server_tool_use": { "web_search_requests": 1 },
            },
        },
    })];
    let output = run_events(events).await;
    assert_eq!(output.usage.web_search_requests, 1);
    assert!(matches!(
        &output.content[0],
        AssistantContentBlock::WebSearchCall(call) if call.id == "ws_2" && call.status.as_deref() == Some("completed")
    ));
    assert!(matches!(
        &output.content[1],
        AssistantContentBlock::Citation(citation)
            if citation.kind == CitationKind::UrlCitation && citation.url == "https://example.com/c"
    ));
}
