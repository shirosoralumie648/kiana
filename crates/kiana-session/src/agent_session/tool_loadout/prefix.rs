//! A tool declaration or a turn-local patch alone is not a prompt prefix.
use super::*;

fn is_prefix(message: &AgentMessage) -> bool {
    let AgentMessage::Standard(Message::System(system)) = message else {
        return false;
    };
    let Some(sections) = &system.sections else {
        return false;
    };
    ["mode_contract", "rules", "output_language"]
        .into_iter()
        .all(|key| {
            sections
                .get(key)
                .and_then(Option::as_deref)
                .is_some_and(|text| !text.is_empty())
        })
}

pub(super) fn prompt_message(
    prompt: &LayeredSystemPrompt,
    baseline: Option<&[AgentMessage]>,
) -> Option<SystemMessage> {
    let previous = baseline
        .and_then(|messages| get_current_system_message(&convert_to_llm(messages)))
        .and_then(|message| message.sections)
        .unwrap_or_default();
    Some(SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(String::new()),
        sections: Some(diff_system_prompt_sections(&previous, &prompt.sections)?),
        tools_added: None,
        tools_removed: None,
        timestamp: now_ms(),
    })
}

pub(in crate::agent_session) fn has_prefix(messages: &[AgentMessage]) -> bool {
    messages.iter().any(is_prefix)
}

// A scoped checkpoint puts its summary before the newly recorded prefix.
// The provider compiler reads the first message, not the replayed section map.
// Scoped tool declarations are rebuilt from the authorized loadout afterwards.
pub(in crate::agent_session) fn place_first(messages: &mut [AgentMessage]) {
    if let Some(index) = messages.iter().position(is_prefix) {
        messages[..=index].rotate_right(1);
    }
}

impl Core {
    /// Input preflight can compact *after* prompt preparation. Build only a
    /// request copy here, without committing a new snapshot or activating tools.
    pub(in crate::agent_session) fn restore_compacted_prompt(&self, context: &mut AgentContext) {
        if has_prefix(&context.messages) {
            return;
        }
        let Some(mut options) = lock(&self.run_system_prompt_options)
            .clone()
            .or_else(|| lock(&self.base_system_prompt_options).clone())
        else {
            return;
        };
        if let Some(tools) = &context.tools {
            options.selected_tools = tools.iter().map(|tool| tool.name.clone()).collect();
        }
        let Some(head) = self
            .compile_main_system_prompt(&options)
            .and_then(|prompt| prompt_message(&prompt, None))
        else {
            return;
        };
        context
            .messages
            .insert(0, AgentMessage::Standard(Message::System(head)));
        if self.on_pm_home() {
            crate::work_context::projection::remove_home_project_sections(&mut context.messages);
        }
    }
}
