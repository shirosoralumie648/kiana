//! No-provider checks for the prompt delivery boundary.

use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use std::task::Poll;
use tokio::time::{Duration, timeout};

async fn session_without_model(temp: &tempfile::TempDir) -> AgentSession {
    let cwd = temp.path().to_str().unwrap();
    create_agent_session(CreateAgentSessionOptions {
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
    .session
}

#[tokio::test]
async fn prompt_waits_when_final_queue_drain_has_closed() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_model(&temp).await;
            session
                .core
                .is_agent_run_active
                .store(true, Ordering::SeqCst);
            assert!(!session.core.run_before_settle_boundary().await);
            assert!(session.core.prompt_queue_handoff.is_closed());
            let delivery = RunPromptDelivery(&session.core);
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
            assert!(matches!(result, Err(AgentSessionError::NoModelSelected)));
            assert_eq!(session.pending_message_count(), 0);
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn deferred_prompt_waits_if_another_run_started_first() {
    let temp = tempfile::tempdir().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = session_without_model(&temp).await;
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
            assert!(matches!(result, Err(AgentSessionError::NoModelSelected)));
            assert_eq!(session.pending_message_count(), 0);
            session.dispose();
        })
        .await;
}
