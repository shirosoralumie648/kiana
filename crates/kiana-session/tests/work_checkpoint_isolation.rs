//! P2-A（I11）：Work-scoped 压缩 checkpoint 的生成与回放隔离。
//!
//! 场景：A 与 B 分别在焦点下写入 canary，A 触发压缩；摘要输入必须只含 A 的视图，
//! checkpoint 只能回放到 A；B 的请求不得看到 A 的摘要，A 回到焦点后仍以自己的
//! checkpoint 为基线；LegacyChat 仍写全局 compaction。

use crate::common;
use crate::large_stack;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::subagent::WorkId;
use kiana_session::work_context::work_checkpoint;
use kiana_session_core::session_manager::SessionEntry;

fn summary_factory(
    requests: Arc<Mutex<Vec<String>>>,
    bravo_summary: &'static str,
) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| {
        let requests = Arc::clone(&requests);
        async move {
            let text = common::json_text(&input.context).unwrap_or_default();
            requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(text.clone());
            if text.contains("context summarization assistant") {
                if text.contains("bravo-secret-456") {
                    faux_assistant_message(bravo_summary, Default::default())
                } else {
                    faux_assistant_message("summary: scoped-alpha", Default::default())
                }
            } else {
                faux_assistant_message("ok", Default::default())
            }
        }
    })
}

// The stream boundary carries a display string. Keep only the budget numbers
// and local failure class, never an arbitrary error or the full request.
fn budget_diagnostic(error: &str) -> (&'static str, Vec<i64>) {
    let label = if error.contains("上下文窗口（context window）") {
        if error.contains("已尝试自动压缩") {
            "after compaction: window,input,system,tools,history,reserve,available,minimum,shortfall"
        } else {
            "answer room: window,input,system,tools,history,reserve,available,minimum,shortfall"
        }
    } else if error.contains("input exceeds the context window before dispatch") {
        "input: window,estimate,reserve,available"
    } else if error.contains("fixed instructions and tool declarations") {
        return ("FixedContextTooLarge", Vec::new());
    } else {
        return ("other", Vec::new());
    };
    let values = error
        .split(|c: char| !c.is_ascii_digit() && c != '-')
        .filter_map(|value| value.parse().ok())
        .collect();
    (label, values)
}

fn request_containing<'a>(harness: &Harness, requests: &'a [String], needle: &str) -> &'a String {
    requests
        .iter()
        .rev()
        .find(|request| request.contains(needle))
        .unwrap_or_else(|| {
            // last_context_error only covers scope and attestation failures. A rejected
            // preflight ends the assistant turn before the provider receives the request.
            let events = harness.events_of_type("message_end");
            let errors: Vec<_> = events
                .iter()
                .filter_map(|event| {
                    let AgentSessionEvent::MessageEnd { message } = event else {
                        return None;
                    };
                    let error = message.as_assistant()?.error_message.as_deref()?;
                    Some(budget_diagnostic(error))
                })
                .collect();
            let summaries = requests
                .iter()
                .filter(|request| request.contains("context summarization assistant"))
                .count();
            panic!(
                "no request containing {needle}; normal={}, summaries={summaries}, active_tools={}, \
                 assistant_errors={errors:?}, timeline={:?}",
                requests.len() - summaries,
                harness.session.get_active_tool_names().len(),
                harness.compaction_diagnostics()
            )
        })
}

