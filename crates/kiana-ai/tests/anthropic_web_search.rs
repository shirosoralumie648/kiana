//! Anthropic Messages 服务端联网搜索（`web_search_20250305`）的请求体、流式解析、
//! `pause_turn` 续跑与用量统计测试。

use crate::api_anthropic_codex as harness;

use std::sync::{Arc, Mutex};

use harness::{MockHttpClient, MockResponse, context, context_with_tools};
use kiana_ai::api::anthropic_messages::{AnthropicOptions, stream, stream_simple};
use kiana_ai::types::{
    AssistantContentBlock, CitationKind, Message, SimpleStreamOptions, StopReason, Tool,
    UserMessage, UserRole,
};
use serde_json::{Value, json};

fn sse(events: &[Value]) -> String {
    let mut body = String::new();
    for event in events {
        let kind = event["type"].as_str().expect("event type");
        body.push_str(&format!("event: {kind}\ndata: {event}\n\n"));
    }
    body
}

fn user_message(text: &str) -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content: kiana_ai::types::UserContent::Text(text.into()),
        timestamp: 1,
    })
}

fn model(provider: &str) -> kiana_ai::types::Model {
    let base_url = if provider == "openrouter" {
        "https://openrouter.ai/api/v1"
    } else {
        "https://api.anthropic.com"
    };
    harness::model("claude-sonnet-4-5", provider, base_url)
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
    model: &kiana_ai::types::Model,
    context: &kiana_ai::types::TranscriptContext,
    extra: Value,
) -> Value {
    let captured = Arc::new(Mutex::new(None::<Value>));
    let captured_for_callback = captured.clone();
    let fetch = MockHttpClient::fixed(MockResponse::json(400, "{}"));
    let mut base = harness::stream_options(fetch);
    base.extra = extra_with(extra);
    base.on_payload = Some(Arc::new(move |payload: Value, _model| {
        *captured_for_callback.lock().unwrap() = Some(payload);
        None
    }));
    let options = SimpleStreamOptions {
        base,
        ..Default::default()
    };
    if let Ok(stream) = stream_simple(model, context, options) {
        let _ = stream.result().await;
    }
    captured.lock().unwrap().clone().expect("payload")
}

fn web_search_tool(payload: &Value) -> Option<Value> {
    payload["tools"].as_array().and_then(|tools| {
        tools
            .iter()
            .find(|tool| tool["type"] == "web_search_20250305")
            .cloned()
    })
}

#[tokio::test]
async fn adds_server_web_search_tool_with_default_and_configured_max_uses() {
    let model = model("anthropic");
    let context = context(None, vec![user_message("hi")]);

    let payload = capture_payload(&model, &context, json!({ "webSearch": true })).await;
    assert_eq!(
        web_search_tool(&payload),
        Some(json!({
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 8,
        }))
    );

    let payload = capture_payload(
        &model,
        &context,
        json!({ "webSearch": true, "webSearchMaxUses": 3 }),
    )
    .await;
    assert_eq!(
        web_search_tool(&payload),
        Some(json!({
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 3,
        }))
    );

    // 0 不是合法的 max_uses，回落到默认值。
    let payload = capture_payload(
        &model,
        &context,
        json!({ "webSearch": true, "webSearchMaxUses": 0 }),
    )
    .await;
    assert_eq!(
        web_search_tool(&payload).and_then(|tool| tool["max_uses"].as_u64()),
        Some(8)
    );
}

#[tokio::test]
async fn omits_server_web_search_tool_without_opt_in_or_with_local_search() {
    let anthropic_model = model("anthropic");
    let context = context(None, vec![user_message("hi")]);

    let payload = capture_payload(&anthropic_model, &context, json!({})).await;
    assert_eq!(web_search_tool(&payload), None);
    assert!(payload.get("tools").is_none());

    let payload = capture_payload(&anthropic_model, &context, json!({ "webSearch": false })).await;
    assert_eq!(web_search_tool(&payload), None);

    let payload =
        capture_payload(&model("openrouter"), &context, json!({ "webSearch": true })).await;
    assert_eq!(web_search_tool(&payload), None);

    let with_local = context_with_tools(
        None,
        vec![user_message("hi")],
        vec![local_web_search_tool()],
    );
    let payload =
        capture_payload(&anthropic_model, &with_local, json!({ "webSearch": true })).await;
    assert_eq!(web_search_tool(&payload), None);
}

