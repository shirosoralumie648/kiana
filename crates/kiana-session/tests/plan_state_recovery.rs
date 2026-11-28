mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Harness, HarnessOptions, create_harness, factory, faux_text_response, run};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent, ToolCall,
    ToolResultMessage, UserContentBlock,
};
use kiana_ext_api::types::ExtensionApi;
use kiana_permissions::PermissionMode;
use kiana_session::agent_session::{PlanStepStatus, PromptOptions, SessionPlanState};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};

const STATE: &str = "kiana.plan.state";

fn state(revision: u64, steps: Value) -> Value {
    json!({
        "schemaVersion":1,
        "planId":format!("plan-{revision}"),
        "revision":revision,
        "steps":steps,
        "planMode":"strict",
        "approved":false,
        "path":null,
        "prePlanMode":"default",
        "updatedAt":1_764_350_000_000_i64 + revision as i64
    })
}

async fn restore(entries: Vec<(&str, Value)>) -> Harness {
    let workspace = tempfile::tempdir().unwrap();
    let mut manager =
        SessionManager::in_memory(workspace.path().to_str().unwrap(), None, None).unwrap();
    for (custom_type, data) in entries {
        manager
            .append_custom_entry(custom_type, Some(data))
            .unwrap();
    }
    create_harness(HarnessOptions {
        session_manager: Some(manager),
        ..HarnessOptions::default()
    })
    .await
}