#[test]
fn work_checkpoint_isolates_compaction_between_works() {
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".to_string(),
                context_window: Some(12_000),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(serde_json::json!({
                "compaction": { "enabled": true, "keepRecentTokens": 1, "reserveTokens": 0 }
            }))),
            with_configured_auth: Some(true),
            // This scenario does not use tools; keep unrelated declarations from
            // consuming the small window used to force A-only compaction.
            initial_active_tool_names: Some(vec![]),
            ..Default::default()
        })
        .await;

        let requests = Arc::new(Mutex::new(Vec::new()));
        let dispatch = summary_factory(Arc::clone(&requests), "summary: LEAKED-bravo");
        // 压缩可能触发多轮摘要（历史 + split turn），队列留足余量。
        harness.set_responses(std::iter::repeat_n(dispatch, 24).collect());

        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                format!(
                    "A-specific fact: alpha-token-123 {}",
                    "alpha-filler ".repeat(200)
                ),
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
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            assert!(
                requests
                    .iter()
                    .any(|request| request.contains("bravo-secret-456")
                        && !request.contains("context summarization assistant")),
                "Work B's original prompt must reach the provider before switching"
            );
        }
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                format!("A history token {}", "a-filler ".repeat(400)),
                PromptOptions::default(),
            )
            .await
            .expect("A history prompt");
        // 超窗口：在 A 的焦点下触发压缩；压缩后当前 prompt 仍能放进窗口。
        harness
            .session
            .prompt(
                format!("current-token-999 {}", "filler ".repeat(4200)),
                PromptOptions::default(),
            )
            .await
            .expect("overflow prompt");
        assert!(
            harness.session.last_context_error().is_none(),
            "context error after overflow: {:?}",
            harness.session.last_context_error()
        );

        // 摘要输入只含 A 的视图：绝不出现 B 的 secret。
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let summaries: Vec<&String> = requests
                .iter()
                .filter(|request| request.contains("context summarization assistant"))
                .collect();
            assert!(!summaries.is_empty(), "expected a summarization request");
            assert!(
                summaries
                    .iter()
                    .any(|summary| summary.contains("alpha-token-123")),
                "the active Work's content must reach a summarization request"
            );
            for summary in summaries {
                assert!(
                    !summary.contains("bravo-secret-456"),
                    "summarization input must not include another Work's content"
                );
            }
        }

        let checkpoint = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(work_checkpoint)
            .find(|checkpoint| checkpoint.work_id == "1")
            .expect("checkpoint for Work 1");
        assert!(
            checkpoint.summary.contains("summary: scoped-alpha"),
            "checkpoint summary must be generated from the scoped view"
        );
        assert!(
            !checkpoint.summary.contains("LEAKED-bravo"),
            "checkpoint must not summarize another Work's content"
        );
        assert!(
            !checkpoint.covered_entry_ids.is_empty(),
            "checkpoint must cover summarized entries"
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

        assert!(
            !harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .filter_map(work_checkpoint)
                .any(|checkpoint| checkpoint.work_id == "2"),
            "Work A's compaction must not create a Work B checkpoint"
        );

        // 切到 B：B 的请求不得看到 A 的 checkpoint 摘要。
        harness.session.set_active_work(Some(WorkId(2)));
        harness
            .session
            .prompt("after-switch".to_string(), PromptOptions::default())
            .await
            .expect("B prompt after switch");
        let report = harness
            .session
            .context_report(kiana_agent_core::context_report::ContextReportOptions::new(
                "continue",
            ))
            .unwrap();
        let preview = common::json_text(&report).unwrap();
        assert!(preview.contains("bravo-secret-456"));
        assert!(!preview.contains("alpha-token-123"));
        assert!(!preview.contains("scoped-alpha"));
        assert!(!preview.contains("current-token-999"));
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let request = request_containing(&harness, &requests, "after-switch");
            assert!(
                !request.contains("summary: scoped-alpha"),
                "Work B must not receive Work A's checkpoint: {request}"
            );
            assert!(
                request.contains("bravo-secret-456"),
                "Work B keeps its own history: {request}"
            );
        }

        // 回到 A：以 A 的 checkpoint 为基线，仍看不到 B。
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt("back-a".to_string(), PromptOptions::default())
            .await
            .expect("A prompt after returning");
        assert!(
            harness.session.last_context_error().is_none(),
            "unexpected context error: {:?}",
            harness.session.last_context_error()
        );
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let request = request_containing(&harness, &requests, "back-a");
            assert!(
                request.contains("summary: scoped-alpha"),
                "Work A must replay its own checkpoint: {request}"
            );
            assert!(
                !request.contains("bravo-secret-456"),
                "Work A must not receive Work B's content: {request}"
            );
        }

        harness.cleanup();
    });
}

