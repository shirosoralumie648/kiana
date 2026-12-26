//! 空回答、纯思考、文字工具调用识别与重试文案的测试（#415）。

use kiana_ai::{
    AssistantContentBlock, AssistantMessage, StopReason, TextContent, ThinkingContent, ToolCall,
};
use kiana_core::content_retry::{
    EmptyReplyKind, MAX_CONTENT_RETRY_ATTEMPTS, REASON_CODE_EMPTY, REASON_CODE_TEXT_TOOL_CALL,
    REASON_CODE_THINKING_ONLY, REASON_EMPTY, REASON_TEXT_TOOL_CALL, REASON_THINKING_ONLY,
    classify_empty_reply, classify_empty_reply_json, is_no_answer_failure, is_text_tool_call,
    no_answer_failure_message, retry_reminder,
};
use kiana_core::provider_diagnostic::retry;

fn assistant(stop_reason: StopReason, content: Vec<AssistantContentBlock>) -> AssistantMessage {
    AssistantMessage {
        stop_reason,
        content,
        ..AssistantMessage::default()
    }
}

fn text(value: &str) -> AssistantContentBlock {
    AssistantContentBlock::Text(TextContent {
        text: value.to_owned(),
        ..TextContent::default()
    })
}

fn thinking() -> AssistantContentBlock {
    AssistantContentBlock::Thinking(ThinkingContent {
        thinking: "先想一想".to_owned(),
        ..ThinkingContent::default()
    })
}

fn tool_call() -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        id: "call_1".to_owned(),
        name: "read".to_owned(),
        ..ToolCall::default()
    })
}

#[test]
fn classifies_empty_and_thinking_only_stop_replies() {
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![])),
        Some(EmptyReplyKind::Empty)
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![text("  \n\t ")])),
        Some(EmptyReplyKind::Empty)
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![thinking()])),
        Some(EmptyReplyKind::ThinkingOnly)
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![thinking(), text("   ")])),
        Some(EmptyReplyKind::ThinkingOnly)
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![text("正常回答")])),
        None
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Stop, vec![tool_call()])),
        None
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::ToolUse, vec![text("")])),
        None
    );
    assert_eq!(
        classify_empty_reply(&assistant(StopReason::Error, vec![text("")])),
        None
    );
}

#[test]
fn detects_only_top_level_text_tool_call_blocks() {
    for body in [
        r#"<tool_call>{"name":"read","arguments":{}}</tool_call>"#,
        "<tool_calls>\n{\"name\":\"read\"}\n</tool_calls>",
        r#"<function=read_file>{"path":"a.rs"}</function>"#,
        "<function=read_file/>",
        "<tool_call>a</tool_call>\n <tool_call>b</tool_call>",
    ] {
        assert!(is_text_tool_call(body), "{body}");
        assert_eq!(
            classify_empty_reply(&assistant(StopReason::Stop, vec![text(body)])),
            Some(EmptyReplyKind::TextToolCall),
            "{body}"
        );
    }
}

#[test]
fn prose_examples_fences_and_mixed_content_are_not_text_tool_calls() {
    for body in [
        "工具调用格式示例：<tool_call>{\"name\":\"read\"}</tool_call>",
        "<tool_call>{\"name\":\"read\"}</tool_call>\n以上是示例。",
        "```xml\n<tool_call>{\"name\":\"read\"}</tool_call>\n```",
        "我会调用工具 <tool_call>{\"name\":\"read\"}</tool_call>",
        "普通正文",
        "",
    ] {
        assert!(!is_text_tool_call(body), "{body}");
    }
    assert_eq!(
        classify_empty_reply(&assistant(
            StopReason::Stop,
            vec![text("示例：<tool_call>{\"name\":\"read\"}</tool_call>")]
        )),
        None
    );
}

#[test]
fn json_classification_matches_struct_classification() {
    let empty = serde_json::json!({ "stopReason": "stop", "content": [] });
    assert_eq!(
        classify_empty_reply_json(&empty),
        Some(EmptyReplyKind::Empty)
    );
    let thinking_only = serde_json::json!({
        "stopReason": "stop",
        "content": [{ "type": "thinking", "thinking": "..." }]
    });
    assert_eq!(
        classify_empty_reply_json(&thinking_only),
        Some(EmptyReplyKind::ThinkingOnly)
    );
    let text_call = serde_json::json!({
        "stopReason": "stop",
        "content": [{ "type": "text", "text": "<tool_call>{}</tool_call>" }]
    });
    assert_eq!(
        classify_empty_reply_json(&text_call),
        Some(EmptyReplyKind::TextToolCall)
    );
    let normal = serde_json::json!({
        "stopReason": "stop",
        "content": [{ "type": "text", "text": "正文里引用 <tool_call> 示例" }]
    });
    assert_eq!(classify_empty_reply_json(&normal), None);
    let with_call = serde_json::json!({
        "stopReason": "stop",
        "content": [{ "type": "toolCall", "id": "1", "name": "read", "arguments": {} }]
    });
    assert_eq!(classify_empty_reply_json(&with_call), None);
    let error = serde_json::json!({ "stopReason": "error", "content": [] });
    assert_eq!(classify_empty_reply_json(&error), None);
}

#[test]
fn messages_name_the_reason_and_guidance() {
    assert_eq!(EmptyReplyKind::Empty.reason(), REASON_EMPTY);
    assert_eq!(EmptyReplyKind::Empty.reason_code(), REASON_CODE_EMPTY);
    assert_eq!(EmptyReplyKind::ThinkingOnly.reason(), REASON_THINKING_ONLY);
    assert_eq!(
        EmptyReplyKind::ThinkingOnly.reason_code(),
        REASON_CODE_THINKING_ONLY
    );
    assert_eq!(EmptyReplyKind::TextToolCall.reason(), REASON_TEXT_TOOL_CALL);
    assert_eq!(
        EmptyReplyKind::TextToolCall.reason_code(),
        REASON_CODE_TEXT_TOOL_CALL
    );
    let exhausted = no_answer_failure_message(MAX_CONTENT_RETRY_ATTEMPTS);
    assert!(exhausted.contains(REASON_EMPTY));
    assert!(exhausted.contains("重试"));
    assert!(exhausted.contains("/model"));
    assert!(exhausted.contains("2 次"));
    let direct = no_answer_failure_message(0);
    assert!(direct.contains(REASON_EMPTY));
    assert!(direct.contains("/model"));
    assert!(!direct.contains("自动重试"));
    assert!(is_no_answer_failure(&exhausted));
    assert!(is_no_answer_failure(REASON_EMPTY));
    assert!(!is_no_answer_failure("invalid_api_key"));
    assert!(!retry_reminder(EmptyReplyKind::Empty).is_empty());
    assert!(!retry_reminder(EmptyReplyKind::ThinkingOnly).is_empty());
    assert!(!retry_reminder(EmptyReplyKind::TextToolCall).is_empty());
}

#[test]
fn retry_names_content_and_timeout_reasons() {
    assert!(retry(REASON_EMPTY, 1, 1000).starts_with("模型没有给出回答，正在第 1 次重试"));
    assert!(
        retry(REASON_THINKING_ONLY, 2, 2000).starts_with("模型只思考没有回答，正在第 2 次重试")
    );
    assert!(
        retry(REASON_TEXT_TOOL_CALL, 1, 500)
            .starts_with("模型把工具调用写成了文字，正在第 1 次重试")
    );
    let timeout = "The network request timed out. Target endpoint http://localhost:8123. Next.";
    assert!(retry(timeout, 1, 1000).starts_with("请求超时，正在第 1 次重试"));
}
