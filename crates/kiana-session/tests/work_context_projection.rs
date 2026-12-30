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

use crate::common;
use crate::large_stack;

use common::*;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_session::acceptance::{AcceptanceReport, AcceptanceStatus};
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptance, WorkAcceptancePolicy, WorkApproval, WorkId,
    WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkStore,
};
use kiana_session::work_context::ContextRevision;
use kiana_session_core::session_manager::SessionEntry;

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        text,
        Default::default(),
    ))
}

fn captured_text(messages: &[kiana_agent_core::types::AgentMessage]) -> String {
    common::json_text(messages).expect("messages")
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

        harness.session.set_active_work(None);
        harness
            .session
            .send_custom_message(serde_json::from_value(serde_json::json!({"role":"custom","customType":"test","content":"unfocused-private-token","display":true})).unwrap(), Some(false), None)
            .await
            .unwrap();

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
        assert!(!a_request.contains("unfocused-private-token"));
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
        let llm = (harness.agent.convert_to_llm())(last_messages.clone());
        assert_eq!(
            revision.final_request_digest,
            kiana_session::work_context::wire_digest(&llm),
            "ContextRevision digest must match the outgoing wire payload"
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

#[tokio::test]
async fn cached_wire_digest_matches_full_digest_across_scoped_turns() {
    run(async {
        let telemetry = std::sync::Arc::new(kiana_agent_core::SessionTelemetry::new());
        let harness = create_harness(HarnessOptions {
            telemetry: Some(std::sync::Arc::clone(&telemetry)),
            ..Default::default()
        })
        .await;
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
            text_message("baseline"),
            text_message("alpha"),
            text_message("bravo"),
            text_message("alpha again"),
        ]);
        harness
            .session
            .prompt("shared baseline".to_string(), PromptOptions::default())
            .await
            .expect("baseline prompt");
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt("alpha fact".to_string(), PromptOptions::default())
            .await
            .expect("alpha prompt");
        harness.session.set_active_work(Some(WorkId(2)));
        harness
            .session
            .prompt("bravo fact".to_string(), PromptOptions::default())
            .await
            .expect("bravo prompt");
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt("alpha question".to_string(), PromptOptions::default())
            .await
            .expect("alpha again prompt");

        let convert = harness.agent.convert_to_llm();
        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(requests.len(), 4);
        for (turn, messages) in requests.iter().enumerate() {
            let llm = convert(messages.clone());
            let full = kiana_session::work_context::wire_digest(&llm);
            let cached = telemetry.wire_digest_cached(&llm);
            assert_eq!(
                cached, full,
                "incremental digest diverged from full serialization on turn {turn}"
            );
        }
        drop(requests);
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

#[test]
fn overflow_compaction_keeps_the_work_scope_and_revision_honest() {
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".to_string(),
                // The fixture has no tools; retain the 4096-token answer reserve (#433).
                context_window: Some(9_600),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(serde_json::json!({
                "compaction": { "enabled": true, "keepRecentTokens": 1, "reserveTokens": 0 }
            }))),
            with_configured_auth: Some(true),
            // Tool definitions are unrelated to Work checkpoint isolation and would
            // consume the entire request budget before either small turn is sent.
            initial_active_tool_names: Some(Vec::new()),
            ..Default::default()
        })
        .await;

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

        // 摘要请求与普通请求共用 faux 队列；摘要固定包含 A canary，绝不包含 B secret。
        let dispatch = FauxResponseStep::message_factory(|input| async move {
            let text = common::json_text(&input.context).unwrap_or_default();
            if text.to_ascii_lowercase().contains("summary") {
                faux_assistant_message("summary: alpha-token-123", Default::default())
            } else {
                faux_assistant_message("ok", Default::default())
            }
        });
        harness.set_responses(vec![
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch.clone(),
            dispatch,
        ]);

        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                "A-specific fact: alpha-token-123".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("A prompt");
        harness.session.set_active_work(Some(WorkId(2)));
        harness
            .session
            .prompt(
                "B-only secret: bravo-secret-456".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("B prompt");
        assert_eq!(
            harness.get_pending_response_count(),
            6,
            "Both small Work turns must reach the provider. Context errors: {:?}",
            harness
                .session
                .messages()
                .iter()
                .filter_map(|m| m.as_assistant().and_then(|a| a.error_message.as_deref()))
                .collect::<Vec<_>>()
        );
        harness.session.set_active_work(Some(WorkId(1)));
        // 超过模型窗口，触发 ensure_request_fits_context 的 overflow 压缩。
        harness
            .session
            .prompt(
                format!("{}current-token-999", "filler ".repeat(4000)),
                PromptOptions::default(),
            )
            .await
            .expect("overflow prompt");

        let checkpoint = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(kiana_session::work_context::work_checkpoint)
            .find(|checkpoint| checkpoint.work_id == "1")
            .expect("the overflow path must have written a Work checkpoint");
        assert!(
            checkpoint.summary.contains("alpha-token-123"),
            "checkpoint summary: {}",
            checkpoint.summary
        );
        assert!(
            !checkpoint.covered_entry_ids.is_empty(),
            "checkpoint must cover the summarized entries"
        );
        assert!(
            !harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .any(|entry| matches!(entry, SessionEntry::Compaction(_))),
            "Work-scoped compaction must not write a global compaction entry"
        );
        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let last = captured_text(requests.last().expect("request"));
        assert!(last.contains("current-token-999"), "{last}");
        assert!(
            last.contains("alpha-token-123"),
            "A fact must survive: {last}"
        );
        assert!(
            !last.contains("bravo-secret-456"),
            "B content must not leak after overflow compaction: {last}"
        );

        let revision = harness
            .session
            .last_context_revision()
            .expect("revision after overflow");
        assert!(revision.focus_applied, "{revision:?}");
        assert!(
            harness.get_pending_response_count() < 6,
            "overflow 后的压缩摘要必须真正派发到 faux provider；最终的大请求仍受模型窗口限制"
        );
        let llm = (harness.agent.convert_to_llm())(requests.last().expect("request").clone());
        assert_eq!(
            revision.final_request_digest,
            kiana_session::work_context::wire_digest(&llm),
            "revision must describe the actual post-compaction wire payload"
        );

        harness.cleanup();
    });
}

