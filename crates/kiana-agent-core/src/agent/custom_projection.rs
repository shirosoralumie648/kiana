//! Custom user / toolResult projection with media fallback placeholders.

use kiana_ai::types::{
    Message, TextContent, TextKind, ToolResultMessage, ToolResultRole, Usage, UsageCost,
    UserContent, UserContentBlock, UserMessage, UserRole,
};
use serde_json::{Map, Value};

use crate::types::{JsonObject, JsonValue};

/// Placeholder text used when non-image media blocks cannot be sent to a model.
pub const MEDIA_PLACEHOLDER: &str = "[此内容包含当前模型不支持的声音或文件附件，已用文字说明代替；请改用文字描述或换用支持该类型的模型]";

fn text_block(text: &str) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: text.to_owned(),
        text_signature: None,
    })
}

/// Whether a raw content block is a non-image media attachment.
pub fn is_media_block(v: &Value) -> bool {
    matches!(
        v.get("type").and_then(Value::as_str),
        Some("audio" | "input_audio" | "file" | "video" | "document")
    )
}

fn media_blocks(content: Option<&JsonValue>) -> Option<Vec<UserContentBlock>> {
    let arr = content.and_then(Value::as_array)?;
    if !arr.iter().any(is_media_block) {
        return None;
    }
    let mut out: Vec<UserContentBlock> = arr
        .iter()
        .filter_map(|b| serde_json::from_value::<UserContentBlock>(b.clone()).ok())
        .collect();
    out.push(text_block(MEDIA_PLACEHOLDER));
    Some(out)
}

pub(super) fn user_message(object: &JsonObject) -> Option<Message> {
    let content = match media_blocks(object.get("content")) {
        Some(blocks) => UserContent::Blocks(blocks),
        None => object
            .get("content")
            .and_then(|value| serde_json::from_value::<UserContent>(value.clone()).ok())
            .unwrap_or_default(),
    };
    let timestamp = object
        .get("timestamp")
        .and_then(JsonValue::as_i64)
        .unwrap_or(0);
    Some(Message::User(UserMessage {
        role: UserRole::User,
        content,
        timestamp,
    }))
}

fn tool_blocks(content: Option<&JsonValue>) -> Vec<UserContentBlock> {
    if let Some(blocks) = media_blocks(content) {
        return blocks;
    }
    match content {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| serde_json::from_value::<UserContentBlock>(b.clone()).ok())
            .collect(),
        Some(Value::String(text)) => vec![text_block(text)],
        _ => Vec::new(),
    }
}

pub(super) fn tool_result(object: &JsonObject) -> Option<Message> {
    let blocks = tool_blocks(object.get("content"));
    let mut map: Map<String, Value> = object.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    map.insert(
        "content".into(),
        serde_json::to_value(&blocks).unwrap_or(Value::Array(Vec::new())),
    );
    map.entry("role".to_owned())
        .or_insert_with(|| Value::String("toolResult".into()));
    map.entry("toolCallId".to_owned())
        .or_insert_with(|| Value::String(String::new()));
    map.entry("toolName".to_owned())
        .or_insert_with(|| Value::String(String::new()));
    map.entry("isError".to_owned())
        .or_insert(Value::Bool(false));
    map.entry("timestamp".to_owned())
        .or_insert_with(|| Value::from(0));
    if let Ok(tr) = serde_json::from_value::<ToolResultMessage>(Value::Object(map)) {
        return Some(Message::ToolResult(tr));
    }
    let string_or_empty = |key: &str| match object.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(value) => kiana_json::js_string(Some(value)),
    };
    Some(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: string_or_empty("toolCallId"),
        tool_name: string_or_empty("toolName"),
        content: blocks,
        details: object.get("details").cloned(),
        usage: object
            .get("usage")
            .filter(|v| kiana_json::is_truthy(Some(v)))
            .map(lenient_usage),
        nested_calls: object
            .get("nestedCalls")
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        is_error: kiana_json::is_truthy(object.get("isError")),
        timestamp: object
            .get("timestamp")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= i64::MIN as f64 && *v <= i64::MAX as f64)
            .map(|v| v.trunc() as i64)
            .unwrap_or(0),
        duration_ms: object.get("durationMs").and_then(Value::as_f64),
    }))
}

