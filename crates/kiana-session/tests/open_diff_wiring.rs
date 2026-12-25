//! 验证内建写入工具的 IDE 差异确认和权限顺序。

use crate::common;

use std::fs;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_message_text, get_tool_result, run, settings_from_json,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason, ToolResultMessage};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::PromptOptions;
use kiana_session::integrations::ide::{
    IdeConnectionInfo, IdeDiffOutcome, IdeDiffRequest, IdeIntegration, IdeIntegrationError,
    IdeSelectionState, IdeStatus,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct DiffIde {
    calls: Mutex<Vec<IdeDiffRequest>>,
    result: Result<IdeDiffOutcome, IdeIntegrationError>,
}

impl DiffIde {
    fn attach(harness: &Harness, result: Result<IdeDiffOutcome, IdeIntegrationError>) -> Arc<Self> {
        let ide = Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            result,
        });
        harness.session.set_ide_runtime(Some(ide.clone()));
        ide
    }
}

#[async_trait]
impl IdeIntegration for DiffIde {
    async fn open_diff(
        &self,
        request: IdeDiffRequest,
        _: &CancellationToken,
    ) -> Result<IdeDiffOutcome, IdeIntegrationError> {
        self.calls.lock().unwrap().push(request);
        self.result.clone()
    }

    async fn send_turn_context_update(
        &self,
        _: bool,
        _: &CancellationToken,
    ) -> Result<bool, IdeIntegrationError> {
        Ok(false)
    }

    async fn status(&self) -> IdeStatus {
        IdeStatus::default()
    }

    async fn connect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn disconnect(&self) -> Result<bool, IdeIntegrationError> {
        unreachable!()
    }

    async fn reconnect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn request(
        &self,
        _: &str,
        _: Value,
        _: &CancellationToken,
    ) -> Result<Value, IdeIntegrationError> {
        unreachable!()
    }

    async fn selection_state(&self) -> IdeSelectionState {
        IdeSelectionState::default()
    }
}

async fn setup(settings: Value) -> Harness {
    let harness = create_harness(HarnessOptions {
        settings: Some(settings_from_json(settings)),
        ..Default::default()
    })
    .await;
    harness
        .session
        .set_permission_mode(PermissionMode::Workspace);
    harness
}

async fn call_tool(harness: &Harness, tool: &str, args: Value) -> ToolResultMessage {
    harness.set_responses(vec![
        faux_tool_response(
            faux_tool_call(
                tool,
                args.as_object().unwrap().clone().into_iter().collect(),
            ),
            StopReason::ToolUse,
        ),
        faux_text_response("Done"),
    ]);
    harness
        .session
        .prompt("Run the tool".into(), PromptOptions::default())
        .await
        .unwrap();
    get_tool_result(harness, tool)
}

async fn read_fixture(harness: &Harness) {
    fs::write(harness.temp_dir.path().join("file.txt"), "before\n").unwrap();
    let result = call_tool(harness, "read", json!({"path": "file.txt"})).await;
    assert!(!result.is_error, "{result:?}");
}

fn edit_args() -> Value {
    json!({"path": "file.txt", "edits": [{"oldText": "before", "newText": "proposed"}]})
}

fn write_args(path: &str) -> Value {
    json!({"path": path, "content": "proposed\n"})
}

