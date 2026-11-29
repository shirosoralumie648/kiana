use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, ToolResultMessage, ToolResultRole};
use kiana_session_core::cost_summary::CostSummary;
use kiana_session_core::session_manager::{SessionEntry, SessionMessageEntry, SessionMessageType};
use serde_json::{Value, json};

fn tool(name: &str, details: Value) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: name.to_owned(),
        parent_id: None,
        timestamp: String::new(),
        message: AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
            role: ToolResultRole::ToolResult,
            tool_call_id: name.to_owned(),
            tool_name: name.to_owned(),
            content: Vec::new(),
            details: Some(details),
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        })),
        raw_message: None,
    })
}

#[test]
fn counts_plus_minus() {
    let entries = [
        tool(
            "edit",
            json!({
                "patch": "--- a/file\n+++ b/file\n@@ -1,2 +1,3 @@\n-old\n+new\n+next\n unchanged\n\\ No newline at end of file",
                "diff": "+++ unrelated\n+display only",
                "changedLineCount": 1
            }),
        ),
        tool(
            "write",
            json!({"patch": "--- /dev/null\n+++ b/new\n@@ -0,0 +1,2 @@\n+created\n+++ line that starts with two plus signs"}),
        ),
    ];
    let result = CostSummary::from_entries(&entries);
    assert_eq!(
        (
            result.lines_added,
            result.lines_removed,
            result.lines_unknown_tools
        ),
        (4, 1, 0)
    );
}

#[test]
fn missing_patch_is_unknown() {
    let entries = [
        tool("edit", json!({"diff": "+not evidence"})),
        tool("write", json!({"patch": "+incomplete", "truncated": true})),
        tool(
            "edit",
            json!({"patch": "-partial", "truncation": {"truncated": true}}),
        ),
        tool("write", json!({"patch": null})),
        tool("edit", json!({"patch": ""})),
        tool("read", json!(null)),
    ];
    let result = CostSummary::from_entries(&entries);
    assert_eq!(
        (
            result.lines_added,
            result.lines_removed,
            result.lines_unknown_tools
        ),
        (0, 0, 4)
    );
}
