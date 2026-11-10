//! W-02：active Work 的请求级上下文作用域与 `ContextRevision`。
//!
//! 场景（CTX-02 A→B→A）：
//! 1. 公共基线消息；
//! 2. 选择 Work A，写下 A 专属 canary；
//! 3. 切到 Work B，写下 B 专属 secret；
//! 4. 切回 Work A 提问。
//!
//! 断言：A 的请求只包含 A 的 canary、不包含 B 的 secret；持久化时间线（agent
//! history）不被删改；`ContextRevision` 记录本次过滤与其来源条目。

mod common;

use common::*;
use kiana_ai::providers::faux::FauxResponseStep;
use kiana_session::acceptance::{AcceptanceReport, AcceptanceStatus};
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptance, WorkAcceptancePolicy, WorkApproval, WorkId,
    WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkStore,
};
use kiana_session::work_context::ContextRevision;

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        text,
        Default::default(),
    ))
}

fn captured_text(messages: &[kiana_agent_core::types::AgentMessage]) -> String {
    serde_json::to_string(messages).expect("messages")
}

#[tokio::test]
async fn active_work_scopes_history_without_touching_the_timeline() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;

        // 捕获真正进入 provider 请求的副本（transformContext 在 prepareRequest 之后）。
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&captured);
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let sink = std::sync::Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(messages.clone());
                    messages
                })
            })));

        harness.set_responses(vec![
            text_message("baseline noted"),
            text_message("alpha noted"),
            text_message("bravo noted"),
            text_message("your alpha token is alpha-token-123"),
        ]);

        // 公共基线（第一个 focus 标记之前，始终保留）。
        harness
            .session
            .prompt(
                "shared baseline canary base-token-000".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("baseline prompt");

        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                "A-specific fact: alpha-token-123".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("work A prompt");

        harness.session.set_active_work(Some(WorkId(2)));
        harness
            .session
            .prompt(
                "B-only secret: bravo-secret-456".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("work B prompt");

        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt("what is my A token?".to_string(), PromptOptions::default())
            .await
            .expect("return to A prompt");

        // 第 4 次请求 = 切回 A 后的提问。
        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(requests.len(), 4, "each prompt sends one request");
        let a_request = captured_text(&requests[3]);
        assert!(
            a_request.contains("alpha-token-123"),
            "A's own fact must stay in A's request: {a_request}"
        );
        assert!(
            !a_request.contains("bravo-secret-456"),
            "B-only secret must not leak into A's request: {a_request}"
        );
        // 公共基线仍然保留。
        assert!(a_request.contains("base-token-000"), "{a_request}");
        let last_messages = requests[3].clone();
        drop(requests);

        // 时间线不被删改：agent history 仍包含 B 的消息。
        let history = captured_text(&harness.agent.messages());
        assert!(
            history.contains("bravo-secret-456"),
            "the immutable timeline must keep B's message"
        );

        // ContextRevision 与实际过滤一致。
        let revision: ContextRevision = harness
            .session
            .last_context_revision()
            .expect("revision must be recorded for the last request");
        assert_eq!(revision.work_ids, vec!["1".to_string()]);
        assert!(revision.focus_applied);
        assert!(
            revision.excluded_entries >= 2,
            "B's user+assistant entries must be excluded: {}",
            revision.excluded_entries
        );
        assert!(!revision.source_entry_ids.is_empty());
        assert_eq!(revision.final_request_digest.len(), 64);
        // revision 必须对应真正进入 provider 的请求副本（transform 为恒等时）。
        let tool_names: Vec<String> = harness
            .agent
            .tools()
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert_eq!(
            revision.final_request_digest,
            kiana_session::work_context::request_digest(&last_messages, &tool_names),
            "ContextRevision digest must match the outgoing request copy"
        );

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn no_active_work_keeps_the_full_projection() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&captured);
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let sink = std::sync::Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(messages.clone());
                    messages
                })
            })));
        harness.set_responses(vec![text_message("one"), text_message("two")]);
        harness
            .session
            .prompt(
                "first canary first-token".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("first prompt");
        harness
            .session
            .prompt(
                "second canary second-token".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("second prompt");

        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let second = captured_text(&requests[1]);
        assert!(second.contains("first-token"), "{second}");
        assert!(second.contains("second-token"), "{second}");
        drop(requests);

        let revision = harness.session.last_context_revision().expect("revision");
        assert!(revision.work_ids.is_empty());
        assert!(!revision.focus_applied);
        assert_eq!(revision.excluded_entries, 0);
        harness.cleanup();
    })
    .await;
}

fn work_continuity(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn work_request(work_id: i64, run_id: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: WorkId(work_id),
        run_id: RunId::new(run_id),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "ship the release".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: vec!["tests_passed:cargo test".to_string()],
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
async fn active_work_context_injects_the_persisted_state() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        let store = harness.session.durable_work_store().expect("work store");
        let request = work_request(5, "run-5");
        store
            .begin(WorkRecord::new(
                request.clone(),
                session_id.clone(),
                None,
                None,
                1,
            ))
            .await
            .expect("begin");
        let mut result = WorkResult::failure(&request, "tests failed", 1000, 2000);
        result.acceptance = Some(WorkAcceptance {
            policy: WorkAcceptancePolicy::ReportOnly,
            report: AcceptanceReport {
                leaves: Vec::new(),
                status: AcceptanceStatus::Failed,
                unchecked: Vec::new(),
                workdir: String::new(),
            },
        });
        store.finish(&session_id, &result).await.expect("finish");

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&captured);
        harness
            .agent
            .set_transform_context(Some(std::sync::Arc::new(move |messages, _signal| {
                let sink = std::sync::Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(messages.clone());
                    messages
                })
            })));

        harness.session.set_active_work(Some(WorkId(5)));
        harness.set_responses(vec![text_message("ok")]);
        harness
            .session
            .prompt("what is the status?".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let text = captured_text(&requests[0]);
        assert!(text.contains("<work-context"), "{text}");
        assert!(text.contains("workId=\\\"5\\\""), "{text}");
        assert!(text.contains("objective: ship the release"), "{text}");
        assert!(text.contains("acceptanceStatus: failed"), "{text}");
        assert!(text.contains("terminalError: tests failed"), "{text}");
        drop(requests);

        harness.cleanup();
    })
    .await;
}
