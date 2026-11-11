//! P2：WorkFocusRequired、显式 LegacyChat 与 provider dispatch attestation。
//!
//! 全部用例断言“失败时零 provider 请求”，且不依赖 `--permission-mode bypass`。

mod common;

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::FauxResponseStep;
use kiana_ai::types::{Context as LlmContext, TranscriptContext};
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::execute_headless;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkMode, WorkRecord,
    WorkRecovery, WorkRequest, WorkStore,
};
use kiana_session::work_context::ScopeStatus;
use serde_json::json;

fn work_continuity(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        text,
        Default::default(),
    ))
}

fn request(work_id: i64, prompt: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: kiana_session::subagent::WorkId(work_id),
        run_id: RunId::new(format!("run-{work_id}")),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: prompt.to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: Vec::new(),
        workdir: None,
        isolation: None,
        depth: 1,
        max_turns: None,
        token_budget: None,
        timeout_seconds: None,
        max_calls: None,
        read_only: false,
        resumable: false,
        profile_hash: None,
    }
}

#[tokio::test]
async fn work_focus_required_fails_with_zero_provider_requests() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work(
                "ship the release",
                vec!["tests_passed:cargo test".to_string()],
            )
            .await
            .expect("create work");
        harness.set_responses(vec![text_message("must not run")]);

        let error = harness
            .session
            .prompt("continue".to_string(), PromptOptions::default())
            .await
            .expect_err("WorkFocusRequired");
        assert!(
            error.to_string().contains("WorkFocusRequired"),
            "unexpected error: {error}"
        );
        assert_eq!(
            harness.faux.state().call_count(),
            0,
            "scope failure must not reach the provider"
        );
        assert_eq!(
            harness.faux.get_pending_response_count(),
            1,
            "the scripted response must stay unconsumed"
        );
        assert_eq!(work.work_id.0, 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn explicit_focus_applies_and_scopes_the_request() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work = harness
            .session
            .create_work("ship the release", Vec::new())
            .await
            .expect("create work");
        harness.session.set_active_work(Some(work.work_id));
        harness.set_responses(vec![text_message("focused ok")]);
        harness
            .session
            .prompt("continue".to_string(), PromptOptions::default())
            .await
            .expect("focused prompt");
        assert_eq!(harness.faux.state().call_count(), 1);
        let revision = harness.session.last_context_revision().expect("revision");
        assert_eq!(revision.status, ScopeStatus::Applied);
        assert_eq!(revision.work_uid.as_deref(), Some(work.work_uid.as_str()));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn legacy_opt_in_bypasses_focus_and_new_work_closes_it() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        harness
            .session
            .create_work("first work", Vec::new())
            .await
            .expect("first work");
        let err = harness
            .session
            .prompt("blocked".to_string(), PromptOptions::default())
            .await
            .expect_err("focus required");
        assert!(err.to_string().contains("WorkFocusRequired"), "{err}");

        let legacy = execute_headless(&harness.session, "/work legacy on")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(legacy.contains("legacy chat enabled"), "{legacy}");
        harness.set_responses(vec![text_message("legacy ok")]);
        harness
            .session
            .prompt("legacy chat".to_string(), PromptOptions::default())
            .await
            .expect("legacy prompt");
        let revision = harness.session.last_context_revision().expect("revision");
        assert_eq!(revision.status, ScopeStatus::LegacyChat);

        // 新建 Work 必须自动关闭 legacy，下一轮重新要求焦点。
        harness
            .session
            .create_work("second work", Vec::new())
            .await
            .expect("second work");
        let err = harness
            .session
            .prompt("blocked again".to_string(), PromptOptions::default())
            .await
            .expect_err("legacy must be closed by the new work");
        assert!(err.to_string().contains("WorkFocusRequired"), "{err}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn delegated_work_does_not_require_focus() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let store = harness.session.durable_work_store().expect("store");
        store
            .begin(WorkRecord::new(
                request(7, "delegated work"),
                harness.session.session_id(),
                None,
                None,
                1,
            ))
            .await
            .expect("delegate begin");
        harness.set_responses(vec![text_message("chat ok")]);
        harness
            .session
            .prompt("plain chat".to_string(), PromptOptions::default())
            .await
            .expect("delegate-created works are not focus triggers");
        assert_eq!(harness.faux.state().call_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn direct_dispatch_without_attestation_is_rejected() {
    run(async {
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".to_string(),
                context_window: Some(100_000),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            with_configured_auth: Some(true),
            ..Default::default()
        })
        .await;
        let model = harness.get_model(None).expect("model");
        let context = TranscriptContext::from_normalized(LlmContext {
            system_prompt: None,
            messages: Vec::new(),
            tools: None,
        });
        let error = match harness.agent.stream_function()(model, context, None).await {
            Ok(_) => panic!("missing attestation must fail"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("ContextAttestationMissing"),
            "unexpected error: {error}"
        );
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn mutating_transform_fails_closed_with_zero_requests() {
    run(async {
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".to_string(),
                context_window: Some(100_000),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            with_configured_auth: Some(true),
            ..Default::default()
        })
        .await;
        // 替换会话的 transform 链：在 prepare 的 fallback 摘要之后追加一条消息。
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(
                |mut messages: Vec<AgentMessage>, _signal| {
                    Box::pin(async move {
                        messages.push(AgentMessage::Standard(kiana_ai::types::Message::User(
                            kiana_ai::types::UserMessage {
                                role: kiana_ai::types::UserRole::User,
                                content: kiana_ai::types::UserContent::Text(
                                    "tampered-message".to_string(),
                                ),
                                timestamp: 1,
                            },
                        )));
                        messages
                    })
                },
            )));
        harness.set_responses(vec![text_message("must not run")]);
        let _ = harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await;
        let error = harness
            .session
            .last_context_error()
            .expect("typed context error");
        assert_eq!(error.name(), "ContextAttestationMismatch", "{error}");
        assert_eq!(
            harness.faux.state().call_count(),
            0,
            "tampered context must not reach the provider"
        );
        assert_eq!(harness.faux.get_pending_response_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn approval_of_degraded_scope_is_explicit() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        // 焦点指向一个不在账本里的 Work：默认 fail-closed。
        harness
            .session
            .set_active_work(Some(kiana_session::subagent::WorkId(99)));
        harness.set_responses(vec![text_message("must not run")]);
        let error = harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect_err("missing header");
        assert!(
            error.to_string().contains("ContextScopeUnavailable"),
            "{error}"
        );
        assert_eq!(harness.faux.state().call_count(), 0);

        harness.session.set_allow_degraded_scope(true);
        harness.set_responses(vec![text_message("degraded ok")]);
        harness
            .session
            .prompt("hello again".to_string(), PromptOptions::default())
            .await
            .expect("explicitly degraded");
        let revision = harness.session.last_context_revision().expect("revision");
        assert_eq!(revision.status, ScopeStatus::Degraded);
        assert!(revision.degraded_reason.is_some());
        assert_eq!(harness.faux.state().call_count(), 1);
        harness.cleanup();
    })
    .await;
}
