//! 服务端联网搜索相关类型（`AssistantContentBlock` 新变体与 `Usage.webSearchRequests`）
//! 的序列化、向后兼容解码测试。

use kiana_ai::models::calculate_cost;
use kiana_ai::types::{
    AssistantContentBlock, Citation, CitationKind, JsonObject, Model, ModelCost, ServerToolUse,
    ServerToolUseKind, Usage, WebSearchCall, WebSearchCallKind, WebSearchToolResult,
    WebSearchToolResultKind,
};
use serde_json::{Value, json};

fn stringify(value: &Value) -> String {
    kiana_json::js_object::stringify(value)
}

#[test]
fn legacy_content_blocks_still_decode_and_round_trip() {
    let legacy = vec![
        json!({ "type": "text", "text": "你好" }),
        json!({ "type": "thinking", "thinking": "想想", "thinkingSignature": "sig" }),
        json!({
            "type": "toolCall",
            "id": "call_1",
            "name": "lookup",
            "arguments": { "q": "x" },
        }),
    ];
    let blocks: Vec<AssistantContentBlock> =
        serde_json::from_value(Value::Array(legacy.clone())).expect("legacy blocks decode");
    assert!(matches!(blocks[0], AssistantContentBlock::Text(_)));
    assert!(matches!(blocks[1], AssistantContentBlock::Thinking(_)));
    assert!(matches!(blocks[2], AssistantContentBlock::ToolCall(_)));
    let encoded = serde_json::to_value(&blocks).expect("serializes");
    assert_eq!(stringify(&encoded), stringify(&Value::Array(legacy)));
}

#[test]
fn server_search_blocks_round_trip_with_camel_case_keys() {
    let mut input = JsonObject::new();
    input.insert("query".into(), json!("kiana"));
    let blocks = vec![
        AssistantContentBlock::ServerToolUse(ServerToolUse {
            kind: ServerToolUseKind::ServerToolUse,
            id: "srvtoolu_1".into(),
            name: "web_search".into(),
            input,
        }),
        AssistantContentBlock::WebSearchToolResult(WebSearchToolResult {
            kind: WebSearchToolResultKind::WebSearchToolResult,
            tool_use_id: "srvtoolu_1".into(),
            content: json!([{ "type": "web_search_result", "url": "https://example.com" }]),
            is_error: None,
        }),
        AssistantContentBlock::WebSearchCall(WebSearchCall {
            kind: WebSearchCallKind::WebSearchCall,
            id: "ws_1".into(),
            status: Some("completed".into()),
            action: Some(json!({ "type": "search", "query": "kiana" })),
        }),
        AssistantContentBlock::Citation(Citation {
            kind: CitationKind::UrlCitation,
            url: "https://example.com".into(),
            title: Some("Example".into()),
            cited_text: None,
            encrypted_index: None,
            start_index: Some(0),
            end_index: Some(4),
        }),
    ];
    let encoded = serde_json::to_value(&blocks).expect("serializes");
    let expected = json!([
        {
            "type": "server_tool_use",
            "id": "srvtoolu_1",
            "name": "web_search",
            "input": { "query": "kiana" },
        },
        {
            "type": "web_search_tool_result",
            "toolUseId": "srvtoolu_1",
            "content": [{ "type": "web_search_result", "url": "https://example.com" }],
        },
        {
            "type": "web_search_call",
            "id": "ws_1",
            "status": "completed",
            "action": { "type": "search", "query": "kiana" },
        },
        {
            "type": "url_citation",
            "url": "https://example.com",
            "title": "Example",
            "startIndex": 0,
            "endIndex": 4,
        },
    ]);
    assert_eq!(stringify(&encoded), stringify(&expected));
    let decoded: Vec<AssistantContentBlock> =
        serde_json::from_value(encoded).expect("new blocks decode");
    assert_eq!(decoded, blocks);
}

#[test]
fn usage_web_search_requests_defaults_to_zero_and_is_omitted_when_zero() {
    let legacy = json!({
        "input": 10,
        "output": 5,
        "cacheRead": 0,
        "cacheWrite": 0,
        "totalTokens": 15,
        "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0 },
    });
    let usage: Usage = serde_json::from_value(legacy.clone()).expect("legacy usage decodes");
    assert_eq!(usage.web_search_requests, 0);
    let encoded = serde_json::to_value(&usage).expect("serializes");
    assert!(
        encoded.get("webSearchRequests").is_none(),
        "0 时不写出字段，保持旧会话字节稳定: {encoded}"
    );
    assert_eq!(stringify(&encoded), stringify(&legacy));

    let mut counted = usage.clone();
    counted.web_search_requests = 3;
    let encoded = serde_json::to_value(&counted).expect("serializes");
    assert_eq!(encoded["webSearchRequests"], json!(3));
    let decoded: Usage = serde_json::from_value(encoded).expect("counted usage decodes");
    assert_eq!(decoded.web_search_requests, 3);
}

#[test]
fn preserves_web_search_requests_while_calculating_cost() {
    // 服务端联网搜索次数不是 token，计价函数不能把它清掉；当前模型表没有搜索单价，
    // 费用仍只按 token 计算。
    let model = Model {
        cost: ModelCost {
            input: 5.0,
            output: 30.0,
            cache_read: 0.5,
            cache_write: 6.25,
            tiers: None,
        },
        ..Model::default()
    };
    let mut usage = Usage {
        input: 1_000_000,
        output: 1_000_000,
        cache_read_evidence: None,
        web_search_requests: 3,
        ..Usage::default()
    };
    let cost = calculate_cost(&model, &mut usage);
    assert_eq!(usage.web_search_requests, 3);
    assert_eq!(usage.cost.total, cost.total);
    assert_eq!(cost.total, 35.0);
}
