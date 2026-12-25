use crate::common;
use crate::session_support;

use std::sync::Arc;
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run};
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{Message, SystemContent, SystemMessage, SystemRole, Tool};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::AgentSession;
use kiana_session::approval_broker::{
    APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalRecord, ApprovalStatus, now_ms, request_data,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::subagent::task_tool::{TASK_TOOL_FAMILY, is_delegation_tool_name};
use kiana_session::subagent::work::build_work_request;
use kiana_session::subagent::{
    RunId, SubagentRuntimeOptions, WorkEvent, WorkEventKind, WorkId, WorkOptions, WorkRecord,
    WorkRecovery, WorkResult, WorkStore,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

fn active_family(session: &AgentSession) -> Vec<String> {
    session
        .get_active_tool_names()
        .into_iter()
        .filter(|name| is_delegation_tool_name(name))
        .collect()
}

async fn sdk_session(
    fixture: &session_support::SdkFixture,
    configured: Value,
    tools: Option<Vec<String>>,
    exclude_tools: Option<Vec<String>>,
    session_manager: Option<SessionManager>,
) -> AgentSession {
    let settings_manager = SettingsManager::in_memory(session_support::settings(configured));
    let loader =
        session_support::empty_loader(&fixture.cwd, &fixture.agent_dir, &settings_manager).await;
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        model: fixture.model(None),
        model_runtime: Some(fixture.model_runtime.clone()),
        settings_manager: Some(settings_manager),
        session_manager: Some(
            session_manager
                .unwrap_or_else(|| SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ),
        resource_loader: Some(loader),
        tools,
        exclude_tools,
        ..Default::default()
    })
    .await
    .expect("session")
    .session
}

fn recorded_tools(cwd: &str, names: &[&str]) -> SessionManager {
    let mut manager = SessionManager::in_memory(cwd, None, None).unwrap();
    manager
        .append_message(AgentMessage::Standard(Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text(String::new()),
            sections: None,
            tools_added: Some(
                names
                    .iter()
                    .map(|name| Tool {
                        name: (*name).to_string(),
                        description: String::new(),
                        parameters: json!({"type": "object"}),
                        constrained_sampling: None,
                    })
                    .collect(),
            ),
            tools_removed: None,
            timestamp: 0,
        })))
        .unwrap();
    manager
}

fn task_args(background: bool) -> Value {
    json!({
        "description": "inspect fixture",
        "prompt": "Inspect the fixture and report back.",
        "acceptance_criteria": ["file:acceptance.txt exists"],
        "run_in_background": background,
    })
}

async fn task_harness(state: &std::path::Path) -> Harness {
    let harness = create_harness(HarnessOptions {
        continuity: Some(ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: true,
            ..ContinuityOptions::new(state)
        }),
        ..Default::default()
    })
    .await;
    std::fs::write(harness.temp_dir.path().join("acceptance.txt"), "ok").unwrap();
    harness
}

async fn event(receiver: &mut mpsc::UnboundedReceiver<WorkEvent>) -> WorkEvent {
    tokio::time::timeout(Duration::from_secs(10), receiver.recv())
        .await
        .expect("time to publish Work event")
        .expect("observer is still connected")
}

async fn start_held_worker(harness: &Harness) -> (Value, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let started = Arc::new(Notify::new());
    let release_worker = Arc::clone(&release);
    let started_worker = Arc::clone(&started);
    harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let release = Arc::clone(&release_worker);
        let started = Arc::clone(&started_worker);
        async move {
            let cancel = input
                .options
                .and_then(|options| options.signal)
                .expect("worker request cancellation token");
            started.notify_one();
            tokio::select! {
                _ = release.notified() => {}
                _ = cancel.cancelled() => {}
            }
            faux_assistant_message("child finished", Default::default())
        }
    })]);
    let launched = harness
        .session
        .execute_tool_for_host("task", task_args(true), None)
        .await
        .expect("launch background task");
    assert_eq!(launched.details["degradationReason"], "default_serial");
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("worker reached provider");
    let handle = json!({
        "work_id": launched.details["workId"],
        "run_id": launched.details["runId"],
        "generation": launched.details["generation"],
    });
    (handle, release)
}

