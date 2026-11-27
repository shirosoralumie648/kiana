//! WP05-AC17：`bash` 工具结果 `details.shellDiagnostics` 的落盘字节稳定性。

use kiana_ai::types::{TextContent, TextKind, ToolResultMessage, ToolResultRole, UserContentBlock};
use kiana_ext_api::tool_types::{BashToolDetails, ShellToolDiagnostic};

#[test]
fn shell_diagnostics_byte_golden() {
    let details = BashToolDetails {
        shell_diagnostics: vec![ShellToolDiagnostic::warning(
            "shell snapshot unavailable; falling back to login shell",
        )],
        ..Default::default()
    };
    let message = ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: "call-1".to_string(),
        tool_name: "bash".to_string(),
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: "ok".to_string(),
            text_signature: None,
        })],
        details: Some(serde_json::to_value(&details).expect("details json")),
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 1_700_000_000_000,
        duration_ms: None,
    };

    assert_eq!(
        kiana_json::stringify(&serde_json::to_value(&message).expect("message json")),
        include_str!("fixtures/shell_diagnostics_golden.json")
    );
}
