use crate::common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{Harness, HarnessOptions, create_harness, factory, faux_text_response, run};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent, ToolCall,
    ToolResultMessage, UserContentBlock,
};
use kiana_config::logging::{self, LogLevel};
use kiana_ext_api::types::ExtensionApi;
use kiana_policy::PermissionMode;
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
    // Initialize the global logger in a subprocess to keep other tests isolated.
    const LOG_DIR: &str = "KIANA_PLAN_STATE_RECOVERY_LOG_DIR";
    let Some(log_dir) = std::env::var_os(LOG_DIR) else {
        let log_dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("plan_state_folds_legacy_and_new_entries"),
                "--nocapture",
            ])
            .env(LOG_DIR, log_dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let log = std::fs::read_to_string(logging::log_path(log_dir.path())).unwrap();
        for warning in [
            "WARN  kiana::plan_state: kiana.plan.state: unsupported schemaVersion 99",
            "WARN  kiana::plan_state: kiana.plan.state: invalid plan state data",
        ] {
            assert_eq!(log.matches(warning).count(), 1, "{log}");
        }
        return;
    };
    assert!(logging::init_with_level(log_dir, LogLevel::Warn).enabled);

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
            // Only a Work PM has an aggregate pruning budget. An Agent
            // archives at tool completion without editing earlier messages.
            harness.session.set_active_work(Some(kiana_session::subagent::WorkId(1)));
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
                        text: "x".repeat(
                            (kiana_session_core::compaction::pruning::DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS
                                as usize
                                + 10_000)
                                * 4,
                        ),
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