#[tokio::test]
async fn plan_state_folds_legacy_and_new_entries() {
    // 子进程捕获实际恢复入口产生的告警，避免改动其他测试的全局输出。
    const CHECK_WARNING: &str = "KIANA_PLAN_STATE_RECOVERY_CHECK_WARNING";
    if std::env::var_os(CHECK_WARNING).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "plan_state_folds_legacy_and_new_entries",
                "--nocapture",
            ])
            .env(CHECK_WARNING, "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            output.status.success(),
            "{stderr}\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(
            stderr
                .matches("warning: kiana.plan.state: unsupported schemaVersion 99")
                .count(),
            1
        );
        assert_eq!(
            stderr
                .matches("warning: kiana.plan.state: invalid plan state data")
                .count(),
            1
        );
        return;
    }

    run(async {
        let low = state(1, json!([{"step":"X","status":"pending"}]));
        let mut high = state(
            3,
            json!([
                {"step":"X","status":"completed"},
                {"step":"Y","status":"blocked","activeForm":"Doing Y"}
            ]),
        );
        high["approved"] = json!(true);
        high["path"] = json!("new.md");
        high["content"] = json!("New plan");
        high["explanation"] = json!("Phase 2");
        let mut future = state(99, json!([{"step":"Z","status":"pending"}]));
        future["schemaVersion"] = json!(99);
        let mut invalid = state(4, json!([]));
        invalid.as_object_mut().unwrap().remove("steps");
        let harness = restore(vec![
            (
                "plan-mode",
                json!({"enabled":true, "approved":false, "content":"old", "planFilePath":"old.md"}),
            ),
            (STATE, low.clone()),
            (STATE, high),
            (STATE, future),
            (STATE, low),
            (STATE, invalid),
            (
                "plan-mode",
                json!({"enabled":false, "approved":false, "path":"later.md"}),
            ),
        ])
        .await;
        let plan = harness.session.plan_state();
        assert_eq!(plan.plan_id.as_deref(), Some("plan-3"));
        assert_eq!(plan.revision, 3);
        assert_eq!(plan.path.as_deref(), Some("new.md"));
        assert_eq!(plan.content.as_deref(), Some("New plan"));
        assert_eq!(plan.explanation.as_deref(), Some("Phase 2"));
        assert_eq!(plan.updated_at, Some(1_764_350_000_003));
        assert_eq!(plan.pre_plan_mode, Some(PermissionMode::Default));
        assert!(plan.approved && plan.plan_mode);
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].step, "X");
        assert_eq!(plan.steps[0].status, PlanStepStatus::Completed);
        assert_eq!(plan.steps[1].step, "Y");
        assert_eq!(plan.steps[1].status, PlanStepStatus::Blocked);
        assert_eq!(plan.steps[1].active_form.as_deref(), Some("Doing Y"));
        assert_eq!(plan.prune_paths(), ["new.md"]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn legacy_only_entries_keep_old_semantics() {
    run(async {
        let harness = restore(vec![
            (
                "plan-mode",
                json!({"enabled":true,"content":"# The plan","planFilePath":"local://old.md"}),
            ),
            (
                "plan-mode",
                json!({"approved":true,"planPath":" ","todos":["extension state"]}),
            ),
        ])
        .await;
        assert_eq!(
            harness.session.plan_state(),
            SessionPlanState {
                path: Some("local://old.md".into()),
                content: Some("# The plan".into()),
                plan_mode: true,
                approved: true,
                ..SessionPlanState::default()
            }
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn plan_state_falls_back_to_legacy_when_v1_data_is_invalid() {
    run(async {
        for data in [
            json!(null),
            json!([]),
            json!({"schemaVersion":1,"revision":3}),
        ] {
            let harness = restore(vec![
                (
                    "plan-mode",
                    json!({"enabled":true,"path":"old.md","approved":true}),
                ),
                (STATE, data),
            ])
            .await;
            let plan = harness.session.plan_state();
            assert!(plan.plan_mode && plan.approved);
            assert_eq!(plan.path.as_deref(), Some("old.md"));
            assert!(plan.plan_id.is_none());
            assert_eq!(plan.revision, 0);
            assert!(plan.steps.is_empty());
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn plan_state_observes_extension_appends_in_revision_order() {
    run(async {
        let api: Rc<RefCell<Option<std::sync::Arc<dyn ExtensionApi>>>> = Rc::default();
        let saved_api = Rc::clone(&api);
        let harness = create_harness(HarnessOptions {
            extension_factories: vec![factory(move |extension| {
                *saved_api.borrow_mut() = Some(extension)
            })],
            ..HarnessOptions::default()
        })
        .await;
        let api = api.borrow_mut().take().unwrap();
        api.append_entry(
            "plan-mode",
            Some(json!({"enabled":true,"path":"legacy.md"})),
        );
        assert_eq!(
            harness.session.plan_state().path.as_deref(),
            Some("legacy.md")
        );
        api.append_entry(
            STATE,
            Some(state(3, json!([{"step":"Keep", "status":"pending"}]))),
        );
        api.append_entry(STATE, Some(state(1, json!([]))));
        api.append_entry("plan-mode", Some(json!({"enabled":false})));
        let plan = harness.session.plan_state();
        assert_eq!(plan.revision, 3);
        assert_eq!(plan.steps[0].step, "Keep");
        assert!(plan.plan_mode);
        assert!(plan.path.is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn recovered_plan_path_is_protected_from_aggregate_pruning() {
    run(async {
        for protected in [true, false] {
            let mut data = state(1, json!([]));
            data["path"] = json!(if protected { "plan.md" } else { "other.md" });
            let harness = restore(vec![(STATE, data)]).await;
            harness.append_session_message(AgentMessage::Standard(Message::Assistant(
                AssistantMessage {
                    content: vec![AssistantContentBlock::ToolCall(ToolCall {
                        kind_tool_call: Default::default(),
                        id: "call_plan".into(),
                        name: "read".into(),
                        arguments: [("path".to_string(), json!("plan.md"))]
                            .into_iter()
                            .collect(),
                        thought_signature: None,
                        namespace: None,
                        arguments_error: None,
                    })],
                    stop_reason: StopReason::ToolUse,
                    ..AssistantMessage::default()
                },
            )));
            let result_id = harness.append_session_message(AgentMessage::Standard(
                Message::ToolResult(ToolResultMessage {
                    role: Default::default(),
                    tool_call_id: "call_plan".into(),
                    tool_name: "read".into(),
                    content: vec![UserContentBlock::Text(TextContent {
                        kind_text: Default::default(),
                        text: "x".repeat(400_000),
                        text_signature: None,
                    })],
                    details: None,
                    usage: None,
                    nested_calls: None,
                    is_error: false,
                    timestamp: 0,
                    duration_ms: None,
                }),
            ));
            harness.set_responses(vec![faux_text_response("Done")]);
            harness
                .session
                .prompt("Continue".into(), PromptOptions::default())
                .await
                .unwrap();
            let cleared = harness.session_entries().iter().any(|entry| {
                matches!(entry, SessionEntry::ContextEdit(edit) if edit.target_id == result_id)
            });
            assert_eq!(cleared, !protected);
            harness.cleanup();
        }
    })
    .await;
}
