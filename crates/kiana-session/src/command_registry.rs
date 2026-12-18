//! Unified slash command registry combining `kiana-core` command metadata with
//! `kiana-session`'s `PANEL_COMMANDS` descriptions and interactive commands.

use std::collections::HashSet;
use std::sync::LazyLock;

pub use kiana_core::slash_commands::{CommandSurface, HeadlessPolicy};
use kiana_core::slash_commands::{
    builtin_command_metadata, builtin_slash_commands, canonical_slash_command_name,
};

use crate::panel_commands::PANEL_COMMANDS;

mod guard;
pub use guard::UnknownUserCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMetadata {
    pub name: &'static str,
    pub description: &'static str,
    pub argument_hint: Option<&'static str>,
    pub aliases: &'static [&'static str],
    pub surface: CommandSurface,
    pub headless_policy: HeadlessPolicy,
}

const QUEUE_DESCRIPTION: &str = "Inspect and edit queued messages";
pub const AGENT_DESCRIPTION: &str = "Open the direct Agent workspace";

static COMMAND_REGISTRY: LazyLock<Vec<CommandMetadata>> = LazyLock::new(|| {
    let builtins = builtin_slash_commands();
    let mut commands = Vec::with_capacity(builtin_command_metadata().len());
    for entry in builtin_command_metadata() {
        let (description, argument_hint) = if entry.is_panel {
            let panel = PANEL_COMMANDS
                .iter()
                .find(|panel| panel.name == entry.name)
                .unwrap_or_else(|| panic!("missing PANEL_COMMANDS entry for /{}", entry.name));
            let hint = if panel.name == "context" {
                Some("[all|--json]")
            } else {
                panel.argument_hint
            };
            (panel.description, hint)
        } else if entry.name == "agent" {
            (AGENT_DESCRIPTION, None)
        } else if entry.name == "queue" {
            (QUEUE_DESCRIPTION, None)
        } else {
            let builtin = builtins
                .iter()
                .find(|builtin| builtin.name == entry.name)
                .unwrap_or_else(|| {
                    panic!("missing BUILTIN_SLASH_COMMANDS entry for /{}", entry.name)
                });
            (
                builtin.description.as_str(),
                builtin.argument_hint.as_deref(),
            )
        };
        commands.push(CommandMetadata {
            name: entry.name,
            description,
            argument_hint,
            aliases: entry.aliases,
            surface: entry.surface,
            headless_policy: entry.headless_policy,
        });
    }

    let mut ids = HashSet::from(["mcp", "llama"]);
    for command in &commands {
        for id in std::iter::once(command.name).chain(command.aliases.iter().copied()) {
            assert!(ids.insert(id), "duplicate or reserved slash command /{id}");
            assert_eq!(canonical_slash_command_name(id), command.name);
        }
    }
    for builtin in builtins {
        assert!(
            ids.contains(builtin.name.as_str()),
            "builtin /{} missing from kiana-core command metadata",
            builtin.name
        );
    }
    for panel in PANEL_COMMANDS {
        assert!(
            ids.contains(panel.name),
            "panel /{} missing from kiana-core command metadata",
            panel.name
        );
    }
    commands
});

/// Returns all built-in, panel, and interactive-only commands from the single source of truth.
pub fn command_registry() -> &'static [CommandMetadata] {
    &COMMAND_REGISTRY
}