#[test]
fn default_tools_keep_compacted_work_histories_isolated() {
    large_stack::run(|| async {
        let harness = create_harness(HarnessOptions {
            provider: Some("mock-provider".to_string()),
            models: Some(vec![kiana_ai::providers::faux::FauxModelDefinition {
                id: "mock-1".to_string(),
                context_window: Some(12_000),
                max_tokens: Some(100),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(serde_json::json!({
                "compaction": { "enabled": true, "keepRecentTokens": 1, "reserveTokens": 0 }
            }))),
            with_configured_auth: Some(true),
            ..Default::default()
        })
        .await;

        let requests = Arc::new(Mutex::new(Vec::new()));
        let dispatch = summary_factory(
            Arc::clone(&requests),
            "summary: scoped-bravo bravo-secret-456",
        );
        // 压缩可能触发多轮摘要（历史 + split turn），队列留足余量。
        harness.set_responses(std::iter::repeat_n(dispatch, 24).collect());

        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                format!(
                    "A-specific fact: alpha-token-123 {}",
                    "alpha-filler ".repeat(200)
                ),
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
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let initial =
                request_containing(&harness, &requests, "B-only secret: bravo-secret-456");
            assert!(!initial.contains("context summarization assistant"));
            assert!(!initial.contains("alpha-token-123"));
        }
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt(
                format!("A history token {}", "a-filler ".repeat(400)),
                PromptOptions::default(),
            )
            .await
            .expect("A history prompt");
        // A 的长原话自身就超出可用预算。保留它并触发压缩，回到 A 时再验证短请求。
        harness
            .session
            .prompt(
                format!("current-token-999 {}", "filler ".repeat(4200)),
                PromptOptions::default(),
            )
            .await
            .expect("overflow prompt");
        assert!(
            harness.session.last_context_error().is_none(),
            "context error after overflow: {:?}",
            harness.session.last_context_error()
        );

        // 摘要输入只含 A 的视图：绝不出现 B 的 secret。
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let summaries: Vec<&String> = requests
                .iter()
                .filter(|request| request.contains("context summarization assistant"))
                .collect();
            assert!(!summaries.is_empty(), "expected a summarization request");
            assert!(
                summaries
                    .iter()
                    .any(|summary| summary.contains("alpha-token-123")),
                "the active Work's content must reach a summarization request"
            );
            for summary in summaries {
                assert!(
                    !summary.contains("bravo-secret-456"),
                    "summarization input must not include another Work's content"
                );
            }
        }

        let checkpoint = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(work_checkpoint)
            .find(|checkpoint| checkpoint.work_id == "1")
            .expect("checkpoint for Work 1");
        assert!(
            checkpoint.summary.contains("summary: scoped-alpha"),
            "checkpoint summary must be generated from the scoped view"
        );
        assert!(
            !checkpoint.summary.contains("LEAKED-bravo"),
            "checkpoint must not summarize another Work's content"
        );
        assert!(
            !checkpoint.covered_entry_ids.is_empty(),
            "checkpoint must cover summarized entries"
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

        assert!(
            !harness
                .session
                .session_manager()
                .get_entries()
                .iter()
                .filter_map(work_checkpoint)
                .any(|checkpoint| checkpoint.work_id == "2"),
            "Work A's compaction must not create a Work B checkpoint"
        );

        // B 的短对话本身可以放进窗口，显式压缩它，不能依赖预检拒发来生成摘要。
        harness.session.set_active_work(Some(WorkId(2)));
        let before = requests.lock().unwrap_or_else(|p| p.into_inner()).len();
        harness.session.compact(None).await.expect("compact Work B");
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let summaries = &requests[before..];
            assert!(summaries.iter().any(|request| {
                request.contains("context summarization assistant")
                    && request.contains("bravo-secret-456")
            }));
            for summary in summaries {
                assert!(!summary.contains("alpha-token-123"));
                assert!(!summary.contains("scoped-alpha"));
                assert!(!summary.contains("current-token-999"));
            }
        }
        harness
            .session
            .prompt("after-switch".to_string(), PromptOptions::default())
            .await
            .expect("B prompt after switch");
        let report = harness
            .session
            .context_report(kiana_agent_core::context_report::ContextReportOptions::new(
                "continue",
            ))
            .unwrap();
        let preview = common::json_text(&report).unwrap();
        let b_checkpoint = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(work_checkpoint)
            .find(|checkpoint| checkpoint.work_id == "2")
            .expect("checkpoint for Work 2 after its own compaction");
        assert!(b_checkpoint.summary.contains("summary: scoped-bravo"));
        assert!(!b_checkpoint.summary.contains("alpha-token-123"));
        assert!(!b_checkpoint.summary.contains("summary: scoped-alpha"));
        assert!(preview.contains("summary: scoped-bravo"));
        assert!(preview.contains("bravo-secret-456"));
        assert!(!preview.contains("alpha-token-123"));
        assert!(!preview.contains("scoped-alpha"));
        assert!(!preview.contains("current-token-999"));
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let request = request_containing(&harness, &requests, "after-switch");
            assert!(!request.contains("context summarization assistant"));
            assert!(
                !request.contains("summary: scoped-alpha"),
                "Work B must not receive Work A's checkpoint: {request}"
            );
            assert!(request.contains("summary: scoped-bravo"));
            assert!(
                request.contains("bravo-secret-456"),
                "Work B keeps its own history: {request}"
            );
        }

        // 回到 A：以 A 的 checkpoint 为基线，仍看不到 B。
        harness.session.set_active_work(Some(WorkId(1)));
        harness
            .session
            .prompt("back-a".to_string(), PromptOptions::default())
            .await
            .expect("A prompt after returning");
        assert!(
            harness.session.last_context_error().is_none(),
            "unexpected context error: {:?}",
            harness.session.last_context_error()
        );
        {
            let requests = requests.lock().unwrap_or_else(|p| p.into_inner());
            let request = request_containing(&harness, &requests, "back-a");
            assert!(!request.contains("context summarization assistant"));
            assert!(
                request.contains("summary: scoped-alpha"),
                "Work A must replay its own checkpoint: {request}"
            );
            assert!(
                !request.contains("bravo-secret-456"),
                "Work A must not receive Work B's content: {request}"
            );
        }

        harness.cleanup();
    });
}

#[tokio::test]
async fn legacy_chat_still_writes_a_global_compaction() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(serde_json::json!({
                "compaction": { "enabled": true, "keepRecentTokens": 1, "reserveTokens": 0 }
            }))),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message("ok", Default::default())),
            FauxResponseStep::Message(faux_assistant_message(
                "summary: legacy",
                Default::default(),
            )),
        ]);
        harness
            .session
            .prompt("legacy message".to_string(), PromptOptions::default())
            .await
            .expect("legacy prompt");
        harness.session.compact(None).await.expect("manual compact");

        let entries = harness.session.session_manager().get_entries();
        assert!(
            entries
                .iter()
                .any(|entry| matches!(entry, SessionEntry::Compaction(_))),
            "LegacyChat must keep the global compaction behavior"
        );
        assert!(
            !entries.iter().any(|entry| work_checkpoint(entry).is_some()),
            "LegacyChat must not write Work checkpoints"
        );
        harness.cleanup();
    })
    .await;
}