async fn wait_args(
    session: &AgentSession,
    mut handle: Value,
    timeout_ms: u64,
    cancel: Option<CancellationToken>,
) -> Value {
    handle["timeout_ms"] = json!(timeout_ms);
    session
        .execute_tool_for_host("task_wait", handle, cancel)
        .await
        .expect("wait")
        .details
}

#[tokio::test]
async fn work_d1_task_family_default_active_respects_opt_out_exclude_and_filters_subagents() {
    run(async {
        let fixture = session_support::sdk_fixture(None).await;
        let session = sdk_session(&fixture, json!({}), None, None, None).await;
        assert_eq!(active_family(&session), TASK_TOOL_FAMILY);
        for name in TASK_TOOL_FAMILY {
            assert_eq!(
                session.get_tool_definition(name).unwrap().default_active,
                Some(true)
            );
            assert!(
                !session
                    .subagent_parent_context()
                    .tools
                    .names()
                    .iter()
                    .any(|tool| tool == name)
            );
        }
        let error = session
            .execute_tool_for_host("task", task_args(true), None)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("background_continuity_unavailable"),
            "{error}"
        );
        session.dispose();

        let session =
            sdk_session(&fixture, json!({"defaultTools":["read"]}), None, None, None).await;
        assert!(active_family(&session).is_empty());
        assert_eq!(session.get_active_tool_names(), ["read"]);
        session.dispose();

        let session = sdk_session(
            &fixture,
            json!({}),
            Some(vec!["read".into(), "bash".into()]),
            None,
            None,
        )
        .await;
        assert_eq!(session.get_active_tool_names(), ["read", "bash"]);
        session.dispose();

        let session = sdk_session(&fixture, json!({}), None, Some(vec!["task".into()]), None).await;
        assert!(active_family(&session).is_empty());
        assert!(
            TASK_TOOL_FAMILY
                .iter()
                .all(|name| session.get_tool_definition(name).is_none())
        );
        session.dispose();

        let session = sdk_session(
            &fixture,
            json!({}),
            None,
            Some(vec!["task_interrupt".into()]),
            None,
        )
        .await;
        assert!(session.get_tool_definition("task_interrupt").is_none());
        assert_eq!(
            active_family(&session),
            ["task", "task_send", "task_wait", "task_resume"]
        );
        session.dispose();

        let session = sdk_session(
            &fixture,
            json!({}),
            None,
            None,
            Some(recorded_tools(&fixture.cwd, &["read"])),
        )
        .await;
        assert_eq!(session.get_active_tool_names(), ["read"]);
        session.dispose();

        let session = sdk_session(
            &fixture,
            json!({}),
            None,
            None,
            Some(recorded_tools(&fixture.cwd, &["read", "task", "task_wait"])),
        )
        .await;
        assert_eq!(
            session.get_active_tool_names(),
            ["read", "task", "task_wait"]
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn work_d1_task_send_rejects_stale_cross_work_and_terminal_handles() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = task_harness(state.path()).await;
        let (handle, release) = start_held_worker(&harness).await;
        let session = &harness.session;
        let mut send = handle.clone();
        send["message"] = json!("Check the fixture again.");
        send["mode"] = json!("steer");
        send["generation"] = json!(2);
        let error = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_stale_generation"),
            "{error}"
        );

        send["generation"] = handle["generation"].clone();
        send["run_id"] = json!("stale-run");
        send["mode"] = json!("follow_up");
        let error = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_stale_or_unknown"),
            "{error}"
        );

        send["run_id"] = handle["run_id"].clone();
        let other = session.create_work("other Work", vec![]).await.unwrap();
        session.set_active_work(Some(other.work_id));
        let error = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_cross_work"),
            "{error}"
        );
        session.set_active_work(None);
        send["work_id"] = json!(other.work_id);
        let error = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_stale_or_unknown"),
            "{error}"
        );
        let store = session.durable_work_store().unwrap();
        let mut reference = other;
        reference.work_id = store.allocate_work_id(&session.session_id()).await.unwrap();
        reference.work_uid = "read-only-reference-fixture".into();
        reference.reference_only = true;
        let reference = store.create_work(reference).await.unwrap();
        send["work_id"] = json!(reference.work_id);
        let error = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_cross_domain"),
            "{error}"
        );
        send["work_id"] = handle["work_id"].clone();

        // 有效活跃句柄可向子代理投递 steer 与 follow_up。
        send["mode"] = json!("steer");
        let steered = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .expect("live task_send steer");
        assert_eq!(steered.details["status"], "steered");
        send["mode"] = json!("follow_up");
        let followed_up = session
            .execute_tool_for_host("task_send", send.clone(), None)
            .await
            .expect("live task_send follow_up");
        assert_eq!(followed_up.details["status"], "followed_up");

        release.notify_one();
        assert_eq!(
            wait_args(session, handle, 10_000, None).await["status"],
            "terminal"
        );
        let error = session
            .execute_tool_for_host("task_send", send, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("task_is_terminal"), "{error}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_d1_task_wait_subscribe_first_distinguishes_terminal_timeout_cancel_without_implicit_interrupt()
 {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = task_harness(state.path()).await;
        let (handle, release) = start_held_worker(&harness).await;
        let session = &harness.session;
        let timed_out = wait_args(session, handle.clone(), 5, None).await;
        assert_eq!(timed_out["status"], "timed_out");

        let cancel = CancellationToken::new();
        let cancel_wait = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        let (cancelled, ()) = tokio::join!(
            wait_args(session, handle.clone(), 10_000, Some(cancel.clone())),
            cancel_wait,
        );
        assert_eq!(cancelled["status"], "cancelled");

        let finish_worker = async {
            tokio::task::yield_now().await;
            release.notify_one();
        };
        let (terminal, ()) = tokio::join!(
            wait_args(session, handle.clone(), 10_000, None),
            finish_worker,
        );
        assert_eq!(terminal["status"], "terminal");
        assert_eq!(terminal["terminalStatus"], "success");
        assert_eq!(wait_args(session, handle, 0, None).await, terminal);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_d1_task_interrupt_propagates_cancel_and_task_resume_validates_new_attempt() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = task_harness(state.path()).await;
        let (handle, _release) = start_held_worker(&harness).await;
        let session = &harness.session;
        let now = now_ms();
        let pending = ApprovalRecord {
            approval_id: "pending-interrupt".to_string(),
            work_uid: None,
            work_id: handle["work_id"].as_i64().unwrap(),
            run_id: handle["run_id"].as_str().unwrap().to_string(),
            tool_call_id: "fixture-call".to_string(),
            tool: "write".to_string(),
            prompt: "Write fixture".to_string(),
            reason: "Test pending approval".to_string(),
            args_digest: String::new(),
            resource_scope: json!({}),
            policy_version: 1,
            profile_hash: None,
            permission_mode: "default".to_string(),
            created_at_ms: now,
            expires_at_ms: now + 60_000,
        };
        session
            .with_session_manager_mut(|manager| {
                manager
                    .append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&pending)))
            })
            .unwrap();

        let interrupted = session
            .execute_tool_for_host("task_interrupt", handle.clone(), None)
            .await
            .unwrap();
        assert_eq!(interrupted.details["status"], "interrupted");
        let terminal = wait_args(session, handle.clone(), 10_000, None).await;
        assert_eq!(terminal["terminalStatus"], "cancelled");
        assert_eq!(
            session.pending_approvals(true).await[0].status,
            ApprovalStatus::Denied
        );
        assert_eq!(
            session
                .execute_tool_for_host("task_interrupt", handle.clone(), None)
                .await
                .unwrap()
                .details,
            terminal
        );
        let mut resume = handle;
        resume["prompt"] = json!("Continue.");
        let error = session
            .execute_tool_for_host("task_resume", resume, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("is not resumable"), "{error}");

        let store = session.durable_work_store().unwrap();
        let parent = session.session_id();
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .unwrap();
        let work_id = store.allocate_work_id(&parent).await.unwrap();
        let run_id = RunId::new("run-interrupted");
        let request = build_work_request(
            &definition,
            &SubagentRuntimeOptions::default(),
            "Interrupted before first provider response",
            harness.temp_dir.path(),
            &WorkOptions {
                work_id: Some(work_id),
                run_id: Some(run_id.clone()),
                recovery: WorkRecovery::Resume,
                ..Default::default()
            },
        );
        let anchor = state.path().join("worker").join("interrupted.jsonl");
        let anchor = anchor.to_str().unwrap();
        store
            .begin(WorkRecord::new(
                request.clone(),
                parent.clone(),
                None,
                None,
                1,
            ))
            .await
            .unwrap();
        store
            .attach_session(&parent, work_id, &run_id, anchor)
            .await
            .unwrap();
        store
            .finish(
                &parent,
                &WorkResult::interrupted(&request, "test crash", Some(anchor.into()), 1, 2),
            )
            .await
            .unwrap();

        harness.set_responses(vec![
            faux_assistant_message("resumed", Default::default()).into(),
        ]);
        let resume =
            json!({"work_id": work_id, "run_id": run_id, "generation": 1, "prompt": "Continue."});
        let result = session
            .execute_tool_for_host("task_resume", resume.clone(), None)
            .await
            .unwrap();
        assert_eq!(result.details["workId"], json!(work_id));
        assert_ne!(result.details["runId"], json!(run_id));
        assert_eq!(result.details["attempt"], 2);
        assert_eq!(result.details["status"], "success");
        let work = store.load_work(&parent, work_id).await.unwrap().unwrap();
        assert_eq!(work.runs.len(), 2);
        assert_eq!(work.tip_run().unwrap().attempts, 2);
        let error = session
            .execute_tool_for_host("task_resume", resume, None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("task_handle_stale_or_unknown"),
            "{error}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_d1_work_event_sink_disconnect_never_alters_durable_ledger() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = task_harness(state.path()).await;
        let session = &harness.session;
        let mut observer = session.subscribe_task_work_events().unwrap();
        let mut control_observer = session.subscribe_task_work_events().unwrap();
        let (handle, release) = start_held_worker(&harness).await;
        let created = event(&mut observer).await;
        assert_eq!(created.event, WorkEventKind::Created);
        assert_eq!(created.seq, 1);
        assert_eq!(json!(created.work_id), handle["work_id"]);
        assert_eq!(json!(created.run_id), handle["run_id"]);
        assert_eq!(event(&mut control_observer).await, created);
        drop(observer);

        release.notify_one();
        for seq in 2..=4 {
            let update = event(&mut control_observer).await;
            assert_eq!(update.seq, seq);
            assert_eq!(update.work_id, created.work_id);
            assert_eq!(update.run_id, created.run_id);
            if seq == 4 {
                assert_eq!(
                    update.event,
                    WorkEventKind::Terminal {
                        status: "success".into()
                    }
                );
            }
        }
        let store = session.durable_work_store().unwrap();
        let work = store
            .load_work(
                &session.session_id(),
                WorkId(handle["work_id"].as_i64().unwrap()),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.runs.len(), 1);
        let record = work.tip_run().unwrap();
        assert_eq!(record.run_id, created.run_id.unwrap());
        assert_eq!(record.terminal_seq(), 1);
        assert_eq!(
            record.terminal_result().unwrap().terminal.status(),
            "success"
        );
        assert!(harness.session_entries().iter().all(|entry| {
            !matches!(entry, kiana_session_core::session_manager::SessionEntry::Custom(custom)
                if custom.custom_type.contains("work_event"))
        }));
        harness.cleanup();
    })
    .await;
}
