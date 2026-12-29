//! Attach prompt notes to the current request without prematurely persisting them.
use super::*;

impl Core {
    pub(crate) fn attach_prompt_overlays(&self, context: &mut AgentContext) {
        let memory_overlays: Vec<AgentMessage> = lock(&self.pending_memory_contexts)
            .iter()
            .map(|pending| pending.message.clone())
            .collect();
        let instruction_overlays: Vec<PendingMemoryContext> =
            lock(&self.pending_instruction_overlays)
                .iter()
                .cloned()
                .collect();
        for overlay in memory_overlays {
            let key = message_key(&overlay);
            if !context
                .messages
                .iter()
                .any(|message| message_key(message) == key)
            {
                context.messages.push(overlay);
            }
        }
        if !instruction_overlays.is_empty() {
            self.attach_instruction_overlays(context, instruction_overlays);
        }
        lock(&self.rules).clear_pending_visible();
    }

    fn attach_instruction_overlays(
        &self,
        context: &mut AgentContext,
        overlays: Vec<PendingMemoryContext>,
    ) {
        let mut canonical_keys: HashSet<String> =
            self.projection().messages.iter().map(message_key).collect();
        for pending in overlays {
            if pending.message_key.starts_with("prompt-note:") {
                let candidate = lock(&self.prompt_snapshot).pending_note.clone();
                let Some(candidate) = candidate.filter(|note| note.key == pending.message_key)
                else {
                    continue;
                };
                if !self.prompt_note_paths_current(&candidate) {
                    *lock(&self.pending_stream_error) = Some(kiana_ai::AiError::new(
                        kiana_ai::AiErrorKind::Other,
                        "Instructions changed or became unavailable before the request; retry after checking the file, project trust, and read permissions.",
                    ));
                    continue;
                }
                if !context
                    .messages
                    .iter()
                    .any(|message| message_key(message) == message_key(&pending.message))
                {
                    context.messages.push(pending.message);
                }
                continue;
            }
            let key = message_key(&pending.message);
            let present = context
                .messages
                .iter()
                .any(|message| message_key(message) == key);
            if !present {
                context.messages.push(pending.message.clone());
            }
            if !pending.message_key.starts_with("instruction:") {
                continue;
            }
            if !canonical_keys.contains(&key) {
                let stored = self
                    .with_session_mut(|manager| manager.append_message(pending.message.clone()));
                match stored {
                    Ok(_) => {
                        canonical_keys.insert(key.clone());
                    }
                    Err(error) => self.record_persistence_error(&error),
                }
            }
            if !present
                && !self
                    .agent
                    .messages()
                    .iter()
                    .any(|message| message_key(message) == key)
            {
                self.agent.push_message(pending.message.clone());
            }
        }
    }
}
