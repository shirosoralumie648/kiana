//! WP09 plan exit, approval facts, and replay.

use crate::common;

use std::any::Any;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_tool_result, run, settings_from_json,
};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{StopReason, UserContentBlock};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::ui::{
    AutocompleteProviderFactory, CustomFactory, CustomOptions, EditorFactory,
    ExtensionUIDialogOptions, ExtensionUiContext, ExtensionWidgetOptions, FooterFactory,
    HeaderFactory, NotifyKind, PlanApprovalChoice, PlanApprovalRequest, TerminalInputHandler,
    ThemeInfo, ThemeOrName, ThemeResult, WidgetContent, WorkingIndicatorOptions,
};
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{AgentSession, ExtensionBindings, PromptOptions};
use kiana_session_core::session_manager::{SessionEntry, SessionManager, diagnose_session_file};
use kiana_tui::theme::theme::Theme;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use PlanApprovalChoice::{AcceptAuto, AcceptManual, KeepPlanning};

const REQUESTED: &str = "kiana.plan.approval.requested";
const RESOLVED: &str = "kiana.plan.approval.resolved";
const EXIT: &str = "ExitPlanMode";
const REVIEW_DIGEST: &str = "cd259ca9f632b710fcf9f09683a9c016a86117165115cc7cd10f3a52bfef1d77";

type PendingApproval = (
    PlanApprovalRequest,
    ExtensionUIDialogOptions,
    oneshot::Sender<PlanApprovalChoice>,
);
struct TestUi(mpsc::UnboundedSender<PendingApproval>);

macro_rules! unused_methods {
    ($(fn $name:ident(&self $(, $arg:ident: $type:ty)*) $(-> $result:ty)?;)*) => {
        $(fn $name(&self $(, $arg: $type)*) $(-> $result)? {
            unreachable!(concat!("unexpected UI call to ", stringify!($name)))
        })*
    };
}