fn lenient_usage(value: &Value) -> Usage {
    let obj = value.as_object();
    let cost = obj.and_then(|o| o.get("cost")).and_then(Value::as_object);
    let token = |key: &str| -> Option<u64> {
        obj?.get(key).map(|v| {
            let n = v.as_f64().unwrap_or(0.0);
            if n.is_finite() && n > 0.0 {
                n.trunc() as u64
            } else {
                0
            }
        })
    };
    let fee = |key: &str| {
        cost.and_then(|c| c.get(key))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    Usage {
        input: token("input").unwrap_or(0),
        output: token("output").unwrap_or(0),
        cache_read: token("cacheRead").unwrap_or(0),
        cache_write: token("cacheWrite").unwrap_or(0),
        cache_write1h: token("cacheWrite1h"),
        reasoning: token("reasoning"),
        total_tokens: token("totalTokens").unwrap_or(0),
        cost: UsageCost {
            input: fee("input"),
            output: fee("output"),
            cache_read: fee("cacheRead"),
            cache_write: fee("cacheWrite"),
            total: fee("total"),
            total_from_provider: cost
                .and_then(|c| c.get("totalFromProvider"))
                .and_then(Value::as_bool),
        },
        cache_read_evidence: obj
            .and_then(|object| object.get("cacheReadEvidence"))
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        web_search_requests: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> JsonObject {
        v.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[test]
    fn user_audio_gets_placeholder() {
        let msg = user_message(&obj(
            json!({"role":"user","content":[{"type":"audio","data":"x"}],"timestamp":5}),
        ))
        .unwrap();
        let Message::User(u) = msg else {
            panic!("expected user")
        };
        let UserContent::Blocks(bs) = u.content else {
            panic!("expected blocks")
        };
        assert!(matches!(&bs[0], UserContentBlock::Text(t) if t.text == MEDIA_PLACEHOLDER));
        assert_eq!(u.timestamp, 5);
    }

    #[test]
    fn tool_result_audio_keeps_ids_and_is_error() {
        let msg = tool_result(&obj(json!({"role":"toolResult","toolCallId":"call_x","toolName":"t","isError":true,"timestamp":9,"content":[{"type":"file","name":"a"}]}))).unwrap();
        let Message::ToolResult(tr) = msg else {
            panic!("expected toolResult")
        };
        assert_eq!(tr.tool_call_id, "call_x");
        assert!(tr.is_error);
        assert_eq!(tr.timestamp, 9);
        assert!(
            tr.content
                .iter()
                .any(|b| matches!(b, UserContentBlock::Text(t) if t.text == MEDIA_PLACEHOLDER))
        );
    }

    #[test]
    fn plain_user_and_tool_result_unchanged() {
        let Some(Message::User(u)) = super::super::custom_message_projection(&obj(
            json!({"role":"user","content":"hi","timestamp":3}),
        )) else {
            panic!("expected user")
        };
        assert_eq!(u.timestamp, 3);
        assert!(matches!(&u.content, UserContent::Text(s) if s == "hi"));
        let tr = tool_result(&obj(json!({"role":"toolResult","toolCallId":"t1","toolName":"calc","isError":false,"timestamp":2,"content":[{"type":"text","text":"2"}],"details":{"k":1}}))).unwrap();
        let Message::ToolResult(tr) = tr else {
            panic!()
        };
        assert_eq!(tr.tool_call_id, "t1");
        assert_eq!(tr.details, Some(json!({"k":1})));
    }

    #[test]
    fn malformed_tool_result_still_some_and_wired() {
        let out = super::super::custom_message_projection(&obj(json!({"role":"toolResult","toolCallId":"keep","isError":true,"content":[{"type":"input_audio"}]}))).unwrap();
        let Message::ToolResult(tr) = out else {
            panic!()
        };
        assert_eq!(tr.tool_call_id, "keep");
        assert!(tr.is_error);
        assert!(!tr.content.is_empty());
        let fallback = tool_result(&obj(json!({"role":"toolResult","toolCallId":123,"toolName":null,"isError":1,"timestamp":"42","usage":{"input":7,"totalTokens":11,"cost":{"total":0.5}},"nestedCalls":{"calls":[{"id":"n1","name":"calc"}],"complete":true},"content":[{"type":"input_audio"}]}))).unwrap();
        let Message::ToolResult(t) = fallback else {
            panic!()
        };
        assert_eq!(t.tool_call_id, "123");
        assert_eq!(t.tool_name, "");
        assert!(t.is_error && t.timestamp == 0);
        assert_eq!(
            t.usage.map(|u| (u.input, u.total_tokens, u.cost.total)),
            Some((7, 11, 0.5))
        );
        assert!(t.nested_calls.is_some());
    }
}
