//! 通过内存 HTTP 夹具核验 Anthropic 请求中的前缀缓存断点。

#[path = "support/api_anthropic_codex.rs"]
mod harness;

use std::sync::Arc;

use harness::{MockHttpClient, MockResponse};
use kiana_ai::api::anthropic_messages::{AnthropicOptions, stream};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, CacheRetention, Message, Model, StopReason,
    SystemContent, SystemMessage, TextContent, Tool, ToolCall, ToolResultMessage, UserContent,
    UserContentBlock, UserMessage,
};
use kiana_ai::utils::text::DYNAMIC_BOUNDARY;
use kiana_json::js_object::stringify;
use serde_json::{Value, json};

const API_KEY: &str = "test-key";
const OAUTH_KEY: &str = "sk-ant-oat-test";
const MODEL_ID: &str = "claude-test";
const TOOL_NAME: &str = "lookup";

fn model() -> Model {
    harness::model(MODEL_ID, "anthropic", "https://api.anthropic.com")
}

fn user(text: &str) -> Message {
    Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text(text.into()),
        timestamp: 0,
    })
}

fn assistant(content: Vec<AssistantContentBlock>, stop_reason: StopReason) -> Message {
    Message::Assistant(AssistantMessage {
        content,
        provider: "anthropic".into(),
        api: "anthropic-messages".into(),
        model: MODEL_ID.into(),
        stop_reason,
        ..Default::default()
    })
}

fn reply(text: &str) -> Message {
    assistant(
        vec![AssistantContentBlock::Text(TextContent {
            text: text.into(),
            ..Default::default()
        })],
        StopReason::Stop,
    )
}