#[tokio::test]
async fn accepted_edit_uses_the_content_returned_by_ide() {
    run(async {
        let harness = setup(json!({})).await;
        read_fixture(&harness).await;
        let ide = DiffIde::attach(
            &harness,
            Ok(IdeDiffOutcome::Accepted {
                content: "user edit\n".into(),
            }),
        );
        let result = call_tool(&harness, "edit", edit_args()).await;
        assert!(!result.is_error, "{result:?}");
        let path = harness
            .temp_dir
            .path()
            .join("file.txt")
            .canonicalize()
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "user edit\n");
        assert_eq!(
            *ide.calls.lock().unwrap(),
            [IdeDiffRequest {
                path: path.to_string_lossy().into_owned(),
                old_content: "before\n".into(),
                new_content: "proposed\n".into(),
                read_only: false,
            }]
        );
        assert!(
            result
                .details
                .as_ref()
                .and_then(|details| details.get("diffFallback"))
                .is_none()
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rejected_write_preserves_existing_file() {
    run(async {
        let harness = setup(json!({})).await;
        read_fixture(&harness).await;
        let ide = DiffIde::attach(&harness, Ok(IdeDiffOutcome::Rejected));
        let result = call_tool(&harness, "write", write_args("file.txt")).await;
        assert!(result.is_error);
        assert!(
            get_message_text(&AgentMessage::Standard(Message::ToolResult(result)))
                .contains("diff rejected by user")
        );
        assert_eq!(
            fs::read_to_string(harness.temp_dir.path().join("file.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(ide.calls.lock().unwrap()[0].old_content, "before\n");
        assert_eq!(ide.calls.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn native_and_disconnected_write_without_a_fallback_marker() {
    run(async {
        for (mode, expected_calls) in [("native", 0), ("auto", 1)] {
            let harness = setup(json!({"ide": {"diffTool": mode}})).await;
            let ide = DiffIde::attach(&harness, Err(IdeIntegrationError::NotConnected));
            let result = call_tool(&harness, "write", write_args("new.txt")).await;
            assert!(!result.is_error, "{result:?}");
            assert!(
                result.details.as_ref().is_none_or(Value::is_null),
                "{result:?}"
            );
            assert_eq!(
                fs::read_to_string(harness.temp_dir.path().join("new.txt")).unwrap(),
                "proposed\n"
            );
            assert_eq!(ide.calls.lock().unwrap().len(), expected_calls);
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn timeout_and_transport_failures_write_proposed_content_with_fallback_marker() {
    run(async {
        let harness = setup(json!({})).await;
        for (path, error, fallback) in [
            (
                "timeout.txt",
                IdeIntegrationError::TimedOut { timeout_ms: 100 },
                "timeout",
            ),
            (
                "transport.txt",
                IdeIntegrationError::Transport("Broken pipe".into()),
                "transport",
            ),
            (
                "protocol.txt",
                IdeIntegrationError::Protocol("Invalid response".into()),
                "transport",
            ),
        ] {
            let ide = DiffIde::attach(&harness, Err(error));
            let result = call_tool(&harness, "write", write_args(path)).await;
            assert!(!result.is_error, "{result:?}");
            assert_eq!(result.details, Some(json!({"diffFallback": fallback})));
            assert_eq!(
                fs::read_to_string(harness.temp_dir.path().join(path)).unwrap(),
                "proposed\n"
            );
            let calls = ide.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert!(calls[0].old_content.is_empty());
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn permission_denials_precede_open_diff_for_edit_and_write() {
    run(async {
        let harness = setup(json!({})).await;
        read_fixture(&harness).await;
        let ide = DiffIde::attach(
            &harness,
            Ok(IdeDiffOutcome::Accepted {
                content: "unexpected".into(),
            }),
        );
        harness.session.set_permission_rules(vec![
            PermissionRule::tool("edit", RuleDecision::Deny),
            PermissionRule::tool("write", RuleDecision::Deny),
        ]);
        for (tool, args) in [("edit", edit_args()), ("write", write_args("file.txt"))] {
            let result = call_tool(&harness, tool, args).await;
            assert!(result.is_error);
            assert!(
                get_message_text(&AgentMessage::Standard(Message::ToolResult(result)))
                    .contains("Permission denied")
            );
        }
        assert_eq!(harness.events_of_type("permission_denied").len(), 2);
        assert!(ide.calls.lock().unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(harness.temp_dir.path().join("file.txt")).unwrap(),
            "before\n"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn apply_patch_never_opens_ide_diff() {
    run(async {
        let harness = setup(json!({"tools": {"applyPatch": {"models": ["*"]}}})).await;
        let ide = DiffIde::attach(&harness, Ok(IdeDiffOutcome::Rejected));
        let result = call_tool(
            &harness,
            "apply_patch",
            json!({
                "patch": "*** Begin Patch\n*** Add File: patched.txt\n+patched\n*** End Patch"
            }),
        )
        .await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(
            fs::read_to_string(harness.temp_dir.path().join("patched.txt")).unwrap(),
            "patched\n"
        );
        assert!(ide.calls.lock().unwrap().is_empty());
        harness.cleanup();
    })
    .await;
}
