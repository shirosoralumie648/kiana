use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{HarnessOptions, create_harness, run};
use kiana_agent_core::budget::{BudgetConfig, budget_handle};
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, create_faux_core, faux_assistant_message,
};
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, DoneReason, ErrorReason, Message, Model, StopReason,
    UserContent, UserContentBlock, UserMessage, UserRole,
};
use kiana_session::agent_definition::{AgentDefinition, builtin_agent_definitions};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::{
    SUBAGENT_SPAWNED_CUSTOM_TYPE, SubagentParentContext, SubagentRunOptions, SubagentRuntime,
    SubagentTerminal, ToolPool, WorkId, run_subagent,
};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::json;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

fn profile() -> AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|profile| profile.name == "general-purpose")
        .unwrap()
}

fn fake_model() -> Model {
    create_faux_core(Default::default()).models()[0].clone()
}

fn runtime() -> Arc<SubagentRuntime> {
    let parent = SubagentParentContext::new("parent", ".", ToolPool::new([]));
    Arc::new(SubagentRuntime::prepare(profile(), parent, Default::default()).unwrap())
}

fn provider_result(message: AssistantMessage) -> AssistantMessageEventStream {
    let stream = AssistantMessageEventStream::new();
    let event = if message.stop_reason == StopReason::Error {
        AssistantMessageEvent::Error {
            reason: ErrorReason::Error,
            error: Box::new(message),
        }
    } else {
        AssistantMessageEvent::Done {
            reason: DoneReason::Stop,
            message: Box::new(message),
        }
    };
    stream.push(event).unwrap();
    stream
}

fn overflow() -> AssistantMessage {
    faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some("context_length_exceeded: maximum context length".into()),
            ..Default::default()
        },
    )
}

fn run_options(model: Model, stream: StreamFn, prompt: &str) -> SubagentRunOptions {
    SubagentRunOptions {
        model,
        stream_fn: Some(stream),
        prompt: prompt.into(),
        thinking_level: None,
        cancel: None,
        session_id: None,
    }
}

fn user_message(text: String) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text),
        timestamp: 1,
    }))
}

