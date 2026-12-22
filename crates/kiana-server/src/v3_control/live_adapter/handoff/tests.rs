use super::*;

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent, ToolCall,
    ToolCallKind, ToolResultMessage, ToolResultRole, UserMessage, UserRole,
};
use kiana_session_core::session_manager::{SessionMessageEntry, SessionMessageType};

fn user(text: &str) -> SessionEntry {
    message(Message::User(UserMessage {
        role: UserRole::default(),
        content: UserContent::Text(text.to_owned()),
        timestamp: 1,
    }))
}

fn assistant(text: &str) -> SessionEntry {
    message(Message::Assistant(AssistantMessage {
        stop_reason: StopReason::Stop,
        content: vec![AssistantContentBlock::Text(TextContent {
            text: text.to_owned(),
            ..Default::default()
        })],
        ..Default::default()
    }))
}

fn tool_call(id: &str) -> SessionEntry {
    let call = ToolCall {
        id: id.to_owned(),
        kind_tool_call: ToolCallKind::ToolCall,
        name: "run_tests".into(),
        ..Default::default()
    };
    message(Message::Assistant(AssistantMessage {
        stop_reason: StopReason::ToolUse,
        content: vec![AssistantContentBlock::ToolCall(call)],
        ..Default::default()
    }))
}

fn tool_result(id: &str, is_error: bool) -> SessionEntry {
    named_result(id, "run_tests", is_error)
}

fn named_result(id: &str, name: &str, is_error: bool) -> SessionEntry {
    message(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::default(),
        tool_call_id: id.to_owned(),
        tool_name: name.into(),
        content: Vec::new(),
        details: None,
        usage: None,
        nested_calls: None,
        is_error,
        timestamp: 2,
        duration_ms: None,
    }))
}

fn message(message: Message) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::default(),
        id: "test-entry".into(),
        parent_id: None,
        timestamp: "2026-12-21T00:00:00.000Z".into(),
        message: AgentMessage::Standard(message),
        raw_message: None,
    })
}

#[test]
fn leaves_the_latest_request_outstanding_without_reusing_prior_replies() {
    let handoff = session_turn_handoff(&[
        user("当前版本是多少？"),
        assistant("当前版本为 2.0。"),
        user("跑一下迁移测试"),
    ]);

    assert!(handoff.summary.contains("跑一下迁移测试"));
    assert!(handoff.completed.is_empty());
    assert!(handoff.outstanding[0].contains("跑一下迁移测试"));
}

#[test]
fn ordinary_question_can_be_completed_by_its_own_answer() {
    let handoff = session_turn_handoff(&[user("当前版本是多少？"), assistant("当前版本为 2.0。")]);

    assert!(handoff.completed[0].contains("Answer to the current request"));
    assert!(handoff.outstanding.is_empty());
}

#[test]
fn ordinary_question_can_receive_an_answer_about_an_unfinished_operation() {
    let handoff = session_turn_handoff(&[
        user("迁移测试没能启动的原因是什么？"),
        assistant("迁移测试没能启动，因为测试数据库地址未配置。"),
    ]);

    assert!(handoff.completed[0].contains("Answer to the current request"));
    assert!(handoff.outstanding.is_empty());
}

#[test]
fn a_promise_to_run_work_is_not_a_completed_result() {
    let handoff =
        session_turn_handoff(&[user("跑一下迁移测试"), assistant("我会接下来跑迁移测试。")]);

    assert!(handoff.completed.is_empty());
    assert!(handoff.outstanding[0].contains("跑一下迁移测试"));
    assert_eq!(handoff.unknowns.len(), 1);
}

#[test]
fn failed_tool_result_and_failure_text_remain_outstanding() {
    let handoff = session_turn_handoff(&[
        user("跑一下迁移测试"),
        tool_call("test-1"),
        tool_result("test-1", true),
        assistant("迁移测试没能启动。"),
    ]);

    assert!(handoff.completed.is_empty());
    assert!(handoff.outstanding[0].contains("unfinished work"));
}

#[test]
fn action_requires_a_matching_successful_result_and_final_reply() {
    let handoff = session_turn_handoff(&[
        user("跑一下迁移测试"),
        tool_call("test-1"),
        tool_result("test-1", false),
        assistant("迁移测试已通过。"),
    ]);

    assert!(handoff.completed[0].contains("successful tool results"));
    assert!(handoff.outstanding.is_empty());
}

#[test]
fn an_action_claim_without_execution_evidence_is_not_completed() {
    let handoff = session_turn_handoff(&[user("跑一下迁移测试"), assistant("迁移测试已经通过。")]);

    assert!(handoff.completed.is_empty());
    assert_eq!(handoff.outstanding.len(), 1);
    assert_eq!(handoff.unknowns.len(), 1);
}

#[test]
fn image_only_request_never_inherits_previous_turn() {
    let image = message(Message::User(UserMessage {
        role: UserRole::default(),
        content: UserContent::Blocks(vec![UserContentBlock::Image(Default::default())]),
        timestamp: 3,
    }));
    let handoff = session_turn_handoff(&[user("当前版本是多少？"), assistant("2.0"), image]);
    assert!(handoff.completed.is_empty());
    assert_eq!(handoff.outstanding.len(), 1);
    assert!(!handoff.summary.contains("版本"));
}

#[test]
fn unmatched_duplicate_late_or_interrupted_execution_never_proves_completion() {
    let call = || tool_call("a");
    let success = || tool_result("a", false);
    let claim = || assistant("迁移测试已通过。");
    for events in [
        vec![success(), call(), claim()],
        vec![call(), named_result("a", "another_tool", false), claim()],
        vec![call(), tool_result("b", false), claim()],
        vec![call(), success(), success(), claim()],
        vec![call(), call(), success(), claim()],
        vec![call(), success(), claim(), tool_call("b")],
        vec![call(), success(), claim(), assistant("")],
        vec![
            call(),
            success(),
            claim(),
            tool_result("other", true),
            claim(),
        ],
        vec![call(), success(), assistant("我准备跑测试。")],
        vec![assistant("测试没能启动")],
    ] {
        let mut branch = vec![user("跑一下迁移测试")];
        branch.extend(events);
        let handoff = session_turn_handoff(&branch);
        assert!(handoff.completed.is_empty());
        assert_eq!(handoff.outstanding.len(), 1);
        assert_eq!(handoff.unknowns.len(), 1);
    }
}

#[test]
fn informational_question_with_a_promise_is_not_an_answer() {
    let handoff = session_turn_handoff(&[user("当前版本是多少？"), assistant("我准备查一下。")]);
    assert!(handoff.completed.is_empty());
    assert_eq!(handoff.outstanding.len(), 1);
}
