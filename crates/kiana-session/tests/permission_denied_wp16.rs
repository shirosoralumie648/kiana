use crate::common;

use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_message_text, get_tool_result, run,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::json;

const NOTEBOOK: &[u8] =
    include_bytes!("../../kiana-tools/tests/fixtures/notebook_edit/before_replace.ipynb");
const NO_UI: &str = "No interactive UI is available to approve this action.";
const ASK_REASON: &str = "Writing this file requires approval.";

fn file_state(path: &Path) -> (Vec<u8>, SystemTime) {
    let bytes = fs::read(path).expect("read fixture");
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    (bytes, mtime)
}

fn denial_text(harness: &Harness, tool: &str) -> String {
    let result = get_tool_result(harness, tool);
    assert!(result.is_error, "expected a failed {tool} call: {result:?}");
    get_message_text(&AgentMessage::Standard(Message::ToolResult(result)))
}

#[tokio::test]
async fn wp16_permission_denied_read_and_notebook_edit_preserve_bytes_and_mtime() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let text = harness.temp_dir.path().join("private.txt");
        let notebook = harness.temp_dir.path().join("private.ipynb");
        fs::write(&text, b"private contents\n").unwrap();
        fs::write(&notebook, NOTEBOOK).unwrap();
        let fixture_mtime = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        for path in [&text, &notebook] {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(fixture_mtime))
                .unwrap();
        }
        let text_before = file_state(&text);
        let notebook_before = file_state(&notebook);

        // Satisfy the editor's prior-read requirement before adding the Deny rules.
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("path".into(), json!("private.ipynb"))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Notebook loaded"),
        ]);
        harness
            .session
            .prompt("Read the notebook".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(!get_tool_result(&harness, "read").is_error);

        harness.session.set_permission_rules(vec![
            PermissionRule::path(&text, RuleDecision::Deny),
            PermissionRule::path(&notebook, RuleDecision::Deny),
        ]);
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("path".into(), json!("private.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                faux_tool_call(
                    "notebook_edit",
                    [
                        ("notebook_path".into(), json!("private.ipynb")),
                        ("cell_id".into(), json!("run")),
                        ("new_source".into(), json!("print('changed')\n")),
                    ]
                    .into(),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt(
                "Read the text and edit the notebook".into(),
                PromptOptions::default(),
            )
            .await
            .unwrap();

        assert_eq!(
            denial_text(&harness, "read"),
            "Permission denied by rule for tool 'read' (read)."
        );
        assert_eq!(
            denial_text(&harness, "notebook_edit"),
            "Permission denied by rule for tool 'notebook_edit' (write)."
        );
        assert_eq!(file_state(&text), text_before);
        assert_eq!(file_state(&notebook), notebook_before);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn wp16_permission_denied_headless_workspace_ask_fails_fast_without_ui() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::Workspace)
        );
        let target = harness.temp_dir.path().join("blocked.txt");
        harness.session.set_permission_rules(vec![
            PermissionRule::path(&target, RuleDecision::Ask).with_reason(ASK_REASON),
        ]);

        let deadline = Duration::from_millis(100);
        let start = Instant::now();
        let error = tokio::time::timeout(
            deadline,
            harness
                .session
                .execute_bash("echo must-not-run > blocked.txt".into(), None, None),
        )
        .await
        .expect("headless approval must return within 100 ms")
        .expect_err("headless approval must reject the command");
        let elapsed = start.elapsed();
        assert!(elapsed < deadline, "headless rejection took {elapsed:?}");

        let diagnostic = error.to_string();
        assert!(diagnostic.ends_with(NO_UI), "{diagnostic}");
        let requested = harness.events_of_type("permission_requested");
        let [
            AgentSessionEvent::PermissionRequested {
                tool_name, reason, ..
            },
        ] = requested.as_slice()
        else {
            panic!("expected one approval request: {requested:?}");
        };
        assert_eq!(tool_name, "bash");
        assert_eq!(reason, ASK_REASON);
        let denied = harness.events_of_type("permission_denied");
        let [
            AgentSessionEvent::PermissionDenied {
                tool_name, reason, ..
            },
        ] = denied.as_slice()
        else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert_eq!(tool_name, "bash");
        assert_eq!(reason, &format!("{ASK_REASON} {NO_UI}"));
        assert!(harness.events_of_type("permission_decided").is_empty());
        assert!(
            !target.exists(),
            "a denied write created {}",
            target.display()
        );
        harness.cleanup();
    })
    .await;
}

/// #420：用 `file_path` 别名调用 `read` 不能绕过针对修复后路径的禁止规则。
#[tokio::test]
async fn wp16_file_path_alias_cannot_bypass_permission_deny_rule() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let private = harness.temp_dir.path().join("private.txt");
        let public = harness.temp_dir.path().join("public.txt");
        fs::write(&private, b"private contents\n").unwrap();
        fs::write(&public, b"public contents\n").unwrap();
        harness
            .session
            .set_permission_rules(vec![PermissionRule::path(&private, RuleDecision::Deny)]);

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("file_path".into(), json!("private.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                faux_tool_call("read", [("file_path".into(), json!("public.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt("Read both files".into(), PromptOptions::default())
            .await
            .unwrap();

        let results: Vec<_> = harness
            .session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                AgentMessage::Standard(Message::ToolResult(result))
                    if result.tool_name == "read" =>
                {
                    Some(result)
                }
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].is_error, "deny rule must block the alias call");
        let denied = get_message_text(&AgentMessage::Standard(Message::ToolResult(
            results[0].clone(),
        )));
        assert!(
            denied.starts_with("Permission denied by rule for tool 'read' (read)."),
            "{denied}"
        );
        assert!(
            denied.contains(
                "Note: arguments were repaired automatically (renamed 'file_path' to 'path')."
            ),
            "{denied}"
        );
        assert!(
            !results[1].is_error,
            "non-denied alias should run: {results:?}"
        );
        let allowed = get_message_text(&AgentMessage::Standard(Message::ToolResult(
            results[1].clone(),
        )));
        assert!(allowed.contains("public contents"), "{allowed}");
        assert!(
            allowed.contains(
                "Note: arguments were repaired automatically (renamed 'file_path' to 'path')."
            ),
            "{allowed}"
        );
        harness.cleanup();
    })
    .await;
}