#[tokio::test]
async fn worker_overflow_compacts_and_retries_without_rewriting_history() {
    let runtime = runtime();
    let old_task = "old detailed evidence ".repeat(1_000);
    runtime
        .append_message(user_message(old_task.clone()))
        .unwrap();
    runtime
        .append_message(AgentMessage::Standard(Message::Assistant(
            faux_assistant_message(
                "old assistant text with no user authority",
                Default::default(),
            ),
        )))
        .unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    let stream: StreamFn = Arc::new(move |_model, context, _options| {
        let attempt = calls.fetch_add(1, Ordering::SeqCst);
        let task_texts = context
            .as_context()
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::User(user) => Some(user.content.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        Box::pin(async move {
            let task_texts = task_texts
                .iter()
                .map(|content| match content {
                    UserContent::Text(text) => text.clone(),
                    UserContent::Blocks(blocks) => blocks
                        .iter()
                        .filter_map(|block| match block {
                            UserContentBlock::Text(text) => Some(text.text.as_str()),
                            UserContentBlock::Image(_) => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                })
                .collect::<Vec<_>>();
            assert_eq!(
                task_texts.last().map(String::as_str),
                Some("Continue the work")
            );
            let history_bytes: usize = task_texts.iter().map(String::len).sum();
            if attempt == 0 {
                assert!(history_bytes > 8_000);
                return Ok(provider_result(overflow()));
            }
            assert!(history_bytes < 1_000);
            assert!(
                !task_texts
                    .iter()
                    .any(|text| text.contains("old assistant text"))
            );
            Ok(provider_result(faux_assistant_message(
                "recovered",
                Default::default(),
            )))
        })
    });
    let mut model = fake_model();
    model.context_window = Some(10_000);
    let outcome = run_subagent(runtime, run_options(model, stream, "Continue the work"))
        .await
        .unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(outcome.terminal.result.as_deref(), Some("recovered"));
    assert_eq!(outcome.messages[0], user_message(old_task));
    assert_eq!(
        outcome
            .messages
            .iter()
            .filter(|message| message.role() == "user")
            .count(),
        2
    );
}

#[tokio::test]
async fn worker_preflights_an_oversized_history_before_the_first_request() {
    let runtime = runtime();
    runtime
        .append_message(user_message("old evidence ".repeat(5_000)))
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let model_calls = calls.clone();
    let stream: StreamFn = Arc::new(move |_, context, _| {
        assert_eq!(model_calls.fetch_add(1, Ordering::SeqCst), 0);
        assert!(context.as_context().messages.iter().all(|message| {
            !matches!(message, Message::User(UserMessage { content: UserContent::Text(text), .. }) if text.len() >= 1_000)
        }));
        Box::pin(async {
            Ok(provider_result(faux_assistant_message(
                "done",
                Default::default(),
            )))
        })
    });
    let mut model = fake_model();
    model.context_window = Some(8_000);
    let outcome = run_subagent(runtime, run_options(model, stream, "current instruction"))
        .await
        .unwrap();
    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn worker_retries_a_transient_error_at_most_twice() {
    let calls = Arc::new(AtomicUsize::new(0));
    let model_calls = calls.clone();
    let stream: StreamFn = Arc::new(move |_, _, _| {
        model_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Err(kiana_ai::AiError::new(
                kiana_ai::AiErrorKind::Transport,
                "service unavailable",
            ))
        })
    });
    let start = tokio::time::Instant::now();
    let outcome = run_subagent(
        runtime(),
        run_options(fake_model(), stream, "retry temporarily"),
    )
    .await
    .unwrap();
    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!((600..=605).contains(&start.elapsed().as_millis()));
}

#[tokio::test(start_paused = true)]
async fn worker_cancel_interrupts_transient_retry_backoff() {
    let calls = Arc::new(AtomicUsize::new(0));
    let attempted = Arc::new(Notify::new());
    let stream: StreamFn = {
        let (calls, attempted) = (calls.clone(), attempted.clone());
        Arc::new(move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            attempted.notify_one();
            Box::pin(async {
                Err(kiana_ai::AiError::new(
                    kiana_ai::AiErrorKind::Transport,
                    "service unavailable",
                ))
            })
        })
    };
    let cancel = CancellationToken::new();
    let mut options = run_options(fake_model(), stream, "Retry temporarily");
    options.cancel = Some(cancel.clone());
    let start = tokio::time::Instant::now();
    let (outcome, ()) = tokio::join!(run_subagent(runtime(), options), async {
        attempted.notified().await;
        tokio::task::yield_now().await;
        cancel.cancel();
    });
    assert_eq!(
        outcome.unwrap().terminal.terminal,
        SubagentTerminal::Cancelled
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(start.elapsed() < Duration::from_millis(200));
}

#[tokio::test]
async fn task_charges_worker_usage_to_the_parent_budget_once() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let agent = harness.session.agent();
        let budget = budget_handle(
            BudgetConfig::default().with_max_tokens(1_000_000),
            &agent.model(),
        );
        agent.set_budget(Some(budget.clone()));
        harness.set_responses(vec![
            faux_assistant_message("worker did the task", Default::default()).into(),
        ]);
        let fixture = harness.temp_dir.path().join("evidence");
        std::fs::write(fixture, "ready").unwrap();
        let result = harness
            .session
            .execute_tool_for_host(
                "task",
                json!({
                    "description": "budget test", "prompt": "Read the task and report",
                    "acceptance_criteria": ["file:evidence exists"]
                }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(result.details["status"], "success");
        let first_usage = {
            let ledger = budget.lock().unwrap();
            assert_eq!(ledger.turns(), 1);
            assert!(ledger.tokens() > 0);
            ledger.tokens()
        };
        harness.set_responses(vec![
            faux_assistant_message("next worker", Default::default()).into(),
        ]);
        let second = harness
            .session
            .spawn_subagent(profile(), Default::default(), "Report back", None)
            .await
            .unwrap();
        let ledger = budget.lock().unwrap();
        assert_eq!(ledger.turns(), 2);
        assert_eq!(ledger.tokens(), first_usage + second.usage.total_tokens);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn terminal_task_send_and_resume_append_runs_with_the_same_transcript() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(ContinuityOptions {
                execution: false, checkpoints: false, background: true,
                ..ContinuityOptions::new(state.path())
            }),
            ..Default::default()
        }).await;
        std::fs::write(harness.temp_dir.path().join("evidence"), "ready").unwrap();
        let session = &harness.session;
        harness.set_responses(vec![faux_assistant_message("first", Default::default()).into()]);
        let launched = session.execute_tool_for_host("task", json!({
            "description": "resume test", "prompt": "Start this task",
            "acceptance_criteria": ["file:evidence exists"], "resumable": true, "run_in_background": true
        }), None).await.unwrap();
        let handle = json!({
            "work_id": launched.details["workId"], "run_id": launched.details["runId"], "generation": 1
        });
        let mut wait = handle.clone();
        wait["timeout_ms"] = json!(10_000);
        let waited = session.execute_tool_for_host("task_wait", wait, None).await.unwrap();
        assert_eq!(waited.details["terminalStatus"], "success");
        assert!(waited.details.get("isolation").is_some());
        let children = session.with_session_manager_mut(|manager| manager.get_entries().into_iter()
            .filter(|entry| matches!(entry, SessionEntry::Custom(custom) if custom.custom_type == SUBAGENT_SPAWNED_CUSTOM_TYPE))
            .count());
        assert_eq!(children, 1);

        harness.set_responses(vec![faux_assistant_message("second", Default::default()).into()]);
        let mut send = handle.clone();
        send["mode"] = json!("follow_up");
        send["message"] = json!("Continue from first");
        let second = session.execute_tool_for_host("task_send", send, None).await.unwrap();
        assert_eq!(second.details["status"], "success");
        assert_eq!(second.details["generation"], 2);
        assert_ne!(second.details["runId"], launched.details["runId"]);

        harness.set_responses(vec![faux_assistant_message("third", Default::default()).into()]);
        let third = session.execute_tool_for_host("task_resume", json!({
            "work_id": second.details["workId"], "run_id": second.details["runId"],
            "generation": 2, "prompt": "Continue from second"
        }), None).await.unwrap();
        assert_eq!(third.details["generation"], 3);
        assert_eq!(third.details["status"], "success");
        let ledger = session.durable_work_store().unwrap();
        let work_id = WorkId(handle["work_id"].as_i64().unwrap());
        let work = ledger.load_work(&session.session_id(), work_id).await.unwrap().unwrap();
        assert_eq!(work.runs.len(), 3);
        let file = work.tip_run().unwrap().session_file().unwrap();
        assert!(work.runs.values().all(|run| run.session_file() == Some(file)));
        let transcript = std::fs::read_to_string(file).unwrap();
        for prompt in ["Start this task", "Continue from first", "Continue from second"] {
            assert!(transcript.contains(prompt), "{prompt}");
        }
        harness.cleanup();
    }).await;
}
