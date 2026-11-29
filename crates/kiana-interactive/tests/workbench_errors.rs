use kiana_interactive::workbench::core as workbench;

use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError, UiError, UiState};
use serde_json::json;
use workbench::layout::{WorkbenchBoard, copyable_trace_id, render_error};
use workbench::store::{WorkbenchStore, project_error};

const FIELDS: &[&str] = &[
    "state",
    "reason",
    "message_key",
    "message_args",
    "doc_url",
    "trace_id",
    "retry_after_ms",
    "suggested_action",
];

#[test]
fn projects_all_eight_fields_and_renders_six_error_states() {
    for (code, data, state, action) in [
        (
            ErrorCode::Conflict,
            json!({"reason":"focus_epoch_mismatch", "current":{"work_uid":"w_1","focus_epoch":9,"owner_client_id":"tui-02","stack":"internal stack"}}),
            UiState::Conflict,
            "/work status",
        ),
        (
            ErrorCode::ResyncRequired,
            json!({}),
            UiState::Error,
            "foreground.snapshot",
        ),
        (
            ErrorCode::CapabilityDenied,
            json!({}),
            UiState::Error,
            "auth.status",
        ),
        (ErrorCode::NotFound, json!({}), UiState::Error, "/work list"),
        (
            ErrorCode::RateLimited,
            json!({"retry_after_ms":1000}),
            UiState::Error,
            "retry",
        ),
        (
            ErrorCode::UnsupportedSchema,
            json!({"doc_url":"https://example.test/protocol"}),
            UiState::Error,
            "hello",
        ),
    ] {
        let error = project_error(&ProtocolError::with_data(code, data), "tr_123");
        assert_eq!(error.state, state);
        assert_eq!(error.suggested_action.as_ref().unwrap().command, action);
        let raw = serde_json::to_value(&error).unwrap();
        assert_eq!(raw.as_object().unwrap().len(), FIELDS.len());
        assert!(FIELDS.iter().all(|field| raw.get(*field).is_some()));
        assert_eq!(copyable_trace_id(&error), "tr_123");
        let rendered = render_error(&error).join("\n");
        assert!(rendered.contains("Trace ID · tr_123"));
        assert!(!rendered.contains("internal stack"));
        if code == ErrorCode::Conflict {
            assert!(rendered.contains("\"focus_epoch\":9"));
            assert!(rendered.contains("tui-02"));
        } else if code == ErrorCode::RateLimited {
            assert_eq!(raw["message_args"][0], 1000);
            assert!(rendered.contains("Retry after 1000 ms"));
        }
        let name = code.as_str().trim_start_matches("E_").to_ascii_lowercase();
        insta::assert_snapshot!(name, rendered);
    }
}

#[test]
fn render_cleans_all_error_strings_and_leaves_a_copyable_trace() {
    let mut error = project_error(
        &ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({
                "reason":"unsafe\u{202e}",
                "doc_url":"https://example.test/\x1b]52;c;hidden\x07",
                "current":{"owner_client_id":"owner\nsecond", "stack_trace":"do not display"},
            }),
        ),
        "tr\x1b[31m42\x1b[0m",
    );
    error.message_key.push_str("\x1b[2J");
    error
        .suggested_action
        .as_mut()
        .unwrap()
        .command
        .push_str("\x1b]9;bad\x07");
    let text = render_error(&error).join("\n");
    assert_eq!(copyable_trace_id(&error), "tr42");
    for forbidden in ["\x1b", "\u{202e}", "hidden", "bad", "do not display"] {
        assert!(!text.contains(forbidden));
    }
}

#[test]
fn capability_denied_hides_cached_work_and_drawer() {
    let mut store = WorkbenchStore::default();
    let initial: serde_json::Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    store.receive_frame(initial, 0).unwrap();
    store.record_error(&ProtocolError::new(ErrorCode::CapabilityDenied), "tr_gate");
    let mut board = WorkbenchBoard::new(store.shared());
    board.content.drawer = vec!["cached sensitive detail".into()];
    let text = board.render_board(120, 24).join("\n");
    assert!(text.contains("Work access denied"));
    assert!(!text.contains("w_01"));
    assert!(!text.contains("cached sensitive detail"));
}

#[test]
fn shared_error_fixture_uses_the_same_projection_shape() {
    let errors: Vec<UiError> = serde_json::from_str(include_str!(
        "../../../protocol/fixtures/ui-contract/errors.json"
    ))
    .unwrap();
    for error in errors {
        let raw = serde_json::to_value(error).unwrap();
        assert_eq!(raw.as_object().unwrap().len(), FIELDS.len());
        assert!(FIELDS.iter().all(|field| raw.get(*field).is_some()));
    }
}

#[test]
fn narrow_board_retains_completion_strip_and_trace_when_error_is_long() {
    let mut store = WorkbenchStore::default();
    let input: serde_json::Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let mut snapshot: kiana_session_core::work_protocol::foreground::ForegroundSnapshot =
        serde_json::from_value(input["payload"].clone()).unwrap();
    snapshot.focus = kiana_session_core::work_protocol::foreground::FocusResolution::Applied(
        kiana_session_core::work_protocol::foreground::FocusSlot {
            work_uid: "w_01".into(),
            focus_epoch: 1,
            owner_client_id: "client".into(),
            lease_expires_at_ms: 100,
        },
    );
    store.install_snapshot(snapshot).unwrap();
    store.record_error(&ProtocolError::with_data(ErrorCode::RateLimited, json!({
        "doc_url": "https://example.test/rate-limit", "retry_after_ms": 100, "trace_id": "trace-to-copy"
    })), "");
    let board = WorkbenchBoard::new(store.shared());
    let text = board.render_board(40, 15).join("\n");
    for label in [
        "L1 Run",
        "L2 Rcpt",
        "L3 Gate",
        "L4 Work",
        "Trace ID · trace-to-copy",
        "Unverified",
    ] {
        assert!(text.contains(label), "{label} missing from:\n{text}");
    }
}