#[tokio::test]
async fn work_focus_isolates_system_messages_and_prompt_deltas_across_works_and_agents() {
    use kiana_ai::types::{Message, SystemContent, SystemMessage, SystemRole};
    use kiana_ai::utils::transcript::get_current_system_message;
    use kiana_resources::system_prompt::PromptMode;
    use kiana_session_core::messages::convert_to_llm;

    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;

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

        let session = &harness.session;
        let engine = session.work_engine();
        let work_a = engine
            .create("Work A objective", vec!["check A".into()])
            .await
            .expect("create work A");
        let work_b = engine
            .create("Work B objective", vec!["check B".into()])
            .await
            .expect("create work B");

        // Verify set_active_work(Some(...)) aligns with WorkEngine::focus metadata
        // (writes engineFocus + workUid and overrides prior legacy=true).
        session.set_work_legacy(true);
        assert_eq!(session.prompt_mode(), PromptMode::AgentPrecision);
        session.set_active_work(Some(work_a.work_id));
        assert_eq!(session.prompt_mode(), PromptMode::WorkMasterPm);
        assert_eq!(
            engine
                .active_work_uid()
                .await
                .expect("active uid")
                .as_ref()
                .map(|uid| uid.as_str()),
            Some(work_a.work_uid.as_str())
        );

        harness.set_responses(vec![
            text_message("A1 ok"),
            text_message("B1 ok"),
            text_message("Agents ok"),
            text_message("A2 ok"),
        ]);

        // Turn 1: Work A prompt + inject a Work-A-owned SystemMessage canary.
        session
            .prompt("work-a-turn-1".into(), PromptOptions::default())
            .await
            .expect("work A turn 1");
        session.with_session_manager_mut(|manager| {
            manager
                .append_message(kiana_agent_core::types::AgentMessage::Standard(
                    Message::System(SystemMessage {
                        role: SystemRole::System,
                        content: SystemContent::Text("WORK_A_ONLY_SYSTEM_CANARY".into()),
                        sections: None,
                        tools_added: None,
                        tools_removed: None,
                        timestamp: 100,
                    }),
                ))
                .expect("append Work A system canary");
        });

        // Turn 2: Switch to Work B -> must NOT see Work A's SystemMessage canary,
        // and must still compile its own WorkMasterPm prompt cleanly.
        engine.focus(work_b.work_id).await.expect("focus B");
        assert_eq!(session.prompt_mode(), PromptMode::WorkMasterPm);
        session
            .prompt("work-b-turn-1".into(), PromptOptions::default())
            .await
            .expect("work B turn 1");
        session.with_session_manager_mut(|manager| {
            manager
                .append_message(kiana_agent_core::types::AgentMessage::Standard(
                    Message::System(SystemMessage {
                        role: SystemRole::System,
                        content: SystemContent::Text("WORK_B_ONLY_SYSTEM_CANARY".into()),
                        sections: None,
                        tools_added: None,
                        tools_removed: None,
                        timestamp: 200,
                    }),
                ))
                .expect("append Work B system canary");
        });

        // Turn 3: Unfocus into Agents mode -> must NOT see Work A or Work B SystemMessages
        // and must switch cleanly to AgentPrecision.
        // Real mode switch must release both the Work and underlying legacy context.
        session.set_work_legacy(true);
        engine.switch_to_agents().expect("switch to Agents");
        assert_eq!(session.prompt_mode(), PromptMode::AgentPrecision);
        session
            .prompt("agents-mode-turn-1".into(), PromptOptions::default())
            .await
            .expect("agents turn");
        session.with_session_manager_mut(|manager| {
            manager
                .append_message(kiana_agent_core::types::AgentMessage::Standard(
                    Message::System(SystemMessage {
                        role: SystemRole::System,
                        content: SystemContent::Text("AGENTS_ONLY_SYSTEM_CANARY".into()),
                        sections: None,
                        tools_added: None,
                        tools_removed: None,
                        timestamp: 300,
                    }),
                ))
                .expect("append Agents system canary");
        });

        // Turn 4: Return to Work A (`A -> B -> Agents -> A`) -> must keep Work A's
        // SystemMessage & WorkMasterPm mode, and exclude Work B + Agents SystemMessages.
        engine.focus(work_a.work_id).await.expect("return to A");
        assert_eq!(session.prompt_mode(), PromptMode::WorkMasterPm);
        session
            .prompt("work-a-turn-2".into(), PromptOptions::default())
            .await
            .expect("work A turn 2");

        let timeline = engine.timeline_projection(None, 0).unwrap();
        let user_turns = timeline
            .entries
            .iter()
            .filter(|entry| entry.kind == kiana_session::projections::TimelineEntryKind::UserTurn)
            .collect::<Vec<_>>();
        assert_eq!(
            user_turns
                .iter()
                .map(|entry| entry.identity.work_uid.as_deref())
                .collect::<Vec<_>>(),
            [
                Some(work_a.work_uid.as_str()),
                Some(work_b.work_uid.as_str()),
                None,
                Some(work_a.work_uid.as_str()),
            ]
        );
        assert!(!timeline.incomplete);
        let branch = session.session_manager().get_branch(None);
        let start_b = branch
            .iter()
            .position(|entry| entry.id() == user_turns[1].id)
            .unwrap();
        let window = engine
            .timeline_projection(None, branch.len() - start_b)
            .unwrap();
        assert!(window.incomplete);
        assert_eq!(
            window.entries[0].identity.work_uid.as_deref(),
            Some(work_b.work_uid.as_str())
        );

        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(requests.len(), 4);

        let mode_contract = |messages: &[kiana_agent_core::types::AgentMessage]| -> String {
            let llm = convert_to_llm(messages);
            let mut sections = get_current_system_message(&llm)
                .expect("system message must exist in request")
                .sections
                .expect("sections must exist");
            sections
                .shift_remove("mode_contract")
                .flatten()
                .expect("mode_contract must exist")
        };

        // Request 0: Work A turn 1
        assert!(mode_contract(&requests[0]).contains("Work Mode (Master PM)"));

        // Request 1: Work B turn 1 — zero leak of Work A's SystemMessage or history, valid WorkMasterPm
        let req_b = captured_text(&requests[1]);
        assert!(
            !req_b.contains("WORK_A_ONLY_SYSTEM_CANARY"),
            "Work A SystemMessage leaked into Work B: {req_b}"
        );
        assert!(
            !req_b.contains("work-a-turn-1"),
            "Work A message leaked into Work B: {req_b}"
        );
        assert!(mode_contract(&requests[1]).contains("Work Mode (Master PM)"));

        // Request 2: Agents mode — zero leak of Work A or Work B SystemMessages, valid AgentPrecision
        let req_agents = captured_text(&requests[2]);
        assert!(
            !req_agents.contains("WORK_A_ONLY_SYSTEM_CANARY"),
            "Work A SystemMessage leaked into Agents mode: {req_agents}"
        );
        assert!(
            !req_agents.contains("WORK_B_ONLY_SYSTEM_CANARY"),
            "Work B SystemMessage leaked into Agents mode: {req_agents}"
        );
        assert!(mode_contract(&requests[2]).contains("Agent Mode (Precision Execution)"));

        // Request 3: Return to Work A — keeps Work A SystemMessage & WorkMasterPm, zero leak from B/Agents
        let req_a2 = captured_text(&requests[3]);
        assert!(
            req_a2.contains("WORK_A_ONLY_SYSTEM_CANARY"),
            "Work A should retain its own SystemMessage: {req_a2}"
        );
        assert!(
            !req_a2.contains("WORK_B_ONLY_SYSTEM_CANARY"),
            "Work B SystemMessage leaked into Work A: {req_a2}"
        );
        assert!(
            !req_a2.contains("AGENTS_ONLY_SYSTEM_CANARY"),
            "Agents SystemMessage leaked into Work A: {req_a2}"
        );
        assert!(
            !req_a2.contains("agents-mode-turn-1"),
            "Agents turn leaked into Work A: {req_a2}"
        );
        assert!(mode_contract(&requests[3]).contains("Work Mode (Master PM)"));

        drop(requests);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn background_task_notifications_do_not_leak_across_works_or_agents() {
    use kiana_session::background::{
        BackgroundTaskError, BackgroundTaskSpec, ChargeSource, TaskOutcome,
    };

    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(ContinuityOptions {
                execution: false,
                checkpoints: false,
                background: true,
                acceptance: false,
                ..ContinuityOptions::new(&state.path().join("continuity"))
            }),
            ..Default::default()
        })
        .await;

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

        let session = &harness.session;
        let engine = session.work_engine();
        let work_a = engine
            .create("Work A bg", Vec::new())
            .await
            .expect("work A");
        let work_b = engine
            .create("Work B bg", Vec::new())
            .await
            .expect("work B");

        // Start a background task while focused on Work A.
        engine.focus(work_a.work_id).await.expect("focus A");
        let task_a = session
            .start_background_task(
                BackgroundTaskSpec::new(session.session_id(), "turn-a", "bash")
                    .with_description("work-a-job"),
                |_ctx| async move { TaskOutcome::completed("done-from-work-a") },
            )
            .await
            .expect("start task A");

        for _ in 0..100 {
            if session.pending_background_notifications() >= 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(session.pending_background_notifications(), 1);

        harness.set_responses(vec![
            text_message("B reply"),
            text_message("Agents reply 1"),
            text_message("A reply"),
            text_message("Agents reply 2"),
        ]);

        // Switch to Work B: task_a notification must NOT drain or leak into Work B.
        engine.focus(work_b.work_id).await.expect("focus B");
        session
            .prompt("work B check".into(), PromptOptions::default())
            .await
            .expect("work B prompt");
        assert_eq!(
            session.pending_background_notifications(),
            1,
            "Work A notification must stay queued while Work B is focused"
        );

        // Switch to unfocused Agents mode: task_a notification must STILL stay queued.
        engine.unfocus().expect("unfocus to Agents");
        session
            .prompt("agents check".into(), PromptOptions::default())
            .await
            .expect("agents prompt");
        assert_eq!(
            session.pending_background_notifications(),
            1,
            "Work A notification must stay queued while unfocused in Agents mode"
        );

        // Between prompts the closeout gate must still reject unknown charges.
        let blocked = session
            .start_background_task(
                BackgroundTaskSpec::new(session.session_id(), "turn-agents", "bash")
                    .with_description("agents-job"),
                |_| async { panic!("an unclassified command must not run during closeout") },
            )
            .await;
        assert!(matches!(
            blocked,
            Err(BackgroundTaskError::CloseoutBlocked { .. })
        ));

        // The in-memory result below does no I/O and starts no paid call.
        let task_agents = session
            .start_background_task(
                BackgroundTaskSpec::new(session.session_id(), "turn-agents", "bash")
                    .with_description("agents-job")
                    .with_charge_source(ChargeSource::LocalOnly),
                |_ctx| async move { TaskOutcome::completed("done-from-agents") },
            )
            .await
            .expect("start agents task");

        for _ in 0..100 {
            if session.pending_background_notifications() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(session.pending_background_notifications(), 2);

        // Return to Work A: ONLY task_a drains into Work A; task_agents remains queued!
        engine.focus(work_a.work_id).await.expect("return to A");
        session
            .prompt("work A check".into(), PromptOptions::default())
            .await
            .expect("work A prompt");
        assert_eq!(
            session.pending_background_notifications(),
            1,
            "Agents notification must remain queued while Work A is focused"
        );

        // Return to Agents mode: task_agents now drains!
        engine.unfocus().expect("unfocus to Agents again");
        session
            .prompt("agents check 2".into(), PromptOptions::default())
            .await
            .expect("agents prompt 2");
        assert_eq!(session.pending_background_notifications(), 0);

        let requests = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(requests.len(), 4);
        assert!(
            !captured_text(&requests[0]).contains(&task_a.task_id),
            "Work A background notification leaked into Work B"
        );
        assert!(
            !captured_text(&requests[1]).contains(&task_a.task_id),
            "Work A background notification leaked into Agents mode"
        );
        let req_a = captured_text(&requests[2]);
        assert!(
            req_a.contains(&task_a.task_id),
            "Work A must receive its own queued notification on refocus"
        );
        assert!(
            !req_a.contains(&task_agents.task_id),
            "Agents mode notification leaked into Work A"
        );
        assert!(
            captured_text(&requests[3]).contains(&task_agents.task_id),
            "Agents mode must receive its own queued notification on unfocus"
        );

        drop(requests);
        harness.cleanup();
    })
    .await;
}
