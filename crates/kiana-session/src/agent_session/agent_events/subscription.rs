//! Bridges ordered agent events to the session thread.

use super::*;
use kiana_agent_core::agent::AgentPersistenceListener;

impl Core {
    pub(super) fn subscribe_agent_events(&self, session_id: usize, bridge: SessionThreadBridge) {
        let listener: AgentPersistenceListener = Arc::new(move |event, delivery, _signal| {
            let bridge = bridge.clone();
            Box::pin(async move {
                if let Err(error) = bridge
                    .dispatch_detached(move || async move {
                        if let Some(core) = lookup_core(session_id) {
                            core.handle_agent_event(event, delivery).await;
                        }
                    })
                    .await
                {
                    log_bridge_error("session event dispatch failed", error);
                }
            })
        });
        let subscription = self.agent.subscribe_with_delivery(listener);
        *lock(&self.subscription) = Some(subscription);
    }
}

/// A loop reminder uses the user role on the wire. The existing prompt note format
/// replays that exact message without counting it as one of the user's recent requests.
pub(super) fn append_standard_message(
    manager: &mut SessionManager,
    message: &AgentMessage,
    loop_reminder: bool,
) -> Result<String, SessionManagerError> {
    if loop_reminder && let AgentMessage::Standard(Message::User(user)) = message {
        return manager.append_custom_message_entry(
            "kiana.prompt.note.v1",
            serde_json::json!(user.content),
            false,
            Some(serde_json::json!({"schemaVersion": 1, "message": message})),
        );
    }
    manager.append_message(message.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_session::compaction_budget::retain_and_archive;

    fn user(text: &str, timestamp: i64) -> AgentMessage {
        AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_owned()),
            timestamp,
        }))
    }

    #[test]
    fn reopened_reminder_does_not_displace_the_third_real_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let mut manager = SessionManager::create(path, Some(path), None).unwrap();
        let first = user("start", 1);
        let cancel = user("cancel", 2);
        let same = user("<system-reminder>\ncheck\n</system-reminder>", 3);
        let fourth = user("continue", 4);
        append_standard_message(&mut manager, &first, false).unwrap();
        let u2 = append_standard_message(&mut manager, &cancel, false).unwrap();
        let u3 = append_standard_message(&mut manager, &same, false).unwrap();
        append_standard_message(&mut manager, &same, true).unwrap();
        let u4 = append_standard_message(&mut manager, &fourth, false).unwrap();
        let file = manager.get_session_file().unwrap().to_owned();
        drop(manager);

        let mut reopened = SessionManager::open(&file, Some(path), None).unwrap();
        assert_eq!(
            reopened.build_session_context().messages,
            [first, cancel, same.clone(), same, fourth]
        );
        let mut result = CompactionResult {
            summary: String::new(),
            first_kept_entry_id: u4.clone(),
            tokens_before: 0,
            estimated_tokens_after: None,
            usage: None,
            details: Some(serde_json::json!({})),
        };
        let config = PruneConfig::default();
        let projection = reopened.build_session_projection();
        let retained =
            retain_and_archive(&projection, None, &mut result, false, 192, &config).unwrap();
        assert_eq!(
            retained,
            HashSet::from([u2.clone(), u3.clone(), u4.clone()])
        );
        assert_eq!(
            result.details.as_ref().unwrap()["keptUserEntryIds"],
            serde_json::json!([u4, u3, u2])
        );

        let u5 = append_standard_message(&mut reopened, &user("next", 5), false).unwrap();
        let projection = reopened.build_session_projection();
        let retained =
            retain_and_archive(&projection, None, &mut result, false, 192, &config).unwrap();
        assert_eq!(
            retained,
            HashSet::from([u3.clone(), u4.clone(), u5.clone()])
        );

        // Another Work's last input cannot push this Work's cancellation out.
        let ids = projection
            .entries
            .iter()
            .map(|e| e.source_entry.id())
            .filter(|id| *id != u5.as_str())
            .map(str::to_owned)
            .collect();
        let work = (None, Vec::new(), ids);
        result.details = None;
        let retained =
            retain_and_archive(&projection, Some(&work), &mut result, false, 192, &config).unwrap();
        assert_eq!(retained, HashSet::from([u2, u3, u4]));
        assert!(result.details.is_none());
    }
}
