//! 回归测试：查询当前模型不应复制整条会话 transcript。

use super::*;
use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::schema::Settings;
use kiana_session_core::session_manager::SessionManager;
use std::time::{Duration, Instant};

#[tokio::test]
async fn model_lookup_does_not_copy_the_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                no_tools: Some(NoTools::All),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let model = Model {
                id: "perf-model".to_string(),
                provider: "anthropic".to_string(),
                api: "anthropic-messages".to_string(),
                ..Model::default()
            };
            session.agent().set_model(model.clone());
            let body = "x".repeat(16 * 1024);
            let messages = (0..1500)
                .map(|index| {
                    AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text(format!("{index}:{body}")),
                        timestamp: index,
                    }))
                })
                .collect();
            session.agent().set_messages(messages);
            assert_eq!(
                session.core.current_model().map(|model| model.id),
                Some("perf-model".to_string())
            );
            assert_eq!(
                session.model().map(|model| model.id),
                Some("perf-model".to_string())
            );
            let started = Instant::now();
            for _ in 0..100 {
                assert!(session.core.current_model().is_some());
                assert!(session.model().is_some());
            }
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_millis(250),
                "model lookups copied the transcript: {elapsed:?}"
            );
            session.dispose();
        })
        .await;
}
