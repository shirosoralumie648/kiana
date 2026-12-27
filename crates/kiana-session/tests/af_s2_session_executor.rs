use crate::common;

use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::Command,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use kiana_agent_core::types::StreamFn;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, FauxResponseStep, faux_assistant_message,
    faux_tool_call,
};
use kiana_ai::types::{AssistantMessage, ModelCost, StopReason};
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_resources::system_prompt::PromptMode;
use kiana_session::agent_session::AgentSession;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentStatus, Fleet, FleetAuthority, MessageDeliveryState, MessageDeliveryStatus, MessageKind,
    SessionFleetExecutor, SpawnRequest,
};
use kiana_session::role_charter::RoleCharterAuthority;
use kiana_session::subagent::{IsolationMode, ToolPermissionSet};
use serde_json::json;
use tokio::sync::Notify;

#[tokio::test(flavor = "current_thread")]
async fn native_fleet_enforces_scope_and_inherits_parent_tool_rules() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            initial_active_tool_names: Some(vec!["write".into()]),
            ..Default::default()
        }).await;
        harness.session.set_permission_mode(PermissionMode::Workspace);
        let workspace = harness.temp_dir.path();
        create_repository(workspace);
        let definitions = workspace.join(".kiana/agents");
        fs::create_dir_all(&definitions).unwrap();
        fs::write(definitions.join("writer.md"), "---\nid: writer\npermission_mode: workspace\nisolation: worktree\ntools: [write]\nwrite_scope: [allowed.txt, policy-blocked.txt]\n---\nFollow the edit request.\n").unwrap();
        harness.session.add_permission_rules([PermissionRule::PathPrefix {
            prefix: workspace.join("policy-blocked.txt"),
            actions: None,
            decision: RuleDecision::Deny,
            reason: Some("host policy test".into()),
        }]);
        let mut steps = Vec::new();
        for path in ["outside.txt", "policy-blocked.txt", "allowed.txt"] {
            let call = faux_tool_call("write", serde_json::from_value(json!({"path": path, "content": "approved content"})).unwrap());
            steps.push(common::faux_tool_response(call, StopReason::ToolUse));
        }
        steps.push(common::faux_text_response(r#"{"conclusion":"workspace verified","evidence_refs":[],"version_anchor":null,"unknowns_and_risks":[]}"#));
        harness.set_responses(steps);
        let fleet = Fleet::new(
            RoleRegistry::new(workspace, workspace.join("user-roles"), true),
            workspace,
            FleetAuthority {
                issuer: "test-session".into(),
                model: "inherit".into(),
                thinking: "off".into(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::all(),
                    write_scope: vec!["**".into()],
                    permission_mode: PermissionMode::Workspace,
                    max_turns: Some(8),
                    max_tokens: None,
                    max_budget_usd: None,
                    verification_checks: BTreeSet::new(),
                },
            },
            Rc::new(SessionFleetExecutor::new(harness.session.clone())),
        );
        let worker = fleet.spawn(SpawnRequest::new("writer", "write the permitted file only")).await.unwrap();
        let state = tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(worker)).await.unwrap().unwrap();
        let read = fleet.read(worker).unwrap();
        assert_eq!(state.status, AgentStatus::Completed, "{read:?}");
        assert_eq!(read.receipt.unwrap().conclusion, "workspace verified");
        assert!(state.tokens > 0);
        assert!(!workspace.join("allowed.txt").exists());
        let isolated = state.worktree.unwrap();
        assert!(!isolated.join("outside.txt").exists());
        assert!(!isolated.join("policy-blocked.txt").exists());
        assert_eq!(fs::read_to_string(isolated.join("allowed.txt")).unwrap(), "approved content");
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_11_agent_ultra_keeps_direct_assignment_and_precision_prompt() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            initial_active_tool_names: Some(vec!["read".into(), "write".into()]),
            ..Default::default()
        }).await;
        harness.session.set_permission_mode(PermissionMode::Workspace);
        let workspace = harness.temp_dir.path();
        let target = workspace.join("parser.txt");
        let unrelated = workspace.join("renderer.txt");
        fs::write(&target, "inclusive bound\n").unwrap();
        fs::write(&unrelated, "no change\n").unwrap();
        let definitions = workspace.join(".kiana/agents");
        fs::create_dir_all(&definitions).unwrap();
        fs::write(definitions.join("target-editor.md"), "---\nid: target-editor\npermission_mode: workspace\nisolation: shared\ntools: [read, write]\nwrite_scope: [parser.txt]\n---\nApply the requested fix.\n").unwrap();
        let read = faux_tool_call("read", serde_json::from_value(json!({"path": "parser.txt"})).unwrap());
        let write = faux_tool_call("write", serde_json::from_value(json!({"path": "parser.txt", "content": "exclusive bound\n"})).unwrap());
        let FauxResponseStep::Message(read) = common::faux_tool_response(read, StopReason::ToolUse) else { unreachable!() };
        harness.set_responses(vec![
            FauxResponseStep::message_factory(move |input| {
                let read = read.clone();
                async move {
                    let prompt = get_current_system_prompt(&input.context.as_context().messages);
                    assert!(prompt.contains(PromptMode::AgentPrecision.contract()));
                    assert!(!prompt.contains(PromptMode::WorkMasterPm.contract()));
                    assert!(!prompt.contains(PromptMode::WorkSubPm.contract()));
                    read
                }
            }),
            common::faux_tool_response(write, StopReason::ToolUse),
            common::faux_text_response(r#"{"conclusion":"Corrected the boundary","evidence_refs":[],"version_anchor":null,"unknowns_and_risks":[]}"#),
        ]);
        let fleet = Fleet::new(
            RoleRegistry::new(workspace, workspace.join("user-roles"), true),
            workspace,
            FleetAuthority {
                issuer: "agent".into(),
                model: "inherit".into(),
                thinking: "ultra".into(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::all(),
                    write_scope: vec!["**".into()],
                    permission_mode: PermissionMode::Workspace,
                    max_turns: Some(4),
                    max_tokens: None,
                    max_budget_usd: None,
                    verification_checks: BTreeSet::new(),
                },
            },
            Rc::new(SessionFleetExecutor::new(harness.session.clone())),
        );
        let mut request = SpawnRequest::new("target-editor", "Correct the off-by-one boundary in parser.txt only.");
        request.isolation = Some(IsolationMode::Shared);
        let worker = fleet.spawn(request).await.unwrap();
        let state = tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(worker)).await.unwrap().unwrap();
        assert_eq!(state.status, AgentStatus::Completed, "{:?}", fleet.read(worker));
        assert!(state.worktree.is_none());
        assert_eq!(fleet.list().len(), 1);
        assert_eq!(fs::read_to_string(target).unwrap(), "exclusive bound\n");
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "no change\n");
        harness.cleanup();
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_04_native_work_budget_rejects_an_unaffordable_request_before_provider() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            models: Some(vec![FauxModelDefinition {
                id: "priced-model".into(),
                context_window: Some(128_000),
                max_tokens: Some(8_192),
                cost: Some(ModelCost {
                    input: 5.0,
                    output: 5.0,
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![common::faux_text_response("Provider reached")]);
        let fleet = harness.session.work_fleet(FleetAuthority {
            issuer: "master-pm".into(),
            model: "inherit".into(),
            thinking: "off".into(),
            rules: RoleCharterAuthority {
                tools: ToolPermissionSet::all(),
                write_scope: Vec::new(),
                permission_mode: PermissionMode::ReadOnly,
                max_turns: Some(3),
                max_tokens: None,
                max_budget_usd: Some(5.0),
                verification_checks: BTreeSet::new(),
            },
        });
        let mut request = SpawnRequest::new("scout", "Read the frozen contract.");
        request.overrides.max_budget_usd = Some(0.01);
        let rejected = fleet.spawn(request).await.unwrap();
        let settled =
            tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(rejected))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            settled.status,
            AgentStatus::Failed,
            "{:?}",
            fleet.read(rejected)
        );
        assert_eq!(harness.faux.state().call_count(), 0);

        let admitted = fleet
            .spawn(SpawnRequest::new("scout", "Read the frozen contract."))
            .await
            .unwrap();
        let settled =
            tokio::time::timeout(std::time::Duration::from_secs(10), fleet.wait(admitted))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            settled.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(admitted)
        );
        assert_eq!(harness.faux.state().call_count(), 1);
        harness.cleanup();
    })
    .await;
}

