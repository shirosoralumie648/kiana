//! No-provider checks for the prompt delivery boundary.

use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_ext_api::ui::{AskUserPromptAnswer, AskUserPromptQuestion};
use std::task::Poll;
use tokio::time::{Duration, timeout};

const UNREGISTERED_PROVIDER: &str = "handoff-test-unregistered";

async fn session_without_provider(temp: &tempfile::TempDir) -> AgentSession {
    let cwd = temp.path().to_str().unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_string()),
        agent_dir: Some(cwd.to_string()),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        no_tools: Some(NoTools::All),
        skip_default_model_discovery: true,
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    // Agent still installs a placeholder model when SDK discovery is disabled.
    // Pin an unregistered provider so an admitted prompt stops before dispatch.
    assert!(
        session
            .core
            .model_runtime
            .get_providers()
            .iter()
            .all(|provider| provider.id() != UNREGISTERED_PROVIDER)
    );
    let mut model = session.core.agent.model();
    model.provider = UNREGISTERED_PROVIDER.into();
    session.core.agent.set_model(model);
    session
}

fn assert_stopped_before_dispatch(result: Result<(), AgentSessionError>) {
    assert!(
        matches!(&result, Err(AgentSessionError::NoApiKey { provider }) if provider == UNREGISTERED_PROVIDER),
        "expected rejection for the unregistered provider, got {result:?}",
    );
}

async fn run_after_final_queue_drain(core: &Core) -> RunPromptDelivery<'_> {
    core.is_agent_run_active.store(true, Ordering::SeqCst);
    assert!(!core.run_before_settle_boundary().await);
    assert!(core.prompt_queue_handoff.is_closed());
    RunPromptDelivery(core)
}

fn custom_note(text: &str) -> CustomMessage {
    CustomMessage {
        role: kiana_session_core::messages::CustomRole::Custom,
        custom_type: "late-note".into(),
        content: JsonValue::String(text.into()),
        display: true,
        details: None,
        timestamp: 0.0,
    }
}

#[tokio::test]
async fn prompt_waits_when_final_queue_drain_has_closed() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_provider(&temp).await;
            let delivery = run_after_final_queue_drain(&session.core).await;
            let mut prompt = Box::pin(session.core.prompt(
                "late".to_string(),
                PromptOptions {
                    streaming_behavior: Some(StreamingBehavior::Steer),
                    ..Default::default()
                },
            ));
            assert!(matches!(futures::poll!(&mut prompt), Poll::Pending));
            assert_eq!(session.pending_message_count(), 0);
            drop(delivery);
            let result = timeout(Duration::from_secs(10), prompt)
                .await
                .expect("prompt did not resume after the delivery boundary reopened");
            assert_stopped_before_dispatch(result);
            assert_eq!(session.pending_message_count(), 0);
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn pending_answer_waits_for_a_run_that_can_consume_it() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_provider(&temp).await;
            let core = &session.core;
            core.agent.set_steering_mode(QueueMode::All);
            let response = |text: &str| AskUserPromptAnswer {
                selected_indices: Vec::new(),
                other: Some(text.into()),
            };
            let question = pending_questions::record_pending_question(
                core,
                vec![AskUserPromptQuestion {
                    question: "Which name?".into(),
                    header: "Name".into(),
                    options: Vec::new(),
                    multi_select: false,
                }],
                vec![response("default")],
                "handoff-test",
            )
            .expect("pending question should be recorded");
            let previous_run = run_after_final_queue_drain(core).await;
            let mut cancelled = Box::pin(
                session.answer_pending_question(&question.id, vec![response("cancelled")]),
            );
            assert!(matches!(futures::poll!(&mut cancelled), Poll::Pending));
            drop(cancelled);
            assert_eq!(session.pending_questions().len(), 1);
            let mut answer =
                Box::pin(session.answer_pending_question(&question.id, vec![response("chosen")]));
            assert!(matches!(futures::poll!(&mut answer), Poll::Pending));
            let mut trigger =
                Box::pin(session.send_custom_message(custom_note("trigger"), Some(true), None));
            assert!(matches!(futures::poll!(&mut trigger), Poll::Pending));
            assert!(!core.agent.has_queued_messages());
            assert_eq!(session.pending_questions().len(), 1);

            drop(previous_run);
            core.is_agent_run_active.store(true, Ordering::SeqCst);
            let following_run = RunPromptDelivery(core);
            let outcome = timeout(Duration::from_secs(10), answer).await.unwrap();
            assert_eq!(outcome.unwrap(), PendingQuestionOutcome::Changed);
            timeout(Duration::from_secs(10), trigger)
                .await
                .unwrap()
                .unwrap();
            assert!(session.pending_questions().is_empty());
            let queued = core.agent.peek_queued_messages();
            assert_eq!(queued.len(), 2);
            assert!(agent_message_text(&queued[0]).contains("chosen"));
            assert_eq!(agent_message_text(&queued[1]), "trigger");

            drop(following_run);
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn non_triggering_custom_message_arriving_after_the_final_flush_is_persisted() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_provider(&temp).await;
            let core = &session.core;
            let previous_run = run_after_final_queue_drain(core).await;
            core.flush_pending_custom_messages();
            let mut submitted =
                Box::pin(session.send_custom_message(custom_note("keep this note"), Some(false), None));
            assert!(matches!(futures::poll!(&mut submitted), Poll::Pending));
            assert!(lock(&core.pending_custom_messages).is_empty());

            drop(previous_run);
            timeout(Duration::from_secs(10), submitted)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                core.with_session(|manager| {
                    manager
                        .get_branch(None)
                        .iter()
                        .filter(|entry| {
                            matches!(entry, SessionEntry::CustomMessage(note) if note.custom_type == "late-note")
                        })
                        .count()
                }),
                1
            );
            assert!(!core.agent.has_queued_messages());
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn deferred_prompt_waits_if_another_run_started_first() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_provider(&temp).await;
            let core = &session.core;
            lock(&core.deferred_settled_actions).push(DeferredSettledAction::Prompt {
                text: "deferred".into(),
                options: PromptOptions {
                    source: Some(InputSource::Extension),
                    ..Default::default()
                },
                replay_session_id: None,
                requirement_source: None,
            });
            core.is_agent_run_active.store(true, Ordering::SeqCst);
            let delivery = RunPromptDelivery(core);
            let mut deferred = Box::pin(core.drain_deferred_settled_actions());
            assert!(matches!(futures::poll!(&mut deferred), Poll::Pending));
            assert_eq!(session.pending_message_count(), 0);
            drop(delivery);
            let result = timeout(Duration::from_secs(10), deferred)
                .await
                .expect("deferred prompt did not resume once the competing run ended");
            assert_stopped_before_dispatch(result);
            assert_eq!(session.pending_message_count(), 0);
            session.dispose();
        })
        .await;
}
