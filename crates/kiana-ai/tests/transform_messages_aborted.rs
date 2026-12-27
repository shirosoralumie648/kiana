//! Issue #417：打断后的历史重放与停止命令说明。

use kiana_ai::api::transform_messages::{transform_lax_messages, transform_messages};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, Message, Model, ModelInputModality,
    StopReason, TextContent, TextKind, ThinkingContent, ThinkingKind, ToolCall, ToolCallKind,
    ToolResultMessage, ToolResultRole, Usage, UserContent, UserContentBlock, UserMessage, UserRole,
};

const ABORTED_RESPONSE_NOTE: &str = "The user stopped this response here.";
const USER_STOPPED_COMMAND_NOTE: &str = "The command was stopped by the user.";
const TOOL_STOPPED_COMMAND_NOTE: &str = "The tool call was stopped by the user.";
const TIMED_OUT_COMMAND_NOTE: &str = "The command was stopped because it timed out.";
const NO_EXIT_CODE_COMMAND_NOTE: &str =
    "The command was stopped because the program exited without an exit code.";
const INTERRUPTED_TOOL_RESULT_TEXT: &str =
    "Tool call was not executed: the model response was interrupted.";
const UNCONFIRMED_COMMAND_NOTE: &str = "Unconfirmed: the command may have already executed, but its exit status could not be confirmed. Do not retry it automatically; inspect the workspace first.";

fn kimi() -> Model {
    Model {
        id: "moonshotai/Kimi-K3".into(),
        name: "Kimi K3".into(),
        api: "openai-completions".into(),
        provider: "sference".into(),
        base_url: "https://api.sference.com/v1".into(),
        reasoning: Some(true),
        input: vec![ModelInputModality::Text, ModelInputModality::Image],
        context_window: Some(1_048_576),
        max_tokens: Some(32_768),
        ..Model::default()
    }
}

fn claude() -> Model {
    Model {
        id: "claude-sonnet-5-6".into(),
        name: "Claude Sonnet 5.6".into(),
        api: "anthropic-messages".into(),
        provider: "anthropic".into(),
        base_url: "https://api.anthropic.com".into(),
        reasoning: Some(true),
        input: vec![ModelInputModality::Text, ModelInputModality::Image],
        context_window: Some(200_000),
        max_tokens: Some(64_000),
        ..Model::default()
    }
}

fn assistant(
    api: &str,
    provider: &str,
    model: &str,
    stop_reason: StopReason,
    content: Vec<AssistantContentBlock>,
) -> Message {
    Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content,
        api: api.into(),
        provider: provider.into(),
        model: model.into(),
        usage: Usage::default(),
        stop_reason,
        timestamp: 1_700_000_000_000,
        ..AssistantMessage::default()
    })
}

fn kimi_assistant(stop_reason: StopReason, content: Vec<AssistantContentBlock>) -> Message {
    assistant(
        "openai-completions",
        "sference",
        "moonshotai/Kimi-K3",
        stop_reason,
        content,
    )
}

fn user(text: &str) -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.into()),
        timestamp: 1_700_000_000_000,
    })
}

fn thinking(value: &str, signature: Option<&str>) -> AssistantContentBlock {
    AssistantContentBlock::Thinking(ThinkingContent {
        kind_thinking: ThinkingKind::Thinking,
        thinking: value.into(),
        thinking_signature: signature.map(str::to_string),
        redacted: None,
    })
}

fn text(value: &str) -> AssistantContentBlock {
    text_with_signature(value, None)
}

fn text_with_signature(value: &str, signature: Option<&str>) -> AssistantContentBlock {
    AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: value.into(),
        text_signature: signature.map(str::to_string),
    })
}

fn tool_call(id: &str, name: &str, command: &str) -> AssistantContentBlock {
    tool_call_with_signature(id, name, command, None)
}

fn tool_call_with_signature(
    id: &str,
    name: &str,
    command: &str,
    signature: Option<&str>,
) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: id.into(),
        name: name.into(),
        arguments: [(
            "command".to_string(),
            serde_json::Value::String(command.into()),
        )]
        .into_iter()
        .collect(),
        thought_signature: signature.map(str::to_string),
        namespace: None,
        arguments_error: None,
    })
}

fn tool_result(id: &str, output: &str, is_error: bool) -> Message {
    Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: id.into(),
        tool_name: "bash".into(),
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: output.into(),
            text_signature: None,
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error,
        timestamp: 1_700_000_000_000,
        duration_ms: None,
    })
}