#[tokio::test]
async fn plan_state_crash_recovery_and_forward_compat() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use common::settings_from_json;
    use kiana_ext_api::ui::PlanApprovalChoice;
    use kiana_session::approval_broker::args_digest;
    use kiana_session_core::session_manager::diagnose_session_file;
    use tokio_util::sync::CancellationToken;

    const REQUESTED: &str = "kiana.plan.approval.requested";
    const RESOLVED: &str = "kiana.plan.approval.resolved";
    const TTL_MS: i64 = 60_000;

    run(async {
        for expired in [false, true] {
            let workspace = tempfile::tempdir().unwrap();
            let transcript = workspace.path().join("session.jsonl");
            let plan_path = workspace.path().join("recovered.md");
            let body = "# Recovered plan\n";
            std::fs::write(&plan_path, body).unwrap();
            let steps = json!([{"step":"Recover the plan","status":"pending"}]);
            let mut latest = state(3, steps.clone());
            latest["path"] = json!(plan_path);
            latest["futureField"] = json!({"editor":"future client"});
            latest["steps"][0]["futureField"] = json!(true);
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            let at_ms = if expired { now - TTL_MS } else { now };
            let header = json!({
                "type":"session", "id":"recovery-session", "version":3,
                "timestamp":"2026-01-01T00:00:00.000Z", "cwd":workspace.path(),
            });
            let legacy = json!({"enabled":true,"path":"legacy.md","approved":false});
            let facts = [
                ("legacy", Value::Null, "plan-mode", legacy.clone()),
                ("latest", json!("legacy"), STATE, latest),
                ("older", json!("latest"), STATE, state(2, steps.clone())),
                (
                    "pending",
                    json!("older"),
                    REQUESTED,
                    json!({
                        "approvalId":"crash-pending",
                        "planRevision":3,
                        "stepsDigest":args_digest(&steps),
                        "atMs":at_ms,
                        "futureField":true,
                    }),
                ),
            ];
            let entries = facts.into_iter().map(|(id, parent, kind, data)| {
                json!({
                    "type":"custom", "id":id, "parentId":parent, "customType":kind,
                    "timestamp":"2026-01-01T00:00:00.000Z", "data":data,
                })
            });
            let mut jsonl = std::iter::once(header)
                .chain(entries)
                .map(|entry| kiana_json::stringify(&entry) + "\n")
                .collect::<String>();
            jsonl.push_str(
                r#"{"type":"custom","customType":"kiana.plan.approval.resolved","data":"#,
            );
            std::fs::write(&transcript, jsonl).unwrap();

            let file = transcript.to_str().unwrap();
            assert_eq!(
                diagnose_session_file(file)
                    .unwrap()
                    .health
                    .malformed_lines(),
                1
            );
            for attempt in 0..2 {
                let manager = SessionManager::open(file, None, None).unwrap();
                // The legacy reader only consumes plan-mode. Its record survives the new format.
                let entries = manager.get_entries();
                let legacy_data: Vec<_> = entries
                    .iter()
                    .filter_map(|entry| match entry {
                        SessionEntry::Custom(custom) if custom.custom_type == "plan-mode" => {
                            custom.data.as_ref()
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(legacy_data, [&legacy]);
                let harness = create_harness(HarnessOptions {
                    session_manager: Some(manager),
                    settings: Some(settings_from_json(json!({
                        "planning": {
                            "planMode":"advisory", "plansDirectory":"plans",
                            "approval":{"ttlSeconds":60}
                        }
                    }))),
                    ..Default::default()
                })
                .await;
                let session = &harness.session;
                let plan = session.plan_state();
                assert_eq!(plan.plan_id.as_deref(), Some("plan-3"));
                let already_approved = !expired && attempt == 1;
                assert_eq!(plan.revision, if already_approved { 4 } else { 3 });
                assert_eq!(plan.plan_mode, !already_approved);
                assert_eq!(plan.approved, already_approved);
                assert_eq!(plan.steps[0].step, "Recover the plan");
                if !already_approved {
                    assert_eq!(plan.path.as_deref(), plan_path.to_str());
                    assert!(plan.content.as_deref().unwrap().contains(body.trim()));
                }
                let approvals = session.plan_approvals();
                assert!(approvals.warnings.is_empty(), "{:?}", approvals.warnings);
                assert_eq!(
                    approvals.approvals.len(),
                    1 + usize::from(expired && attempt == 1)
                );
                let approval = &approvals.approvals["crash-pending"];
                assert_eq!(approval.resolution.is_some(), already_approved);
                if !already_approved {
                    assert_eq!(approval.status_at(at_ms + TTL_MS - 1).as_str(), "pending");
                    assert_eq!(
                        approval.status_at(at_ms + TTL_MS).decision(),
                        Some(PlanApprovalChoice::KeepPlanning),
                    );
                }
                if expired && attempt == 1 {
                    let (rejected_id, rejected) = approvals.approvals.last().unwrap();
                    assert_ne!(rejected_id, "crash-pending");
                    assert_eq!(rejected.status_at(now + TTL_MS).as_str(), "rejected");
                }
                // A fresh request after expiry can be rejected without changing the recovered plan.
                let cancel_retry = expired && attempt == 0;
                let signal = cancel_retry.then(|| {
                    let signal = CancellationToken::new();
                    signal.cancel();
                    signal
                });
                let result = session.exit_plan_mode(signal).await;
                if cancel_retry {
                    assert_eq!(result.unwrap(), "Plan rejected; still in plan mode");
                    assert_eq!(session.plan_state(), plan);
                } else if already_approved {
                    assert_eq!(result.unwrap_err().message, "Not in plan mode.");
                } else {
                    assert_eq!(result.unwrap(), "Exited plan mode");
                }
                let resolutions = if expired { attempt + 1 } else { 1 };
                let requests = resolutions + usize::from(expired);
                for (kind, count) in [(REQUESTED, requests), (RESOLVED, resolutions)] {
                    assert_eq!(
                        harness
                            .session_entries()
                            .iter()
                            .filter(|entry| matches!(
                                entry,
                                SessionEntry::Custom(custom) if custom.custom_type == kind
                            ))
                            .count(),
                        count,
                        "{kind}, expired={expired}, attempt={attempt}",
                    );
                }
                harness.cleanup();
                drop(harness);
            }
        }
    })
    .await;
}