#[tokio::test]
async fn parses_server_search_blocks_citations_and_usage() {
    let events = vec![
        json!({
            "type": "message_start",
            "message": {
                "id": "msg_search",
                "usage": { "input_tokens": 10, "output_tokens": 0 },
            },
        }),
        json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": {
                "type": "server_tool_use",
                "id": "srvtoolu_1",
                "name": "web_search",
                "input": {},
            },
        }),
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "input_json_delta", "partial_json": "{\"query\":\"kiana\"}" },
        }),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({
            "type": "content_block_start",
            "index": 1,
            "content_block": {
                "type": "web_search_tool_result",
                "tool_use_id": "srvtoolu_1",
                "content": [{
                    "type": "web_search_result",
                    "url": "https://example.com/a",
                    "title": "Kiana",
                    "encrypted_content": "enc",
                }],
            },
        }),
        json!({ "type": "content_block_stop", "index": 1 }),
        json!({
            "type": "content_block_start",
            "index": 2,
            "content_block": { "type": "text", "text": "" },
        }),
        json!({
            "type": "content_block_delta",
            "index": 2,
            "delta": { "type": "text_delta", "text": "答案" },
        }),
        json!({
            "type": "content_block_delta",
            "index": 2,
            "delta": {
                "type": "citations_delta",
                "citation": {
                    "type": "web_search_result_location",
                    "url": "https://example.com/a",
                    "title": "Kiana",
                    "cited_text": "Kiana 文档",
                    "encrypted_index": "idx_1",
                    "start_index": 0,
                    "end_index": 2,
                },
            },
        }),
        json!({
            "type": "content_block_delta",
            "index": 2,
            "delta": {
                "type": "citations_delta",
                "citation": {
                    "type": "url_citation",
                    "url": "https://example.com/b",
                    "title": "B",
                },
            },
        }),
        json!({ "type": "content_block_stop", "index": 2 }),
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": "end_turn" },
            "usage": {
                "output_tokens": 6,
                "server_tool_use": { "web_search_requests": 2 },
            },
        }),
        json!({ "type": "message_stop" }),
    ];
    let fetch = MockHttpClient::fixed(MockResponse::sse(sse(&events)));
    let options = AnthropicOptions {
        base: harness::stream_options(fetch),
        ..Default::default()
    };
    let output = stream(
        &model("anthropic"),
        &context(None, vec![user_message("hi")]),
        options,
    )
    .result()
    .await
    .expect("stream result");

    assert_eq!(output.stop_reason, StopReason::Stop);
    assert!(
        !output
            .content
            .iter()
            .any(|block| matches!(block, AssistantContentBlock::ToolCall(_))),
        "服务端搜索不能被当成需要本地执行的工具"
    );
    assert_eq!(output.content.len(), 5, "{:?}", output.content);

    match &output.content[0] {
        AssistantContentBlock::ServerToolUse(block) => {
            assert_eq!(block.id, "srvtoolu_1");
            assert_eq!(block.name, "web_search");
            assert_eq!(block.input.get("query"), Some(&json!("kiana")));
        }
        other => panic!("expected server_tool_use, got {other:?}"),
    }
    match &output.content[1] {
        AssistantContentBlock::WebSearchToolResult(block) => {
            assert_eq!(block.tool_use_id, "srvtoolu_1");
            assert_eq!(block.content[0]["url"], "https://example.com/a");
            assert_eq!(block.is_error, None);
        }
        other => panic!("expected web_search_tool_result, got {other:?}"),
    }
    match &output.content[2] {
        AssistantContentBlock::Text(block) => assert_eq!(block.text, "答案"),
        other => panic!("expected text, got {other:?}"),
    }
    match &output.content[3] {
        AssistantContentBlock::Citation(citation) => {
            assert_eq!(citation.kind, CitationKind::WebSearchResultLocation);
            assert_eq!(citation.url, "https://example.com/a");
            assert_eq!(citation.title.as_deref(), Some("Kiana"));
            assert_eq!(citation.cited_text.as_deref(), Some("Kiana 文档"));
            assert_eq!(citation.encrypted_index.as_deref(), Some("idx_1"));
            assert_eq!(citation.start_index, Some(0));
            assert_eq!(citation.end_index, Some(2));
        }
        other => panic!("expected citation, got {other:?}"),
    }
    match &output.content[4] {
        AssistantContentBlock::Citation(citation) => {
            assert_eq!(citation.kind, CitationKind::UrlCitation);
            assert_eq!(citation.url, "https://example.com/b");
            assert_eq!(citation.title.as_deref(), Some("B"));
            assert_eq!(citation.cited_text, None);
            assert_eq!(citation.encrypted_index, None);
            assert_eq!(citation.start_index, None);
            assert_eq!(citation.end_index, None);
        }
        other => panic!("expected second citation, got {other:?}"),
    }
    assert_eq!(output.usage.web_search_requests, 2);
}