#[test]
fn aborted_assistant_replays_visible_text_with_fixed_note() {
    let messages = vec![
        user("Explain the three points"),
        kimi_assistant(
            StopReason::Aborted,
            vec![
                thinking("still thinking", Some("partial-thinking-signature")),
                text_with_signature("Point one.", Some("partial-text-signature")),
                tool_call("call_1", "bash", "sleep 10"),
                text("Point two:"),
            ],
        ),
        user("你刚才说到第几点？"),
    ];

    let result = transform_messages(&messages, &kimi());
    assert_eq!(result.len(), 3);
    assert_eq!(result[0], messages[0]);
    assert_eq!(result[2], messages[2]);

    let Message::Assistant(aborted) = &result[1] else {
        panic!("expected assistant message");
    };
    assert_eq!(aborted.stop_reason, StopReason::Aborted);
    assert_eq!(aborted.content.len(), 3);
    let texts: Vec<(&str, Option<&str>)> = aborted
        .content
        .iter()
        .map(|block| match block {
            AssistantContentBlock::Text(text) => {
                (text.text.as_str(), text.text_signature.as_deref())
            }
            other => panic!("unexpected assistant block: {other:?}"),
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("Point one.", None),
            ("Point two:", None),
            ("\n\nThe user stopped this response here.", None),
        ]
    );
    assert!(!result.iter().any(|message| matches!(
        message,
        Message::ToolResult(tool_result) if tool_result.tool_call_id == "call_1"
    )));
}

#[test]
fn aborted_signed_response_keeps_only_unsigned_visible_text() {
    let messages = vec![
        user("Explain"),
        assistant(
            "anthropic-messages",
            "anthropic",
            "claude-sonnet-5-6",
            StopReason::Aborted,
            vec![
                thinking("incomplete thought", Some("thinking-signature")),
                text_with_signature("Half an answer", Some("text-signature")),
                tool_call_with_signature(
                    "call_signed",
                    "bash",
                    "sleep 10",
                    Some("thought-signature"),
                ),
            ],
        ),
        user("continue"),
    ];

    let result = transform_messages(&messages, &claude());
    let Message::Assistant(aborted) = &result[1] else {
        panic!("expected assistant message");
    };
    assert_eq!(aborted.stop_reason, StopReason::Aborted);
    assert_eq!(aborted.content.len(), 2);
    for block in &aborted.content {
        let AssistantContentBlock::Text(text) = block else {
            panic!("unexpected assistant block: {block:?}");
        };
        assert_eq!(text.text_signature, None);
    }
    let note = match &aborted.content[1] {
        AssistantContentBlock::Text(text) => text.text.as_str(),
        other => panic!("unexpected note block: {other:?}"),
    };
    assert_eq!(note, format!("\n\n{ABORTED_RESPONSE_NOTE}"));
}

#[test]
fn error_assistant_and_textless_aborted_assistant_are_dropped() {
    let messages = vec![
        user("run"),
        kimi_assistant(
            StopReason::Error,
            vec![
                text("partial before disconnect"),
                tool_call("call_error", "bash", "sleep 10"),
            ],
        ),
        user("after error"),
        kimi_assistant(
            StopReason::Aborted,
            vec![thinking("only unfinished thinking", None), text("   ")],
        ),
        user("after abort"),
    ];

    let result = transform_messages(&messages, &kimi());
    assert_eq!(result.len(), 3);
    assert!(
        result
            .iter()
            .all(|message| matches!(message, Message::User(_)))
    );
}

#[test]
fn interrupted_tool_results_are_skipped_without_becoming_orphans() {
    let messages = vec![
        user("first"),
        kimi_assistant(
            StopReason::Aborted,
            vec![
                text("Starting"),
                tool_call("call_abort", "bash", "sleep 10"),
                tool_call("call_plain", "bash", "sleep 10"),
            ],
        ),
        tool_result("call_abort", INTERRUPTED_TOOL_RESULT_TEXT, true),
        tool_result("call_plain", "plain output", false),
        user("second"),
        kimi_assistant(
            StopReason::Error,
            vec![
                text("Starting"),
                tool_call("call_error", "bash", "sleep 10"),
            ],
        ),
        tool_result("call_error", "error output", true),
        user("third"),
        kimi_assistant(
            StopReason::ToolUse,
            // 正常回合复用之前被丢弃调用的 id，不能被误跳过。
            vec![tool_call("call_abort", "bash", "echo ok")],
        ),
        tool_result("call_abort", "ok", false),
    ];

    let result = transform_messages(&messages, &kimi());
    let tool_results: Vec<(&str, &str)> = result
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(tool_result) => {
                let text = match tool_result.content.as_slice() {
                    [UserContentBlock::Text(text)] => text.text.as_str(),
                    _ => "",
                };
                Some((tool_result.tool_call_id.as_str(), text))
            }
            _ => None,
        })
        .collect();
    assert_eq!(tool_results, vec![("call_abort", "ok")]);
    let assistant_count = result
        .iter()
        .filter(|message| matches!(message, Message::Assistant(_)))
        .count();
    assert_eq!(assistant_count, 2);
}