fn message_of(step: FauxResponseStep) -> AssistantMessage {
    let FauxResponseStep::Message(message) = step else {
        unreachable!("expected a fixed faux response");
    };
    message
}

fn faux_error_response(message: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some(message.into()),
            ..Default::default()
        },
    ))
}

fn recording_factory(
    seen: Arc<Mutex<Vec<Vec<String>>>>,
    reply: AssistantMessage,
) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| {
        let reply = reply.clone();
        let seen = seen.clone();
        async move {
            seen.lock()
                .unwrap()
                .push(common::user_texts_in_context(input.context.as_context()));
            reply
        }
    })
}

async fn wait_delivery_state(
    fleet: &Fleet,
    message_id: uuid::Uuid,
    expected: MessageDeliveryState,
) -> MessageDeliveryStatus {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = fleet.message_delivery(message_id).unwrap();
            if status.state == expected {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

fn gated_stream(
    session: &AgentSession,
    started: Arc<Notify>,
    release: Arc<Notify>,
    calls: Arc<AtomicUsize>,
) -> StreamFn {
    let models = session.model_runtime().clone();
    let base: StreamFn = Arc::new(move |model, context, options| {
        let stream = models.stream_simple(
            &model,
            context.as_context(),
            options.unwrap_or_default().into(),
        );
        Box::pin(async move { Ok(stream) })
    });
    Arc::new(move |model, context, options| {
        let base = base.clone();
        let started = started.clone();
        let release = release.clone();
        let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
        Box::pin(async move {
            if first {
                started.notify_one();
                release.notified().await;
            }
            base(model, context, options).await
        })
    })
}

async fn create_fleet_harness() -> common::Harness {
    let harness = common::create_harness(common::HarnessOptions {
        initial_active_tool_names: Some(vec!["read".into()]),
        ..Default::default()
    })
    .await;
    harness
        .session
        .set_permission_mode(PermissionMode::Workspace);
    create_repository(harness.temp_dir.path());
    harness
}

fn write_fleet_role(workspace: &Path, role: &str) {
    let definitions = workspace.join(".kiana/agents");
    fs::create_dir_all(&definitions).unwrap();
    fs::write(
        definitions.join(format!("{role}.md")),
        format!(
            "---\nid: {role}\npermission_mode: workspace\nisolation: shared\ntools: [read]\nwrite_scope: [seed.txt]\n---\nHandle follow-up messages.\n"
        ),
    )
    .unwrap();
}

fn fleet_authority() -> FleetAuthority {
    FleetAuthority {
        issuer: "test-session".into(),
        model: "inherit".into(),
        thinking: "off".into(),
        rules: RoleCharterAuthority {
            tools: ToolPermissionSet::all(),
            write_scope: vec!["**".into()],
            permission_mode: PermissionMode::Workspace,
            max_turns: Some(8),
            max_tokens: None,
            max_budget_usd: None,
            verification_checks: BTreeSet::new(),
        },
    }
}

fn fleet_with_stream(harness: &common::Harness, stream: StreamFn) -> Fleet {
    let workspace = harness.temp_dir.path();
    Fleet::new(
        RoleRegistry::new(workspace, workspace.join("user-roles"), true),
        workspace,
        fleet_authority(),
        Rc::new(SessionFleetExecutor::with_stream(
            harness.session.clone(),
            stream,
        )),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_delivery_tracks_agent_queue_sent_and_reply() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let stream = gated_stream(
            &harness.session,
            started.clone(),
            release.clone(),
            calls.clone(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![
            common::faux_text_response("first answer"),
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("second answer")),
            ),
        ]);
        let fleet = fleet_with_stream(&harness, stream);
        let agent = fleet
            .spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let queued = fleet
            .send_tracked(None, agent, "follow-up please", Vec::new())
            .unwrap();
        assert_eq!(queued.state, MessageDeliveryState::Queued);
        assert!(queued.queued_at_ms.is_some());
        let agent_queued =
            wait_delivery_state(&fleet, queued.message_id, MessageDeliveryState::AgentQueued).await;
        assert!(agent_queued.agent_queued_at_ms.is_some());
        assert!(agent_queued.sent_at_ms.is_none());
        let waiting = fleet.message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 1);
        assert_eq!(waiting.queued, 0);
        assert_eq!(waiting.agent_queued, 1);
        assert_eq!(waiting.oldest_queued_at_ms, queued.queued_at_ms);
        assert!(waiting.oldest_waiting_ms.is_some());
        assert_eq!(harness.faux.state().call_count(), 0);
        let before = calls.load(Ordering::SeqCst);
        assert_eq!(
            fleet.message_delivery(queued.message_id).unwrap().state,
            MessageDeliveryState::AgentQueued
        );
        assert_eq!(fleet.message_waiting(agent).unwrap().waiting, 1);
        assert_eq!(calls.load(Ordering::SeqCst), before);
        assert_eq!(harness.faux.state().call_count(), 0);
        release.notify_one();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(agent)
        );
        let final_status = fleet.message_delivery(queued.message_id).unwrap();
        assert_eq!(final_status.state, MessageDeliveryState::SentWithRequest);
        assert!(final_status.queued_at_ms.is_some());
        assert!(final_status.agent_queued_at_ms.is_some());
        assert!(final_status.sent_at_ms.is_some());
        assert_eq!(final_status.request_turn, Some(2));
        let reply = final_status
            .reply
            .expect("assistant reply linked to the message");
        assert_eq!(reply.turn, 2);
        assert_eq!(reply.excerpt, "second answer");
        assert!(reply.replied_at_ms > 0);
        let waiting = fleet.message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 0);
        assert!(waiting.oldest_waiting_ms.is_none());
        let texts = seen.lock().unwrap().clone();
        assert_eq!(texts.len(), 1);
        assert!(
            texts[0]
                .iter()
                .any(|text| text.contains("follow-up please"))
        );
        assert_eq!(harness.faux.state().call_count(), 2);
        harness.cleanup();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_steer_delivered_before_ordinary_follow_up() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let stream = gated_stream(
            &harness.session,
            started.clone(),
            release.clone(),
            calls.clone(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![
            common::faux_text_response("first answer"),
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("steer acknowledged")),
            ),
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("follow-up handled")),
            ),
        ]);
        let fleet = fleet_with_stream(&harness, stream);
        let agent = fleet
            .spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let ordinary = fleet
            .send_tracked(None, agent, "ordinary follow-up", Vec::new())
            .unwrap();
        let steer = fleet
            .steer_tracked(None, agent, "steer now", Vec::new())
            .unwrap();
        wait_delivery_state(
            &fleet,
            ordinary.message_id,
            MessageDeliveryState::AgentQueued,
        )
        .await;
        wait_delivery_state(&fleet, steer.message_id, MessageDeliveryState::AgentQueued).await;
        let waiting = fleet.message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 2);
        assert_eq!(waiting.queued, 0);
        assert_eq!(waiting.agent_queued, 2);
        assert_eq!(
            waiting.oldest_queued_at_ms,
            Some(
                ordinary
                    .queued_at_ms
                    .unwrap()
                    .min(steer.queued_at_ms.unwrap())
            )
        );
        assert!(waiting.oldest_waiting_ms.is_some());
        release.notify_one();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(agent)
        );
        let texts = seen.lock().unwrap().clone();
        assert_eq!(texts.len(), 2);
        assert!(texts[0].iter().any(|text| text.contains("steer now")));
        assert!(
            !texts[0]
                .iter()
                .any(|text| text.contains("ordinary follow-up"))
        );
        let steer_position = texts[1]
            .iter()
            .position(|text| text.contains("steer now"))
            .expect("steer message in the third request");
        let ordinary_position = texts[1]
            .iter()
            .position(|text| text.contains("ordinary follow-up"))
            .expect("ordinary message in the third request");
        assert!(steer_position < ordinary_position);
        let steer_status = fleet.message_delivery(steer.message_id).unwrap();
        assert_eq!(steer_status.state, MessageDeliveryState::SentWithRequest);
        assert_eq!(steer_status.request_turn, Some(2));
        let steer_reply = steer_status.reply.expect("steer reply");
        assert_eq!(steer_reply.turn, 2);
        assert_eq!(steer_reply.excerpt, "steer acknowledged");
        let ordinary_status = fleet.message_delivery(ordinary.message_id).unwrap();
        assert_eq!(ordinary_status.state, MessageDeliveryState::SentWithRequest);
        assert_eq!(ordinary_status.request_turn, Some(3));
        let ordinary_reply = ordinary_status.reply.expect("ordinary reply");
        assert_eq!(ordinary_reply.turn, 3);
        assert_eq!(ordinary_reply.excerpt, "follow-up handled");
        assert_eq!(fleet.message_waiting(agent).unwrap().waiting, 0);
        assert_eq!(harness.faux.state().call_count(), 3);
        harness.cleanup();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_delivery_marks_connection_interrupted_after_request_sent() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let stream = gated_stream(
            &harness.session,
            started.clone(),
            release.clone(),
            calls.clone(),
        );
        harness.set_responses(vec![
            common::faux_text_response("first answer"),
            faux_error_response("connection dropped"),
        ]);
        let fleet = fleet_with_stream(&harness, stream);
        let agent = fleet
            .spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let queued = fleet
            .send_tracked(None, agent, "follow-up after error", Vec::new())
            .unwrap();
        wait_delivery_state(&fleet, queued.message_id, MessageDeliveryState::AgentQueued).await;
        release.notify_one();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.status, AgentStatus::Failed, "{:?}", fleet.read(agent));
        let interrupted = wait_delivery_state(
            &fleet,
            queued.message_id,
            MessageDeliveryState::ConnectionInterrupted,
        )
        .await;
        assert!(interrupted.agent_queued_at_ms.is_some());
        assert!(interrupted.sent_at_ms.is_some());
        assert_eq!(interrupted.request_turn, Some(2));
        assert!(interrupted.reply.is_none());
        assert_eq!(fleet.message_waiting(agent).unwrap().waiting, 0);
        assert_eq!(harness.faux.state().call_count(), 2);
        harness.cleanup();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_delivery_marks_agent_ended_when_agent_exits_before_request() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let stream = gated_stream(
            &harness.session,
            started.clone(),
            release.clone(),
            calls.clone(),
        );
        harness.set_responses(vec![faux_error_response("connection dropped")]);
        let fleet = fleet_with_stream(&harness, stream);
        let agent = fleet
            .spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let queued = fleet
            .send_tracked(None, agent, "never sent", Vec::new())
            .unwrap();
        wait_delivery_state(&fleet, queued.message_id, MessageDeliveryState::AgentQueued).await;
        release.notify_one();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.status, AgentStatus::Failed, "{:?}", fleet.read(agent));
        let ended =
            wait_delivery_state(&fleet, queued.message_id, MessageDeliveryState::AgentEnded).await;
        assert!(ended.queued_at_ms.is_some());
        assert!(ended.agent_queued_at_ms.is_some());
        assert!(ended.sent_at_ms.is_none());
        assert!(ended.request_turn.is_none());
        assert!(ended.reply.is_none());
        assert_eq!(fleet.message_waiting(agent).unwrap().waiting, 0);
        assert_eq!(harness.faux.state().call_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_pause_reclaims_agent_queued_messages_in_order_and_resumes_once() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let stream = gated_stream(
            &harness.session,
            started.clone(),
            release.clone(),
            calls.clone(),
        );
        let fleet = fleet_with_stream(&harness, stream);
        let agent = fleet
            .spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let alpha = fleet
            .send_tracked(None, agent, "alpha follow-up", Vec::new())
            .unwrap();
        let beta = fleet
            .send_tracked(None, agent, "beta follow-up", Vec::new())
            .unwrap();
        wait_delivery_state(&fleet, alpha.message_id, MessageDeliveryState::AgentQueued).await;
        wait_delivery_state(&fleet, beta.message_id, MessageDeliveryState::AgentQueued).await;
        tokio::time::timeout(Duration::from_secs(10), fleet.pause(agent))
            .await
            .unwrap()
            .unwrap();
        let alpha_queued =
            wait_delivery_state(&fleet, alpha.message_id, MessageDeliveryState::Queued).await;
        let beta_queued =
            wait_delivery_state(&fleet, beta.message_id, MessageDeliveryState::Queued).await;
        assert!(alpha_queued.agent_queued_at_ms.is_none());
        assert!(beta_queued.agent_queued_at_ms.is_none());
        assert!(alpha_queued.queued_at_ms.is_some());
        assert!(beta_queued.queued_at_ms.is_some());
        let waiting = fleet.message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 2);
        assert_eq!(waiting.queued, 2);
        assert_eq!(waiting.agent_queued, 0);
        assert_eq!(
            waiting.oldest_queued_at_ms,
            Some(alpha.queued_at_ms.unwrap().min(beta.queued_at_ms.unwrap()))
        );
        assert!(waiting.oldest_waiting_ms.is_some());
        let seen = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(vec![
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("resumed")),
            ),
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("alpha reply")),
            ),
            recording_factory(
                seen.clone(),
                message_of(common::faux_text_response("beta reply")),
            ),
        ]);
        fleet.resume(agent).unwrap();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(agent)
        );
        assert_eq!(harness.faux.state().call_count(), 3);
        let texts = seen.lock().unwrap().clone();
        assert_eq!(texts.len(), 3);
        assert!(!texts[0].iter().any(|text| text.contains("alpha follow-up")));
        assert!(!texts[0].iter().any(|text| text.contains("beta follow-up")));
        assert!(texts[1].iter().any(|text| text.contains("alpha follow-up")));
        assert!(!texts[1].iter().any(|text| text.contains("beta follow-up")));
        let alpha_position = texts[2]
            .iter()
            .position(|text| text.contains("alpha follow-up"))
            .expect("alpha message in the third resumed request");
        let beta_position = texts[2]
            .iter()
            .position(|text| text.contains("beta follow-up"))
            .expect("beta message in the third resumed request");
        assert!(alpha_position < beta_position);
        let alpha_status = fleet.message_delivery(alpha.message_id).unwrap();
        assert_eq!(alpha_status.state, MessageDeliveryState::SentWithRequest);
        assert_eq!(alpha_status.request_turn, Some(3));
        assert!(alpha_status.queued_at_ms.is_some());
        assert!(alpha_status.agent_queued_at_ms.is_some());
        assert!(alpha_status.sent_at_ms.is_some());
        let alpha_reply = alpha_status.reply.expect("alpha reply");
        assert_eq!(alpha_reply.turn, 3);
        assert_eq!(alpha_reply.excerpt, "alpha reply");
        let beta_status = fleet.message_delivery(beta.message_id).unwrap();
        assert_eq!(beta_status.state, MessageDeliveryState::SentWithRequest);
        assert_eq!(beta_status.request_turn, Some(4));
        assert!(beta_status.queued_at_ms.is_some());
        assert!(beta_status.agent_queued_at_ms.is_some());
        assert!(beta_status.sent_at_ms.is_some());
        let beta_reply = beta_status.reply.expect("beta reply");
        assert_eq!(beta_reply.turn, 4);
        assert_eq!(beta_reply.excerpt, "beta reply");
        assert_eq!(fleet.message_waiting(agent).unwrap().waiting, 0);
        let ids = fleet
            .message_deliveries(Some(agent))
            .into_iter()
            .map(|status| status.message_id)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![alpha.message_id, beta.message_id]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn work_engine_exposes_fleet_delivery_status_and_waiting() {
    common::run(async {
        let harness = create_fleet_harness().await;
        let workspace = harness.temp_dir.path();
        write_fleet_role(workspace, "helper");
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let started_gate = started.clone();
        let release_gate = release.clone();
        harness.set_responses(vec![
            FauxResponseStep::message_factory(move |_input| {
                let started = started_gate.clone();
                let release = release_gate.clone();
                async move {
                    started.notify_one();
                    release.notified().await;
                    message_of(common::faux_text_response("first answer"))
                }
            }),
            common::faux_text_response("second answer"),
        ]);
        let engine = harness.session.work_engine();
        let fleet = engine.fleet().unwrap();
        let agent = engine
            .fleet_spawn(SpawnRequest::new("helper", "initial task"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
        let queued = engine
            .fleet_send_tracked(
                None,
                agent,
                MessageKind::Send,
                "follow-up please",
                Vec::new(),
            )
            .unwrap();
        assert_eq!(queued.state, MessageDeliveryState::Queued);
        let agent_queued =
            wait_delivery_state(&fleet, queued.message_id, MessageDeliveryState::AgentQueued).await;
        assert!(agent_queued.agent_queued_at_ms.is_some());
        let status = engine.fleet_message_status(queued.message_id).unwrap();
        assert_eq!(status.state, MessageDeliveryState::AgentQueued);
        let waiting = engine.fleet_message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 1);
        assert_eq!(waiting.queued, 0);
        assert_eq!(waiting.agent_queued, 1);
        assert_eq!(waiting.oldest_queued_at_ms, queued.queued_at_ms);
        assert!(waiting.oldest_waiting_ms.is_some());
        // 第一次请求正卡在模型那边，查询状态没有多发请求。
        assert_eq!(harness.faux.state().call_count(), 1);
        release.notify_one();
        let state = tokio::time::timeout(Duration::from_secs(10), fleet.wait(agent))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state.status,
            AgentStatus::Completed,
            "{:?}",
            fleet.read(agent)
        );
        let final_status = engine.fleet_message_status(queued.message_id).unwrap();
        assert_eq!(final_status.state, MessageDeliveryState::SentWithRequest);
        assert_eq!(final_status.request_turn, Some(2));
        assert_eq!(final_status.reply.expect("reply").excerpt, "second answer");
        let waiting = engine.fleet_message_waiting(agent).unwrap();
        assert_eq!(waiting.waiting, 0);
        assert!(waiting.oldest_waiting_ms.is_none());
        assert_eq!(harness.faux.state().call_count(), 2);
        harness.cleanup();
    })
    .await;
}

fn create_repository(path: &Path) {
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=AF-S2 fixture",
                "-c",
                "user.email=fixture@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet"]);
    fs::write(path.join("seed.txt"), "fleet fixture").unwrap();
    git(&["add", "seed.txt"]);
    git(&["commit", "--quiet", "-m", "test fixture"]);
}
