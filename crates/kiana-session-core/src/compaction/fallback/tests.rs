use super::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, Message};

fn message_entry(id: &str, message: AgentMessage) -> crate::session_manager::SessionEntry {
    crate::session_manager::SessionEntry::Message(crate::session_manager::SessionMessageEntry {
        kind: crate::session_manager::SessionMessageType::Marker,
        id: id.to_string(),
        parent_id: None,
        timestamp: String::new(),
        message,
        raw_message: None,
    })
}

fn preparation(messages: Vec<AgentMessage>) -> CompactionPreparation {
    let tokens: u64 = messages.iter().map(estimate_tokens).sum();
    CompactionPreparation {
        first_kept_entry_id: "kept".to_string(),
        messages_to_summarize: messages,
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: tokens,
        previous_summary: None,
        file_ops: Default::default(),
        settings: Default::default(),
    }
}

fn user(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(kiana_ai::types::UserMessage {
        role: kiana_ai::types::UserRole::User,
        content: kiana_ai::types::UserContent::Text(text.to_string()),
        timestamp: 0,
    }))
}

fn assistant(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::Assistant(kiana_ai::types::AssistantMessage {
        role: kiana_ai::types::AssistantRole::Assistant,
        content: vec![AssistantContentBlock::Text(kiana_ai::types::TextContent {
            kind_text: kiana_ai::types::TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        usage: Default::default(),
        stop_reason: kiana_ai::types::StopReason::Stop,
        timestamp: 0,
        ..Default::default()
    }))
}

fn tool_result(tool: &str, text: &str, id: &str) -> AgentMessage {
    AgentMessage::Standard(Message::ToolResult(kiana_ai::types::ToolResultMessage {
        role: Default::default(),
        tool_call_id: id.to_string(),
        tool_name: tool.to_string(),
        content: vec![kiana_ai::types::UserContentBlock::Text(
            kiana_ai::types::TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text: text.to_string(),
                text_signature: None,
            },
        )],
        details: None,
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 0,
        duration_ms: None,
    }))
}

#[test]
fn fallback_is_deterministic_and_strictly_smaller() {
    let mut messages = Vec::new();
    for index in 0..30 {
        messages.push(user(&format!("user message {index} with some detail")));
        messages.push(assistant(&format!(
            "assistant answer {index} with a fairly long explanation of what happened"
        )));
        messages.push(tool_result(
            "read",
            &format!("src/file{index}.rs:1:line content repeated repeated repeated"),
            &format!("call-{index}"),
        ));
    }
    let preparation = preparation(messages);
    let config = FallbackConfig::default();
    let first = build_fallback_result(&preparation, &config).expect("fallback");
    let second = build_fallback_result(&preparation, &config).expect("fallback");
    assert_eq!(first.result.summary, second.result.summary);
    assert!(is_strictly_smaller(&first));
    assert!(first.summary_tokens <= config.recovery_target_tokens);
    assert!(first.result.summary.contains("## Objective"));
    assert!(first.result.summary.contains("recent"));
}

#[test]
fn fallback_returns_none_for_tiny_input() {
    let preparation = preparation(vec![user("hi")]);
    assert!(build_fallback_result(&preparation, &FallbackConfig::default()).is_none());
}

#[test]
fn fallback_keeps_the_initial_goal_and_respects_the_user_excerpt_cap() {
    let preparation = preparation(vec![
        user("   "),
        user("Ship the parser"),
        assistant(&"working on the parser ".repeat(150)),
        user("Older clarification"),
        user("Keep the wire format stable"),
        user("Continue"),
    ]);

    for cap in [0, 1, 3] {
        let config = FallbackConfig {
            keep_recent_assistants: 0,
            max_user_lines: cap,
            ..FallbackConfig::default()
        };
        let fallback = build_fallback_result(&preparation, &config).unwrap();
        let summary = StructuredSummary::parse(&fallback.result.summary).unwrap();
        assert_eq!(summary.objective == "[msg:0/2] “Ship the parser”", cap > 0);
        assert!(!fallback.result.summary.contains("Older clarification"));
        let requests: Vec<_> = summary
            .details
            .iter()
            .filter_map(|line| line.strip_prefix("Historical user request: "))
            .collect();
        if cap == 3 {
            assert_eq!(
                requests,
                [
                    "[msg:0/5] “Keep the wire format stable”",
                    "[msg:0/6] “Continue”"
                ]
            );
        } else {
            assert!(requests.is_empty());
        }
    }
}

#[test]
fn fallback_keeps_recent_error_first_lines_from_folded_results() {
    let messages = (0..4)
        .map(|index| {
            let text = format!("error {index}\n{}", "unneeded traceback ".repeat(120));
            let mut message = tool_result("shell", &text, &index.to_string());
            if let AgentMessage::Standard(Message::ToolResult(result)) = &mut message {
                result.is_error = true;
            }
            message
        })
        .collect();
    let fallback =
        build_fallback_result(&preparation(messages), &FallbackConfig::default()).unwrap();
    let summary = StructuredSummary::parse(&fallback.result.summary).unwrap();
    assert_eq!(
        summary.blocked,
        ["shell: error 1", "shell: error 2", "shell: error 3"]
    );
    assert!(!fallback.result.summary.contains("traceback"));
}

#[test]
fn fallback_respects_tight_target() {
    let mut messages = Vec::new();
    for index in 0..50 {
        messages.push(user(&format!("user {index} {}", "detail ".repeat(100))));
        messages.push(assistant(&format!(
            "assistant {index} {}",
            "answer ".repeat(100)
        )));
    }
    let preparation = preparation(messages);
    let config = FallbackConfig {
        recovery_target_tokens: 300,
        ..FallbackConfig::default()
    };
    let fallback = build_fallback_result(&preparation, &config).expect("fallback");
    assert!(fallback.summary_tokens <= 300);
    assert!(is_strictly_smaller(&fallback));
}

#[test]
fn fallback_enforces_target_with_a_large_file_list() {
    let mut messages = Vec::new();
    for index in 0..50 {
        messages.push(user(&format!("user {index} {}", "detail ".repeat(100))));
        messages.push(assistant(&format!(
            "assistant {index} {}",
            "answer ".repeat(100)
        )));
    }
    let mut preparation = preparation(messages);
    for index in 0..500 {
        preparation
            .file_ops
            .read
            .insert(format!("src/generated/very/long/path/file_{index}.rs").into());
    }
    let config = FallbackConfig {
        recovery_target_tokens: 300,
        ..FallbackConfig::default()
    };
    let fallback = build_fallback_result(&preparation, &config).expect("fallback");
    assert!(
        fallback.summary_tokens <= config.recovery_target_tokens,
        "summary_tokens={} target={}",
        fallback.summary_tokens,
        config.recovery_target_tokens
    );
    assert!(is_strictly_smaller(&fallback));
}

#[test]
fn fallback_keeps_short_summary_when_file_list_does_not_fit() {
    let mut preparation = preparation(vec![user(&"hi ".repeat(100))]);
    for index in 0..2000 {
        preparation
            .file_ops
            .read
            .insert(format!("src/generated/file_{index}.rs").into());
    }
    let fallback = build_fallback_result(&preparation, &FallbackConfig::default()).unwrap();
    assert!(is_strictly_smaller(&fallback));
    let summary = StructuredSummary::parse(&fallback.result.summary).unwrap();
    assert!(summary.files.is_empty());
    assert_eq!(
        fallback.result.details.unwrap()["readFiles"]
            .as_array()
            .unwrap()
            .len(),
        2000
    );
}

#[test]
fn helper_entry_is_unused_but_compiles() {
    let entry = message_entry("x", user("x"));
    assert_eq!(entry.id(), "x");
}
