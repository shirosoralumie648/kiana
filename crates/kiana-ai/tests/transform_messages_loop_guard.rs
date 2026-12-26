use kiana_ai::api::transform_messages::transform_messages;
use kiana_ai::types::{AssistantContentBlock, Message, Model, StopReason};
use serde_json::{Value, json};

fn target_model() -> Model {
    serde_json::from_value(json!({
        "id": "target-model", "name": "Target", "api": "openai-completions",
        "provider": "sference", "baseUrl": "https://api.example.com/v1",
        "input": ["text"],
        "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0 },
        "contextWindow": 128000, "maxTokens": 4096,
    }))
    .expect("model")
}

fn assistant_message(content: Value, overrides: Value) -> Message {
    let mut message = json!({
        "role": "assistant",
        "content": content,
        "api": "openai-completions",
        "provider": "sference",
        "model": "target-model",
        "usage": {
            "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
            "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0 },
        },
        "stopReason": "stop",
        "timestamp": 1,
    });
    if let (Some(message), Some(overrides)) = (message.as_object_mut(), overrides.as_object()) {
        for (key, value) in overrides {
            message.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(message).expect("assistant message")
}

fn user_message(text: &str) -> Message {
    serde_json::from_value(json!({
        "role": "user",
        "content": text,
        "timestamp": 1,
    }))
    .expect("user message")
}

fn tool_result_message(tool_call_id: &str) -> Message {
    serde_json::from_value(json!({
        "role": "toolResult",
        "toolCallId": tool_call_id,
        "toolName": "bash",
        "content": [{ "type": "text", "text": "Tool call was not executed." }],
        "isError": true,
        "timestamp": 2,
    }))
    .expect("tool result message")
}

fn loop_detected_assistant() -> Message {
    assistant_message(
        json!([
            { "type": "text", "text": "I will run one more check" },
            {
                "type": "toolCall", "id": "call_1", "name": "bash",
                "arguments": { "command": "make check" },
            },
        ]),
        json!({
            "stopReason": "error",
            "rawStopReason": "loopDetected",
            "errorMessage": "The loop guard (loopDetected) stopped this run.",
        }),
    )
}

#[test]
fn loop_detected_tool_call_assistant_is_replayed_with_its_results() {
    let model = target_model();
    let messages = vec![
        user_message("go"),
        loop_detected_assistant(),
        tool_result_message("call_1"),
    ];
    let transformed = transform_messages(&messages, &model);
    assert_eq!(
        transformed.len(),
        3,
        "the stopped assistant and its result must stay paired"
    );
    let Message::Assistant(assistant) = &transformed[1] else {
        panic!("loopDetected tool-call assistant must be replayed");
    };
    assert_eq!(assistant.stop_reason, StopReason::Error);
    assert!(assistant.content.iter().any(|block| matches!(
        block,
        AssistantContentBlock::ToolCall(tool_call) if tool_call.id == "call_1"
    )));
    assert!(matches!(
        &transformed[2],
        Message::ToolResult(result) if result.tool_call_id == "call_1"
    ));
}

#[test]
fn loop_detected_tool_call_without_result_gets_a_synthetic_result() {
    let model = target_model();
    let messages = vec![user_message("go"), loop_detected_assistant()];
    let transformed = transform_messages(&messages, &model);
    assert_eq!(transformed.len(), 3);
    assert!(matches!(&transformed[1], Message::Assistant(_)));
    let Message::ToolResult(result) = &transformed[2] else {
        panic!("pending loopDetected tool call must get a synthetic result");
    };
    assert_eq!(result.tool_call_id, "call_1");
    assert!(result.is_error);
    assert_eq!(
        serde_json::to_value(&result.content).unwrap(),
        json!([{ "type": "text", "text": "No result provided" }])
    );
}

#[test]
fn non_loop_detected_error_assistant_is_still_skipped() {
    let model = target_model();
    let tool_call = json!([
        { "type": "toolCall", "id": "call_1", "name": "bash", "arguments": {} }
    ]);
    // 普通模型错误（没有 loopDetected）仍整条跳过，后面的结果按原样保留。
    let provider_error = assistant_message(
        tool_call,
        json!({ "stopReason": "error", "errorMessage": "provider failed" }),
    );
    let transformed = transform_messages(
        &[
            user_message("go"),
            provider_error,
            tool_result_message("call_1"),
        ],
        &model,
    );
    assert_eq!(transformed.len(), 2);
    assert!(matches!(&transformed[0], Message::User(_)));
    assert!(matches!(&transformed[1], Message::ToolResult(_)));

    // 没有 tool call 的 loopDetected 消息不是完整工具轮次，同样不重放。
    let loop_detected_text_only = assistant_message(
        json!([{ "type": "text", "text": "stuck" }]),
        json!({
            "stopReason": "error",
            "rawStopReason": "loopDetected",
            "errorMessage": "The loop guard (loopDetected) stopped this run.",
        }),
    );
    let transformed = transform_messages(
        &[
            user_message("go"),
            loop_detected_text_only,
            assistant_message(json!([{ "type": "text", "text": "recovered" }]), json!({})),
        ],
        &model,
    );
    assert_eq!(transformed.len(), 2);
    assert!(matches!(&transformed[0], Message::User(_)));
    let Message::Assistant(assistant) = &transformed[1] else {
        panic!("newer assistant message must remain");
    };
    assert_eq!(assistant.stop_reason, StopReason::Stop);
}
