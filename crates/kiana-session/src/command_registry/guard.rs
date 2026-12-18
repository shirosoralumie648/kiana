//! Guard human command entry before a turn can reach a model. Raw SDK messages
//! retain their literal semantics, including slash-prefixed example text.

use std::collections::BTreeSet;

use kiana_core::slash_commands::lookup_command_metadata;
use kiana_core::suggestions::edit_distance;

use crate::agent_session::{AgentSession, AgentSessionError, PromptOptions};
use crate::integrations::commands::is_integration_command;

/// Return only registered names. Never print arbitrary input, arguments, or
/// control sequences when a command was mistyped.
#[derive(Debug)]
pub struct UnknownUserCommand {
    pub suggestions: Vec<String>,
}

impl std::fmt::Display for UnknownUserCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Unknown command. No message sent. Try {}.",
            self.suggestions.join(", ")
        )
    }
}

fn command_name(text: &str) -> Option<&str> {
    let input = text.trim_start().strip_prefix('/')?;
    let name = input.split(char::is_whitespace).next()?;
    // Leave absolute paths and ordinary prose with embedded slashes alone.
    (!name.contains('/')).then_some(name)
}

fn closest(name: &str, candidates: BTreeSet<String>) -> UnknownUserCommand {
    let preferred = match name {
        "clear" => "new",
        "exit" => "quit",
        "" => "help",
        _ => "",
    };
    let query: Vec<_> = name
        .chars()
        .take(96)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let mut ranked: Vec<_> = candidates
        .into_iter()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars().all(|c| c.is_alphanumeric() || "-_.:".contains(c))
        })
        .map(|s| (s != preferred, edit_distance(&query, &s), s))
        .collect();
    ranked.sort_unstable();
    UnknownUserCommand {
        suggestions: ranked
            .into_iter()
            .take(3)
            .map(|(_, _, s)| format!("/{s}"))
            .collect(),
    }
}

impl AgentSession {
    /// Check the same built-ins, templates, extension invocation names and
    /// installed skills that the command entry surfaces expose.
    pub fn unknown_user_command(&self, text: &str) -> Option<UnknownUserCommand> {
        let name = command_name(text)?;
        if lookup_command_metadata(name).is_some()
            || is_integration_command(name)
            || matches!(name, "skill:off" | "skill:deactivate")
        {
            return None;
        }
        let runner = self.extension_runner();
        if runner.get_command(name).is_some() {
            return None;
        }
        let mut candidates: BTreeSet<_> = self
            .prompt_templates()
            .into_iter()
            .map(|prompt| prompt.name)
            .collect();
        candidates.extend(
            self.resource_loader()
                .get_skills()
                .skills
                .into_iter()
                .map(|skill| format!("skill:{}", skill.name)),
        );
        if candidates.contains(name) {
            return None;
        }
        candidates.extend(
            super::command_registry()
                .iter()
                .map(|command| command.name.to_owned()),
        );
        candidates.extend(
            runner
                .get_registered_commands()
                .into_iter()
                .map(|command| command.invocation_name.clone()),
        );
        Some(closest(name, candidates))
    }

    /// Start an unhandled user message from the terminal, including an
    /// initial prompt provided on the command line.
    pub async fn prompt_user_input(
        &self,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        if let Some(error) = self.unknown_user_command(&text) {
            return Err(AgentSessionError::other(error.to_string()));
        }
        self.prompt(text, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typos_and_aliases_only_suggest_registered_actions() {
        for (input, suggestion) in [
            ("comapct", "/compact"),
            ("clear", "/new"),
            ("exit", "/quit"),
            ("", "/help"),
        ] {
            let candidates = super::super::command_registry()
                .iter()
                .map(|command| command.name.into())
                .collect();
            let error = closest(input, candidates);
            assert_eq!(error.suggestions.len(), 3);
            assert_eq!(error.suggestions[0], suggestion);
        }
        assert_eq!(command_name("  /oops a private argument"), Some("oops"));
        assert_eq!(command_name("/tmp/project/main.rs needs review"), None);
        assert_eq!(command_name("Explain /unregistered"), None);
    }
}