fn append_tool_turn(messages: &mut Vec<Message>, calls: &[(&str, &str)]) {
    let tool_calls = calls
        .iter()
        .map(|(id, _)| {
            AssistantContentBlock::ToolCall(ToolCall {
                id: (*id).into(),
                name: TOOL_NAME.into(),
                ..Default::default()
            })
        })
        .collect();
    messages.push(assistant(tool_calls, StopReason::ToolUse));
    messages.extend(calls.iter().map(|(id, result)| {
        Message::ToolResult(ToolResultMessage {
            role: Default::default(),
            tool_call_id: (*id).into(),
            tool_name: TOOL_NAME.into(),
            content: vec![UserContentBlock::Text(TextContent {
                text: (*result).into(),
                ..Default::default()
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        })
    }));
}

async fn capture_request(
    model: &Model,
    messages: &[Message],
    system: Option<&str>,
    with_tools: bool,
    key: &str,
    retention: CacheRetention,
) -> (Vec<u8>, Value) {
    let fetch = MockHttpClient::fixed(MockResponse::json(
        400,
        r#"{"error":{"type":"invalid_request_error","message":"stop"}}"#,
    ));
    let mut base = harness::stream_options(fetch.clone());
    base.api_key = Some(key.into());
    base.cache_retention = Some(retention);
    let options = AnthropicOptions {
        base,
        ..Default::default()
    };
    let context = if with_tools {
        let tools = ["ordinary", TOOL_NAME]
            .into_iter()
            .map(|name| Tool {
                name: name.into(),
                description: format!("Run {name}"),
                parameters: json!({ "type": "object", "properties": {} }),
                constrained_sampling: None,
            })
            .collect();
        harness::context_with_tools(system, messages.to_vec(), tools)
    } else {
        harness::context(system, messages.to_vec())
    };
    let _ = harness::run_to_result(stream(model, &context, options)).await;
    let mut requests = fetch.requests();
    assert_eq!(requests.len(), 1);
    let bytes = requests.pop().unwrap().body.expect("HTTP request body");
    let payload = serde_json::from_slice(&bytes).expect("JSON request body");
    (bytes, payload)
}

#[tokio::test]
async fn places_the_system_breakpoint_before_turn_local_sections() {
    let mut first_static = None;
    for suffix in ["English", "中文", ""] {
        let prompt = format!("Stable system prompt\n\n{DYNAMIC_BOUNDARY}\n\n{suffix}");
        let (bytes, payload) = capture_request(
            &model(),
            &[user("Request")],
            Some(&prompt),
            false,
            API_KEY,
            CacheRetention::Short,
        )
        .await;
        assert!(!String::from_utf8(bytes).unwrap().contains(DYNAMIC_BOUNDARY));
        let system = payload["system"].as_array().unwrap();
        assert_eq!(
            system[0],
            json!({"type": "text", "text": "Stable system prompt", "cache_control": {"type": "ephemeral"}})
        );
        assert_eq!(
            &system[0],
            first_static.get_or_insert_with(|| system[0].clone())
        );
        if suffix.is_empty() {
            assert_eq!(system.len(), 1);
        } else {
            assert_eq!(system.len(), 2);
            assert_eq!(system[1], json!({"type": "text", "text": suffix}));
        }
    }
}

#[tokio::test]
async fn native_system_updates_preserve_later_turn_context_as_an_update() {
    let system_message = |sections: &[(&str, &str)]| {
        Message::System(SystemMessage {
            role: Default::default(),
            content: SystemContent::Text(String::new()),
            sections: Some(
                sections
                    .iter()
                    .map(|(name, text)| ((*name).to_owned(), Some((*text).to_owned())))
                    .collect(),
            ),
            tools_added: None,
            tools_removed: None,
            timestamp: 0,
        })
    };
    let mut model = model();
    model.compat = Some(json!({"supportsMidConvoSystemMessages": true}));
    let (_, payload) = capture_request(
        &model,
        &[
            system_message(&[
                ("mode_contract", "Stable instructions"),
                (DYNAMIC_BOUNDARY, DYNAMIC_BOUNDARY),
                ("output_language", "Initial language rule"),
            ]),
            user("Request"),
            system_message(&[("output_language", "New language rule")]),
        ],
        None,
        false,
        API_KEY,
        CacheRetention::Short,
    )
    .await;

    assert_eq!(
        payload["system"],
        json!([
            {"type": "text", "text": "Stable instructions", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "Initial language rule"}
        ])
    );
    let update = payload["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "system")
        .expect("native system update");
    assert_eq!(
        update["content"][0]["text"],
        "Updated system prompt section \"output_language\":\n\nNew language rule"
    );
}

fn message_markers(payload: &Value) -> Vec<(usize, usize)> {
    payload["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .enumerate()
        .flat_map(|(message_index, message)| {
            message["content"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter_map(move |(block_index, block)| {
                    block
                        .get("cache_control")
                        .map(|_| (message_index, block_index))
                })
        })
        .collect()
}

fn markers(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(values) => values.iter().flat_map(markers).collect(),
        Value::Object(map) => map
            .iter()
            .flat_map(|(key, value)| {
                if key == "cache_control" {
                    vec![value]
                } else {
                    markers(value)
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn serialized_prefix_without_markers(payload: &Value, len: usize) -> String {
    let mut messages = payload["messages"].as_array().expect("messages array")[..len].to_vec();
    for message in &mut messages {
        let content = &mut message["content"];
        // 字符串是一个文本块的 API 简写。
        if let Some(text) = content.as_str() {
            *content = json!([{ "type": "text", "text": text }]);
        }
        for block in content.as_array_mut().into_iter().flatten() {
            block
                .as_object_mut()
                .expect("content block")
                .shift_remove("cache_control");
        }
    }
    stringify(&json!({
        "tools": payload["tools"],
        "system": payload["system"],
        "messages": messages,
    }))
}

fn assert_wire_message_prefix(before: &Value, first_wire: &[u8], next_wire: &[u8]) {
    let serialized =
        stringify(&json!({ "model": before["model"], "messages": before["messages"] }));
    let prefix = serialized
        .strip_suffix("]}")
        .expect("messages array suffix");
    assert!(first_wire.starts_with(prefix.as_bytes()));
    assert!(next_wire.starts_with(prefix.as_bytes()));
}

#[tokio::test]
async fn keeps_one_marker_for_single_and_short_conversations() {
    let model = model();
    let mut messages = vec![user("first")];
    let retention = CacheRetention::Short;
    let (_, single) = capture_request(&model, &messages, None, false, API_KEY, retention).await;
    assert_eq!(message_markers(&single), vec![(0, 0)]);
    assert_eq!(
        single["messages"][0]["content"][0],
        json!({ "type": "text", "text": "first", "cache_control": { "type": "ephemeral" } })
    );

    messages.extend([reply("first reply"), user("second")]);
    let (_, short) = capture_request(&model, &messages, None, false, API_KEY, retention).await;
    assert_eq!(message_markers(&short), vec![(2, 0)]);
    assert_eq!(short["messages"][0]["content"], "first");
}

#[tokio::test]
async fn keeps_the_previous_user_text_anchor_as_more_rounds_arrive() {
    let model = model();
    let retention = CacheRetention::Short;
    let mut messages = vec![user("first"), reply("first reply"), user("second")];
    let (short_wire, short) =
        capture_request(&model, &messages, None, false, API_KEY, retention).await;

    messages.extend([reply("second reply"), user("third")]);
    let (long_wire, long) =
        capture_request(&model, &messages, None, false, API_KEY, retention).await;
    assert_eq!(message_markers(&long), vec![(2, 0), (4, 0)]);
    assert_wire_message_prefix(&short, &short_wire, &long_wire);

    messages.extend([reply("third reply"), user("fourth")]);
    let (_, next) = capture_request(&model, &messages, None, false, API_KEY, retention).await;
    assert_eq!(message_markers(&next), vec![(4, 0), (6, 0)]);
    assert_eq!(next["messages"][2]["content"], "second");
    assert_eq!(
        stringify(&long["messages"][4]),
        stringify(&next["messages"][4])
    );
    assert_eq!(
        serialized_prefix_without_markers(&long, 5),
        serialized_prefix_without_markers(&next, 5)
    );
}

#[tokio::test]
async fn leaves_an_assistant_tail_without_message_markers() {
    let model = model();
    let mut messages = vec![user("first")];
    append_tool_turn(&mut messages, &[("call_1", "result 1")]);
    append_tool_turn(&mut messages, &[("call_2", "result 2")]);
    messages.push(reply("final assistant response"));
    let (_, payload) = capture_request(
        &model,
        &messages,
        Some("system prompt"),
        true,
        API_KEY,
        CacheRetention::Short,
    )
    .await;
    let wire_messages = payload["messages"].as_array().expect("messages array");
    assert_eq!(wire_messages.last().unwrap()["role"], "assistant");
    assert!(message_markers(&payload).is_empty());
    assert_eq!(markers(&payload).len(), 2);
}

#[tokio::test]
async fn keeps_the_previous_tool_result_anchor_as_more_rounds_arrive() {
    let model = model();
    let mut messages = vec![user("核对结果")];
    append_tool_turn(&mut messages, &[("call_1", "result 1")]);
    let (first_wire, first) = capture_request(
        &model,
        &messages,
        Some("fixed system prompt"),
        true,
        API_KEY,
        CacheRetention::Long,
    )
    .await;
    assert_eq!(message_markers(&first), vec![(2, 0)]);

    append_tool_turn(
        &mut messages,
        &[("call_2a", "result 2a"), ("call_2b", "result 2b")],
    );
    let (second_wire, second) = capture_request(
        &model,
        &messages,
        Some("fixed system prompt"),
        true,
        API_KEY,
        CacheRetention::Long,
    )
    .await;
    assert_eq!(message_markers(&second), vec![(2, 0), (4, 1)]);
    let second_group = &second["messages"][4];
    assert_eq!(second_group["role"], "user");
    assert_eq!(second_group["content"][0]["tool_use_id"], "call_2a");
    assert_eq!(second_group["content"][1]["tool_use_id"], "call_2b");
    assert_eq!(stringify(&first["system"]), stringify(&second["system"]));
    assert_eq!(stringify(&first["tools"]), stringify(&second["tools"]));

    // 旧末尾断点转为前锚点时，实际请求里的消息前缀保留全部字节。
    assert_wire_message_prefix(&first, &first_wire, &second_wire);

    append_tool_turn(&mut messages, &[("call_3", "result 3")]);
    let (_, third) = capture_request(
        &model,
        &messages,
        Some("fixed system prompt"),
        true,
        API_KEY,
        CacheRetention::Long,
    )
    .await;
    assert_eq!(message_markers(&third), vec![(4, 1), (6, 0)]);
    assert_eq!(stringify(second_group), stringify(&third["messages"][4]));
    // 再滚动一次时撤下最旧标记，原前缀内容和键序仍逐字节一致。
    assert_eq!(
        serialized_prefix_without_markers(&second, 5),
        serialized_prefix_without_markers(&third, 5)
    );
}

#[tokio::test]
async fn budgets_all_request_breakpoints_and_propagates_retention() {
    let model = model();
    let messages = vec![
        user("first"),
        reply("first reply"),
        user("second"),
        reply("second reply"),
        user("third"),
    ];
    let retentions = [
        CacheRetention::None,
        CacheRetention::Short,
        CacheRetention::Long,
    ];
    for key in [API_KEY, OAUTH_KEY] {
        let with_oauth = key == OAUTH_KEY;
        for system in [None, Some("system prompt")] {
            for with_tools in [false, true] {
                for retention in retentions {
                    let (_, payload) =
                        capture_request(&model, &messages, system, with_tools, key, retention)
                            .await;
                    let all_markers = markers(&payload);
                    assert!(all_markers.len() <= 4);
                    if retention == CacheRetention::None {
                        assert!(all_markers.is_empty());
                        continue;
                    }

                    let expected = if retention == CacheRetention::Long {
                        json!({ "type": "ephemeral", "ttl": "1h" })
                    } else {
                        json!({ "type": "ephemeral" })
                    };
                    assert!(all_markers.iter().all(|marker| *marker == &expected));
                    let system_count = usize::from(system.is_some()) + usize::from(with_oauth);
                    assert_eq!(markers(&payload["system"]).len(), system_count);
                    assert_eq!(markers(&payload["tools"]).len(), usize::from(with_tools));
                    if with_tools {
                        assert!(payload["tools"][0].get("cache_control").is_none());
                        assert_eq!(payload["tools"][1]["cache_control"], expected);
                    } else {
                        assert!(payload.get("tools").is_none());
                    }
                    if system_count == 0 {
                        assert!(payload.get("system").is_none());
                    }
                    let expected_messages = if system_count + usize::from(with_tools) == 3 {
                        vec![(4, 0)]
                    } else {
                        vec![(2, 0), (4, 0)]
                    };
                    assert_eq!(message_markers(&payload), expected_messages);
                    assert_eq!(
                        all_markers.len(),
                        system_count + usize::from(with_tools) + expected_messages.len()
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn validates_the_breakpoint_budget_after_a_payload_override() {
    let model = model();
    let context = harness::context(None, vec![user("check override")]);
    for requested in [4, 5] {
        let fetch = MockHttpClient::fixed(MockResponse::json(
            400,
            r#"{"error":{"type":"invalid_request_error","message":"stop"}}"#,
        ));
        let mut base = harness::stream_options(fetch.clone());
        base.cache_retention = Some(CacheRetention::None);
        base.on_payload = Some(Arc::new(move |mut payload: Value, _model: &Model| {
            payload["cache_control"] = json!({ "type": "ephemeral" });
            payload["system"] = Value::Array(
                (0..(requested - 1))
                    .map(|index| {
                        json!({
                            "type": "text",
                            "text": format!("System block {index}"),
                            "cache_control": { "type": "ephemeral" },
                        })
                    })
                    .collect(),
            );
            // 工具参数可使用同名属性，它属于输入 schema。
            payload["tools"] = json!([{
                "name": "lookup",
                "input_schema": {
                    "type": "object",
                    "properties": { "cache_control": { "type": "string" } },
                },
            }]);
            Some(payload)
        }));
        let options = AnthropicOptions {
            base,
            ..Default::default()
        };
        let result = harness::run_to_result(stream(&model, &context, options)).await;
        if requested == 4 {
            let body = fetch
                .first_json_body()
                .expect("request with four breakpoints");
            assert_eq!(markers(&body["system"]).len(), 3);
            assert_eq!(body["cache_control"], json!({ "type": "ephemeral" }));
        } else {
            assert!(fetch.requests().is_empty());
            assert_eq!(result.stop_reason, StopReason::Error);
            assert_eq!(
                result.error_message.as_deref(),
                Some("Anthropic requests support at most 4 cache_control breakpoints; got 5")
            );
        }
    }
}