#[test]
fn stopped_command_results_get_fixed_notes_by_cause() {
    let cases: Vec<(String, bool, Option<&str>)> = vec![
        (
            "partial output\n\nCommand aborted".into(),
            true,
            Some(USER_STOPPED_COMMAND_NOTE),
        ),
        (
            "Command aborted".into(),
            true,
            Some(USER_STOPPED_COMMAND_NOTE),
        ),
        (
            format!("partial output\n\nCommand aborted\n\n{UNCONFIRMED_COMMAND_NOTE}"),
            true,
            Some(USER_STOPPED_COMMAND_NOTE),
        ),
        (
            "Command timed out after 30 seconds".into(),
            true,
            Some(TIMED_OUT_COMMAND_NOTE),
        ),
        (
            format!(
                "partial output\n\nCommand timed out after 0.05 seconds\n\n{UNCONFIRMED_COMMAND_NOTE}"
            ),
            true,
            Some(TIMED_OUT_COMMAND_NOTE),
        ),
        (
            "Command terminated without an exit code".into(),
            true,
            Some(NO_EXIT_CODE_COMMAND_NOTE),
        ),
        (
            "partial output\n\nCommand terminated without an exit code".into(),
            true,
            Some(NO_EXIT_CODE_COMMAND_NOTE),
        ),
        (
            "Operation aborted".into(),
            true,
            Some(TOOL_STOPPED_COMMAND_NOTE),
        ),
        ("partial output".into(), true, None),
        ("Command exited with code 137".into(), true, None),
        // 成功命令的输出即使恰好是这些文字，也不能当成被停止。
        ("Command aborted".into(), false, None),
        (
            "partial output\n\nCommand timed out after 30 seconds".into(),
            false,
            None,
        ),
    ];

    for (output, is_error, expected_note) in cases {
        let messages = vec![user("run"), tool_result("call_1", &output, is_error)];
        let result = transform_messages(&messages, &kimi());
        let Message::ToolResult(annotated) = &result[1] else {
            panic!("expected tool result for {output:?}");
        };
        let UserContentBlock::Text(original) = &annotated.content[0] else {
            panic!("expected text block for {output:?}");
        };
        assert_eq!(original.text, output);
        match expected_note {
            Some(note) => {
                assert_eq!(annotated.content.len(), 2, "case: {output:?}");
                let UserContentBlock::Text(added) = &annotated.content[1] else {
                    panic!("expected note block for {output:?}");
                };
                assert_eq!(added.text, note, "case: {output:?}");
                assert_eq!(added.text_signature, None, "case: {output:?}");
            }
            None => assert_eq!(annotated.content.len(), 1, "case: {output:?}"),
        }
    }
}

#[test]
fn stop_notes_are_idempotent_and_reopen_stably() {
    let messages = vec![
        user("run the build"),
        kimi_assistant(
            StopReason::ToolUse,
            vec![tool_call("call_1", "bash", "cargo build")],
        ),
        tool_result("call_1", "partial output\n\nCommand aborted", true),
        user("what happened?"),
        kimi_assistant(
            StopReason::Aborted,
            vec![
                thinking("partial thought", Some("thinking-sig")),
                text_with_signature("It was stopped before finishing", Some("text-sig")),
                tool_call("call_2", "bash", "sleep 10"),
            ],
        ),
        tool_result("call_2", INTERRUPTED_TOOL_RESULT_TEXT, true),
        user("continue"),
    ];

    let first = transform_messages(&messages, &kimi());
    assert_eq!(first[0], messages[0]);
    assert_eq!(first[1], messages[1]);
    let Message::ToolResult(annotated) = &first[2] else {
        panic!("expected annotated tool result");
    };
    assert_eq!(annotated.content.len(), 2);
    let UserContentBlock::Text(note) = &annotated.content[1] else {
        panic!("expected stop note");
    };
    assert_eq!(note.text, USER_STOPPED_COMMAND_NOTE);

    let second = transform_messages(&first, &kimi());
    assert_eq!(second, first);

    let stored: Vec<serde_json::Value> = first
        .iter()
        .map(|message| serde_json::to_value(message).expect("serialize message"))
        .collect();
    let reopened: Vec<Message> = stored
        .into_iter()
        .map(|value| serde_json::from_value(value).expect("deserialize message"))
        .collect();
    assert_eq!(transform_messages(&reopened, &kimi()), first);
}

#[test]
fn lax_json_history_replays_aborted_response_the_same_way() {
    let messages = vec![
        user("question"),
        kimi_assistant(
            StopReason::Aborted,
            vec![text("half answer"), tool_call("call_1", "bash", "sleep 10")],
        ),
        user("next"),
    ];
    let raw: Vec<serde_json::Value> = messages
        .iter()
        .map(|message| serde_json::to_value(message).expect("serialize message"))
        .collect();
    let transformed = transform_lax_messages(&raw, &kimi()).expect("lax transform");
    assert_eq!(transformed, transform_messages(&messages, &kimi()));
}
