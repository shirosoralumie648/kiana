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

// Only sections contribute to the prompt diff. Keep the canonical replay for
// removals, key order and lenient custom messages, without copying tools or chat.
fn section_history(messages: &[AgentMessage]) -> Vec<Message> {
    let mut history = Vec::new();
    for message in messages {
        match message {
            AgentMessage::Standard(Message::System(system)) if system.sections.is_some() => {
                history.push(Message::System(SystemMessage {
                    role: SystemRole::System,
                    content: SystemContent::Text(String::new()),
                    sections: system.sections.clone(),
                    tools_added: None,
                    tools_removed: None,
                    timestamp: system.timestamp,
                }));
            }
            AgentMessage::Custom(_) if message.role() == "system" => {
                history.extend(convert_to_llm(std::slice::from_ref(message)));
            }
            _ => {}
        }
    }
    history
}

pub(super) fn prompt_message(
    prompt: &LayeredSystemPrompt,
    baseline: Option<&[AgentMessage]>,
) -> Option<SystemMessage> {
    let previous = baseline
        .and_then(|messages| get_current_system_message(&section_history(messages)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_replay_keeps_custom_updates_and_deletions_without_copying_chat() {
        let patch = |entries: &[(&str, Option<&str>)]| {
            AgentMessage::Standard(Message::System(SystemMessage {
                role: SystemRole::System,
                content: SystemContent::Text("static".into()),
                sections: Some(
                    entries
                        .iter()
                        .map(|(name, value)| ((*name).to_owned(), value.map(str::to_owned)))
                        .collect(),
                ),
                tools_added: None,
                tools_removed: None,
                timestamp: 1,
            }))
        };
        let mut custom = kiana_agent_core::types::JsonObject::new();
        custom.insert("role".into(), "system".into());
        custom.insert(
            "sections".into(),
            serde_json::json!({"mode":"updated","more":"yes"}),
        );
        let messages = [
            patch(&[("mode", Some("first")), ("old", Some("remove"))]),
            AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("chat".into()),
                timestamp: 2,
            })),
            AgentMessage::Custom(Box::new(custom)),
            patch(&[("old", None)]),
        ];
        let replay = section_history(&messages);
        assert_eq!(replay.len(), 3);
        let expected =
            get_current_system_message(&convert_to_llm(&messages)).expect("reference replay");
        let actual = get_current_system_message(&replay).expect("projected sections");
        assert_eq!(actual.sections, expected.sections);
        let sections = actual.sections.expect("sections after deletion");
        assert!(sections.keys().map(String::as_str).eq(["mode", "more"]));
        assert_eq!(sections["mode"].as_deref(), Some("updated"));
        assert!(!sections.contains_key("old"));
    }
}
