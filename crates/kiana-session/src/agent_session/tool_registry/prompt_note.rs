//! Persist prompt notes with their origin while retaining the model message.
use super::*;

impl Core {
    pub(super) fn persist_prompt_note(
        &self,
        message: &AgentMessage,
    ) -> Option<Result<String, SessionManagerError>> {
        let AgentMessage::Standard(Message::User(user)) = message else {
            kiana_core::tracing::warn!(target: "kiana::prompt_snapshot", "prompt note is not a user message");
            return None;
        };
        let (Ok(content), Ok(message)) = (
            serde_json::to_value(&user.content),
            serde_json::to_value(message),
        ) else {
            kiana_core::tracing::warn!(target: "kiana::prompt_snapshot", "could not encode prompt note");
            return None;
        };
        Some(self.with_session_mut(|manager| {
            manager.append_custom_message_entry(
                "kiana.prompt.note.v1",
                content,
                false,
                Some(serde_json::json!({"schemaVersion": 1, "message": message})),
            )
        }))
    }
}