impl ExtensionUiContext for TestUi {
    fn plan_approval(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanApprovalChoice, String>> {
        let (reply, response) = oneshot::channel();
        self.0.send((request, opts.unwrap(), reply)).unwrap();
        Box::pin(async { Ok(response.await.unwrap_or(KeepPlanning)) })
    }

    unused_methods! {
        fn select(&self, _title: &str, _options: &[String], _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, Option<String>>;
        fn confirm(&self, _title: &str, _message: &str, _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, bool>;
        fn input(&self, _title: &str, _placeholder: Option<&str>, _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, Option<String>>;
        fn notify(&self, _message: &str, _kind: Option<NotifyKind>);
        fn on_terminal_input(&self, _handler: TerminalInputHandler) -> Unsubscribe;
        fn set_status(&self, _key: &str, _text: Option<&str>);
        fn set_working_message(&self, _message: Option<&str>);
        fn set_working_visible(&self, _visible: bool);
        fn set_working_indicator(&self, _options: Option<WorkingIndicatorOptions>);
        fn set_hidden_thinking_label(&self, _label: Option<&str>);
        fn set_widget(&self, _key: &str, _content: Option<WidgetContent>, _options: Option<ExtensionWidgetOptions>);
        fn set_footer(&self, _factory: Option<FooterFactory>);
        fn set_header(&self, _factory: Option<HeaderFactory>);
        fn set_title(&self, _title: &str);
        fn custom(&self, _factory: CustomFactory, _opts: Option<CustomOptions>) -> LocalBoxFuture<'_, Box<dyn Any + Send>>;
        fn paste_to_editor(&self, _text: &str);
        fn set_editor_text(&self, _text: &str);
        fn get_editor_text(&self) -> String;
        fn editor(&self, _title: &str, _prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>>;
        fn add_autocomplete_provider(&self, _factory: AutocompleteProviderFactory);
        fn set_editor_component(&self, _factory: Option<EditorFactory>);
        fn get_editor_component(&self) -> Option<EditorFactory>;
        fn theme(&self) -> Arc<Theme>;
        fn get_all_themes(&self) -> Vec<ThemeInfo>;
        fn get_theme(&self, _name: &str) -> Option<Theme>;
        fn set_theme(&self, _theme: ThemeOrName) -> ThemeResult;
        fn get_tools_expanded(&self) -> bool;
        fn set_tools_expanded(&self, _expanded: bool);
    }
}

async fn harness(
    mode: &str,
    permission: PermissionMode,
    manager: Option<SessionManager>,
) -> Harness {
    create_harness(HarnessOptions {
        settings: Some(settings_from_json(json!({
            "permissions": {"mode": permission.as_str()},
            "planning": {"planMode": mode, "approval": {"defaultChoice": "accept_manual"}}
        }))),
        session_manager: manager,
        ..Default::default()
    })
    .await
}

async fn bind_ui(session: &AgentSession) -> mpsc::UnboundedReceiver<PendingApproval> {
    let (sender, receiver) = mpsc::unbounded_channel();
    session
        .bind_extensions(ExtensionBindings {
            ui_context: Some(Arc::new(TestUi(sender))),
            ..Default::default()
        })
        .await;
    receiver
}

async fn next_approval(receiver: &mut mpsc::UnboundedReceiver<PendingApproval>) -> PendingApproval {
    tokio::time::timeout(Duration::from_secs(1), receiver.recv())
        .await
        .expect("approval should reach the UI")
        .unwrap()
}

async fn call(harness: &Harness, name: &str, args: Value) -> (bool, String) {
    assert!(
        harness
            .session
            .get_active_tool_names()
            .iter()
            .any(|tool| tool == name)
    );
    harness.set_responses(vec![
        faux_tool_response(
            faux_tool_call(
                name,
                args.as_object().unwrap().clone().into_iter().collect(),
            ),
            StopReason::ToolUse,
        ),
        faux_text_response("Done"),
    ]);
    harness
        .session
        .prompt("Call the requested tool".into(), PromptOptions::default())
        .await
        .unwrap();
    let result = get_tool_result(harness, name);
    let [UserContentBlock::Text(content)] = &result.content[..] else {
        panic!("expected one text result for {name}");
    };
    (result.is_error, content.text.clone())
}

async fn enter(harness: &Harness) {
    let (error, text) = call(harness, "EnterPlanMode", json!({})).await;
    assert!(!error && text.contains("Entered plan mode"), "{text}");
    assert_eq!(
        harness.session.permission_mode(),
        Some(PermissionMode::ReadOnly)
    );
}

async fn add_step(harness: &Harness) {
    let (error, text) = call(
        harness,
        "update_plan",
        json!({
            "plan": [{"step": "Review", "status": "pending"}]
        }),
    )
    .await;
    assert!(!error, "{text}");
}

#[tokio::test]
async fn exit_plan_mode_respects_plan_mode_levels() {
    run(async {
        use PermissionMode::{AcceptEdits, Default, ReadOnly};

        for (mode, start, choice, expected) in [
            ("advisory", Default, None, Default),
            ("advisory", ReadOnly, None, ReadOnly),
            ("approval", Default, Some(AcceptAuto), AcceptEdits),
            ("approval", ReadOnly, Some(AcceptAuto), ReadOnly),
            ("approval", Default, Some(AcceptManual), Default),
            ("approval", ReadOnly, Some(AcceptManual), ReadOnly),
            ("approval", Default, Some(KeepPlanning), ReadOnly),
            ("strict", Default, Some(AcceptManual), Default),
            ("strict", Default, Some(KeepPlanning), ReadOnly),
            ("strict", Default, Some(AcceptAuto), ReadOnly),
        ] {
            let harness = harness(mode, start, None).await;
            enter(&harness).await;
            add_step(&harness).await;
            let before = harness.session.plan_state();
            if mode == "strict" {
                assert_eq!(
                    harness.session.leave_plan_mode_off().unwrap_err().message,
                    "Plan mode is strict; approve or keep planning"
                );
                assert_eq!(harness.session.plan_state(), before);
            }

            let effective = match (mode, choice) {
                ("strict", Some(AcceptAuto)) => KeepPlanning,
                (_, choice) => choice.unwrap_or(AcceptManual),
            };
            let result = if let Some(choice) = choice {
                let mut receiver = bind_ui(&harness.session).await;
                let (result, ()) = tokio::join!(call(&harness, EXIT, json!({})), async {
                    let (request, opts, reply) = next_approval(&mut receiver).await;
                    assert_eq!(request.strict, mode == "strict");
                    assert_eq!(
                        request.default_choice,
                        if request.strict {
                            KeepPlanning
                        } else {
                            AcceptManual
                        }
                    );
                    assert!(
                        opts.timeout
                            .is_some_and(|ttl| (0.0..=600_000.0).contains(&ttl))
                    );
                    reply.send(choice).unwrap();
                });
                result
            } else {
                call(&harness, EXIT, json!({})).await
            };
            let approved = effective != KeepPlanning;
            assert_eq!(
                result,
                (
                    false,
                    if approved {
                        "Exited plan mode"
                    } else {
                        "Plan rejected; still in plan mode"
                    }
                    .to_string()
                ),
                "{mode} {choice:?}"
            );
            assert_eq!(
                harness.session.permission_mode(),
                Some(expected),
                "{mode} {choice:?}"
            );
            let state = harness.session.plan_state();
            assert_eq!(state.plan_mode, !approved);
            assert_eq!(state.approved, approved);
            assert_eq!(state.revision, before.revision + u64::from(approved));
            let facts = harness.session.plan_approvals();
            let (_, fact) = facts.approvals.first().unwrap();
            assert_eq!(fact.request.plan_revision, before.revision);
            assert_eq!(fact.resolution.as_ref().unwrap().decision, effective);
            harness.cleanup();
        }

        let off = harness("off", Default, None).await;
        assert!(off.session.get_tool_definition(EXIT).is_none());
        assert!(
            !off.session
                .get_active_tool_names()
                .iter()
                .any(|name| name == EXIT)
        );
        let mut state = off.session.plan_state();
        state.content = Some("Existing plan".into());
        off.session.set_plan_state(state);
        assert_eq!(
            off.session.exit_plan_mode(None).await.unwrap_err().message,
            "Plan mode is disabled"
        );
        off.cleanup();

        let enabled = harness("approval", ReadOnly, None).await;
        enter(&enabled).await;
        enabled.session.leave_plan_mode_off().unwrap();
        assert_eq!(enabled.session.permission_mode(), Some(ReadOnly));
        assert!(!enabled.session.plan_state().plan_mode);
        assert!(!enabled.session.plan_state().approved);
        assert!(enabled.session.plan_approvals().approvals.is_empty());
        assert_eq!(
            enabled.session.leave_plan_mode_off().unwrap_err().message,
            "Not in plan mode."
        );
        enabled.cleanup();
    })
    .await;
}

#[tokio::test]
async fn exit_plan_mode_rejects_empty_plan() {
    run(async {
        for mode in ["off", "advisory", "approval", "strict"] {
            let harness = harness(mode, PermissionMode::Default, None).await;
            if mode != "off" {
                enter(&harness).await;
            }
            for content in [None, Some(""), Some(" \n ")] {
                let mut state = harness.session.plan_state();
                state.content = content.map(str::to_string);
                harness.session.set_plan_state(state.clone());
                let text = if mode == "off" {
                    harness
                        .session
                        .exit_plan_mode(None)
                        .await
                        .unwrap_err()
                        .message
                } else {
                    let (error, text) = call(&harness, EXIT, json!({})).await;
                    assert!(error);
                    text
                };
                assert_eq!(text, "Cannot exit plan mode with an empty plan");
                assert_eq!(harness.session.plan_state(), state);
                assert!(harness.session.plan_approvals().approvals.is_empty());
            }
            harness.cleanup();
        }

        // Legacy plans can have Markdown content without tracked steps.
        let harness = harness("advisory", PermissionMode::Default, None).await;
        enter(&harness).await;
        let mut state = harness.session.plan_state();
        state.content = Some("## Existing plan".into());
        harness.session.set_plan_state(state);
        assert_eq!(
            call(&harness, EXIT, json!({})).await,
            (false, "Exited plan mode".into())
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn no_ui_exit_plan_mode_fails_closed() {
    run(async {
        for mode in ["approval", "strict"] {
            let harness = harness(mode, PermissionMode::Default, None).await;
            enter(&harness).await;
            add_step(&harness).await;
            let before = harness.session.plan_state();
            let result =
                tokio::time::timeout(Duration::from_millis(950), call(&harness, EXIT, json!({})))
                    .await
                    .expect("headless plan approval should return immediately");
            assert_eq!(
                result,
                (true, "Plan approval requires an interactive UI".into())
            );
            assert_eq!(harness.session.plan_state(), before);
            assert_eq!(
                harness.session.permission_mode(),
                Some(PermissionMode::ReadOnly)
            );
            assert!(harness.session.plan_approvals().approvals.is_empty());
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn plan_approval_does_not_apply_after_plan_changes() {
    run(async {
        let harness = harness("approval", PermissionMode::Default, None).await;
        enter(&harness).await;
        add_step(&harness).await;
        let before = harness.session.plan_state();
        let mut receiver = bind_ui(&harness.session).await;
        let (result, ()) = tokio::join!(harness.session.exit_plan_mode(None), async {
            let (_, _, reply) = next_approval(&mut receiver).await;
            let (error, text) = call(
                &harness,
                "update_plan",
                json!({
                    "plan": [{"step": "Revised plan", "status": "pending"}]
                }),
            )
            .await;
            assert!(!error, "{text}");
            reply.send(AcceptAuto).unwrap();
        });
        assert_eq!(
            result.unwrap_err().message,
            "Plan changed while approval was pending"
        );
        let state = harness.session.plan_state();
        assert_eq!(state.revision, before.revision + 1);
        assert!(state.plan_mode);
        assert!(!state.approved);
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::ReadOnly)
        );
        let facts = harness.session.plan_approvals();
        let (_, original) = facts.approvals.first().unwrap();
        assert!(original.resolution.is_none());
        assert_eq!(original.request.plan_revision, before.revision);
        harness.cleanup();
    })
    .await;
}

fn fact(kind: &str, data: Value) -> SessionEntry {
    serde_json::from_value(json!({
        "type": "custom",
        "customType": kind,
        "data": data,
        "id": "fact",
        "timestamp": "2026-01-01T00:00:00.000Z"
    }))
    .unwrap()
}

fn requested() -> Value {
    json!({"approvalId":"A", "planRevision":2, "stepsDigest":"D", "atMs":1000})
}

fn resolved(decision: &str, revision: u64, at_ms: i64) -> Value {
    json!({"approvalId":"A", "planRevision":revision, "decision":decision, "atMs":at_ms})
}

#[tokio::test]
async fn exit_plan_mode_prompts_again_after_an_expired_request() {
    run(async {
        let harness = harness("approval", PermissionMode::Default, None).await;
        enter(&harness).await;
        add_step(&harness).await;
        let revision = harness.session.plan_state().revision;
        harness.session.with_session_manager_mut(|manager| {
            manager
                .append_custom_entry(
                    REQUESTED,
                    Some(json!({
                        "approvalId": "expired",
                        "planRevision": revision,
                        "stepsDigest": REVIEW_DIGEST,
                        "atMs": 1000,
                    })),
                )
                .unwrap();
        });
        let mut receiver = bind_ui(&harness.session).await;
        let (result, ()) = tokio::join!(call(&harness, EXIT, json!({})), async {
            let (_, _, reply) = next_approval(&mut receiver).await;
            let facts = harness.session.plan_approvals();
            assert_eq!(facts.approvals.len(), 2);
            assert_ne!(facts.approvals.last().unwrap().0, "expired");
            reply.send(AcceptManual).unwrap();
        });
        assert_eq!(result, (false, "Exited plan mode".into()));
        harness.cleanup();
    })
    .await;
}

mod plan_approval_facts {
    use super::*;

    #[tokio::test]
    async fn approval_facts_are_first_wins_and_expire_to_reject() {
        run(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().to_str().unwrap();
            let manager = SessionManager::create(path, Some(path), None).unwrap();
            let file = manager.get_session_file().unwrap().to_string();
            let harness = harness("approval", PermissionMode::Default, Some(manager)).await;
            enter(&harness).await;
            add_step(&harness).await;
            let mut receiver = bind_ui(&harness.session).await;
            let (result, ()) = tokio::join!(call(&harness, EXIT, json!({})), async {
                let (_, _, reply) = next_approval(&mut receiver).await;
                let mut fold = harness.session.plan_approvals();
                let (_, approval) = fold.approvals.first().unwrap();
                let request = &approval.request;
                let request_id = request.approval_id.clone();
                let at_ms = request.at_ms;
                assert_eq!(request.plan_revision, 2);
                assert_eq!(request.steps_digest, REVIEW_DIGEST);
                let data = format!(r#"{{"approvalId":"{request_id}","planRevision":2,"stepsDigest":"{REVIEW_DIGEST}","atMs":{at_ms}}}"#);
                assert!(fs::read_to_string(&file).unwrap().contains(&format!(r#""customType":"{REQUESTED}","data":{data},"id""#)));

                let candidate = |decision, revision, since_request| {
                    let mut data = resolved(decision, revision, at_ms + since_request);
                    data["approvalId"] = json!(&request_id);
                    fact(RESOLVED, data)
                };
                fold.observe_entry(&candidate("accept_auto", 1, 1));
                fold.observe_entry(&candidate("maybe", 2, 2));
                assert_eq!(fold.warnings.len(), 1);
                assert_eq!(fold.approvals[&request_id].status_at(at_ms + 599_999).as_str(), "pending");
                let expired = fold.approvals[&request_id].status_at(at_ms + 600_000);
                assert_eq!(expired.as_str(), "timed_out");
                assert_eq!(expired.decision(), Some(KeepPlanning));
                fold.observe_entry(&candidate("accept_manual", 2, 599_999));
                fold.observe_entry(&candidate("keep_planning", 2, 599_999));
                let status = fold.approvals[&request_id].status_at(at_ms + 600_000);
                assert_eq!(status.as_str(), "accepted");
                assert_eq!(status.decision(), Some(AcceptManual));
                reply.send(AcceptManual).unwrap();
            });
            assert_eq!(result, (false, "Exited plan mode".into()));

            let live = harness.session.plan_approvals();
            let (_, approval) = live.approvals.first().unwrap();
            let resolution = approval.resolution.as_ref().unwrap();
            let id = &approval.request.approval_id;
            let at_ms = resolution.at_ms;
            let data = format!(r#"{{"approvalId":"{id}","planRevision":2,"decision":"accept_manual","atMs":{at_ms}}}"#);
            assert!(fs::read_to_string(&file).unwrap().contains(&format!(r#""customType":"{RESOLVED}","data":{data},"id""#)));
            let replay = SessionManager::open(&file, None, None).unwrap();
            assert_eq!(live, AgentSession::fold_plan_approvals(&replay.get_branch(None), 600));
            harness.cleanup();
        }).await;
    }
}

#[tokio::test]
async fn approval_replay_handles_duplicates_and_corruption() {
    let request = || fact(REQUESTED, requested());
    let accept = || fact(RESOLVED, resolved("accept_manual", 2, 2000));
    let reject = || fact(RESOLVED, resolved("keep_planning", 2, 2001));
    let mut missing_id = requested();
    missing_id
        .as_object_mut()
        .unwrap()
        .shift_remove("approvalId");
    let mut invalid_time = resolved("accept_auto", 2, 2000);
    invalid_time["atMs"] = json!("2000");
    let mut duplicate_request = requested();
    duplicate_request["atMs"] = json!(10_000);
    duplicate_request["planRevision"] = json!(3);

    for (label, entries, at_ms, status, decision, warnings) in [
        (
            "duplicate resolution",
            vec![request(), accept(), reject()],
            2_100,
            "accepted",
            Some(AcceptManual),
            0,
        ),
        (
            "resolution before request",
            vec![accept(), request()],
            2_100,
            "pending",
            None,
            0,
        ),
        (
            "unknown decision",
            vec![request(), fact(RESOLVED, resolved("maybe", 2, 2_000))],
            2_100,
            "pending",
            None,
            1,
        ),
        (
            "non-object data",
            vec![request(), fact(RESOLVED, json!([]))],
            2_100,
            "pending",
            None,
            1,
        ),
        (
            "missing approvalId",
            vec![fact(REQUESTED, missing_id), request()],
            2_100,
            "pending",
            None,
            1,
        ),
        (
            "invalid atMs",
            vec![request(), fact(RESOLVED, invalid_time)],
            2_100,
            "pending",
            None,
            1,
        ),
        (
            "revision mismatch",
            vec![request(), fact(RESOLVED, resolved("accept_auto", 1, 2_000))],
            2_100,
            "pending",
            None,
            0,
        ),
        (
            "duplicate request",
            vec![request(), fact(REQUESTED, duplicate_request), reject()],
            2_100,
            "rejected",
            Some(KeepPlanning),
            0,
        ),
        (
            "no resolution at deadline",
            vec![request()],
            601_000,
            "timed_out",
            Some(KeepPlanning),
            0,
        ),
        (
            "late resolution",
            vec![
                request(),
                fact(RESOLVED, resolved("accept_auto", 2, 601_000)),
            ],
            601_000,
            "timed_out",
            Some(KeepPlanning),
            0,
        ),
    ] {
        let mut live = AgentSession::fold_plan_approvals(&[], 600);
        for entry in &entries {
            live.observe_entry(entry);
        }
        let replay = AgentSession::fold_plan_approvals(&entries, 600);
        assert_eq!(live, replay, "{label}");
        assert_eq!(replay.warnings.len(), warnings, "{label}");
        assert_eq!(replay.approvals["A"].request.at_ms, 1000, "{label}");
        let actual = replay.approvals["A"].status_at(at_ms);
        assert_eq!(actual.as_str(), status, "{label}");
        assert_eq!(actual.decision(), decision, "{label}");
    }

    run(async {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_str().unwrap();
        let manager = SessionManager::create(path, Some(path), None).unwrap();
        let file = manager.get_session_file().unwrap().to_string();
        let harness = harness("approval", PermissionMode::Default, Some(manager)).await;
        enter(&harness).await;
        add_step(&harness).await;
        let before = harness.session.plan_state();
        harness.session.with_session_manager_mut(|manager| {
            let mut pending = requested();
            pending["stepsDigest"] = json!(REVIEW_DIGEST);
            manager
                .append_custom_entry(REQUESTED, Some(pending))
                .unwrap();
        });
        let live = harness.session.plan_approvals();
        harness.cleanup();
        drop(harness);

        OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(br#"{"type":"custom","customType":"kiana.plan.approval.resolved","data":"#)
            .unwrap();
        let diagnosis = diagnose_session_file(&file).unwrap();
        assert_eq!(diagnosis.health.malformed_lines(), 1);
        let manager = SessionManager::open(&file, None, None).unwrap();
        let resumed = self::harness("approval", PermissionMode::Default, Some(manager)).await;
        assert_eq!(resumed.session.plan_state(), before);
        assert_eq!(resumed.session.plan_approvals(), live);
        let resumed_approval = &live.approvals["A"];
        assert_eq!(
            resumed_approval.status_at(601_000).decision(),
            Some(KeepPlanning)
        );
        let mut receiver = bind_ui(&resumed.session).await;
        let (result, ()) = tokio::join!(resumed.session.exit_plan_mode(None), async {
            let (_, _, reply) = next_approval(&mut receiver).await;
            reply.send(KeepPlanning).unwrap();
        });
        assert_eq!(result.unwrap(), "Plan rejected; still in plan mode");
        assert_eq!(resumed.session.plan_state(), before);
        let approvals = resumed.session.plan_approvals();
        assert_eq!(&approvals.approvals["A"], resumed_approval);
        assert_eq!(approvals.approvals.len(), live.approvals.len() + 1);
        resumed.cleanup();
    })
    .await;
}
