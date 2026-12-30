//! 回填扩展处理完消息之后才确定的循环保护终态。

use super::*;

impl Core {
    /// 防死循环硬停发生在工具执行后，`message_end` 落盘的 assistant 还是 `toolUse`；
    /// 这里把终态字段原位回填到已落盘条目，并同步会话层的 `last_stop_reason`。
    pub(super) fn sync_terminal_assistant_message(&self, message: &AgentMessage) {
        let Some(assistant) = as_assistant(message) else {
            return;
        };
        if assistant.raw_stop_reason.as_deref() != Some("loopDetected") {
            return;
        }
        // The MessageEnd value has the exact key registered on append, even
        // for a repeated text response with no tool calls to identify it.
        let previous = lock(&self.last_assistant_message).clone();
        let entry_id = previous
            .filter(|old| {
                old.timestamp == assistant.timestamp
                    && old.provider == assistant.provider
                    && old.model == assistant.model
                    && old.response_id == assistant.response_id
            })
            .and_then(|old| {
                let key = message_key(&AgentMessage::Standard(Message::Assistant(old)));
                lock(&self.entry_ids_by_message).get(&key).cloned()
            });
        let Some(entry_id) = entry_id else {
            self.record_persistence_error("missing assistant entry for loop stop");
            self.agent.abort();
            return;
        };
        if let Err(error) =
            self.with_session_mut(|manager| manager.replace_message(&entry_id, message.clone()))
        {
            self.record_persistence_error(error);
            self.agent.abort();
            return;
        }
        lock(&self.entry_ids_by_message).insert(message_key(message), entry_id);
        {
            let mut invocation = lock(&self.invocation);
            invocation.last_stop_reason = Some(assistant.stop_reason);
            invocation.last_assistant = Some(assistant.clone());
        }
        *lock(&self.last_assistant_message) = Some(assistant.clone());
    }
}