fn text_round_events(
    text: &str,
    stop_reason: &str,
    input: u64,
    output: u64,
    searches: u64,
) -> Vec<Value> {
    let mut events = vec![
        json!({
            "type": "message_start",
            "message": {
                "id": format!("msg_{text}"),
                "usage": { "input_tokens": input, "output_tokens": 0 },
            },
        }),
        json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": { "type": "text", "text": "" },
        }),
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "text_delta", "text": text },
        }),
        json!({ "type": "content_block_stop", "index": 0 }),
    ];
    let usage = if searches > 0 {
        json!({
            "output_tokens": output,
            "server_tool_use": { "web_search_requests": searches },
        })
    } else {
        json!({ "output_tokens": output })
    };
    events.push(json!({
        "type": "message_delta",
        "delta": { "stop_reason": stop_reason },
        "usage": usage,
    }));
    events.push(json!({ "type": "message_stop" }));
    events
}

#[tokio::test]
async fn pause_turn_continues_three_times_without_duplicating_content() {
    let fetch = MockHttpClient::sequential(vec![
        MockResponse::sse(sse(&text_round_events("第一段", "pause_turn", 10, 5, 1))),
        MockResponse::sse(sse(&text_round_events("第二段", "pause_turn", 12, 4, 1))),
        MockResponse::sse(sse(&text_round_events("第三段", "pause_turn", 14, 3, 1))),
        MockResponse::sse(sse(&text_round_events("完成", "end_turn", 16, 2, 0))),
    ]);
    let mut base = harness::stream_options(fetch.clone());
    base.extra = extra_with(json!({ "webSearch": true }));
    let options = AnthropicOptions {
        base,
        ..Default::default()
    };
    let output = stream(
        &model("anthropic"),
        &context(None, vec![user_message("查一下")]),
        options,
    )
    .result()
    .await
    .expect("stream result");

    let requests = fetch.requests();
    assert_eq!(requests.len(), 4, "初始请求 + 3 次 pause_turn 续跑");
    let texts: Vec<&str> = output
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["第一段", "第二段", "第三段", "完成"]);

    // 每一轮请求里的历史消息只包含已完成轮次的 assistant 内容，且每段只出现一次。
    for (round, body) in requests.iter().enumerate().map(|(index, request)| {
        let body = harness::decode_body(request.body.as_deref().expect("request body"))
            .expect("json body");
        (index, body)
    }) {
        let serialized = serde_json::to_string(&body["messages"]).expect("serialize messages");
        let expected_segments = ["第一段", "第二段", "第三段"];
        for (index, segment) in expected_segments.iter().enumerate() {
            let count = serialized.matches(segment).count();
            let should_appear = index < round;
            assert_eq!(
                count,
                usize::from(should_appear),
                "round {round} 请求里 {segment} 出现 {count} 次"
            );
        }
        // 续跑请求仍然带着服务端搜索工具。
        assert_eq!(
            web_search_tool(&body).and_then(|tool| tool["type"].as_str().map(str::to_string)),
            Some("web_search_20250305".into()),
            "round {round}"
        );
    }

    assert_eq!(output.stop_reason, StopReason::Stop);
    assert_eq!(output.raw_stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(output.usage.input, 52);
    assert_eq!(output.usage.output, 14);
    assert_eq!(output.usage.web_search_requests, 3);
}

#[tokio::test]
async fn pause_turn_with_local_tool_call_stops_for_tool_execution() {
    let events = vec![
        json!({
            "type": "message_start",
            "message": {
                "id": "msg_tool",
                "usage": { "input_tokens": 8, "output_tokens": 0 },
            },
        }),
        json!({
            "type": "content_block_start",
            "index": 0,
            "content_block": {
                "type": "tool_use",
                "id": "toolu_1",
                "name": "lookup",
                "input": {},
            },
        }),
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "input_json_delta", "partial_json": "{\"q\":\"x\"}" },
        }),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": "pause_turn" },
            "usage": { "output_tokens": 3 },
        }),
        json!({ "type": "message_stop" }),
    ];
    let fetch = MockHttpClient::fixed(MockResponse::sse(sse(&events)));
    let options = AnthropicOptions {
        base: harness::stream_options(fetch.clone()),
        ..Default::default()
    };
    let output = stream(
        &model("anthropic"),
        &context(None, vec![user_message("hi")]),
        options,
    )
    .result()
    .await
    .expect("stream result");

    assert_eq!(fetch.requests().len(), 1, "有本地工具调用时不应自动续发");
    assert_eq!(output.stop_reason, StopReason::ToolUse);
    assert!(matches!(
        &output.content[0],
        AssistantContentBlock::ToolCall(call) if call.id == "toolu_1" && call.name == "lookup"
    ));
}
