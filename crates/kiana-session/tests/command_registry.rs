use std::collections::HashSet;

use kiana_core::slash_commands::builtin_slash_commands;
use kiana_session::command_registry::{HeadlessPolicy, command_registry};
use kiana_session::panel_commands::PANEL_COMMANDS;

#[test]
fn registry_covers_builtin_panel_and_queue() {
    let registry = command_registry();
    let lookup = |name| {
        registry
            .iter()
            .find(|command| command.name == name)
            .unwrap()
    };

    for builtin in builtin_slash_commands() {
        let registered = lookup(builtin.name.as_str());
        assert_eq!(registered.description, builtin.description);
        assert_eq!(registered.argument_hint, builtin.argument_hint.as_deref());
    }
    for panel in PANEL_COMMANDS {
        assert_eq!(lookup(panel.name).description, panel.description);
    }
    assert_eq!(lookup("queue").surface.as_str(), "tui");
    assert_eq!(lookup("queue").headless_policy, HeadlessPolicy::Unsupported);
    assert_eq!(lookup("agent").surface.as_str(), "tui");
    assert_eq!(lookup("agent").headless_policy, HeadlessPolicy::Unsupported);
    assert_eq!(lookup("doctor").headless_policy, HeadlessPolicy::Host);
    assert_eq!(lookup("review").headless_policy, HeadlessPolicy::Prompt);
    for name in ["status", "cost", "usage", "context", "autocompact", "work"] {
        let command = lookup(name);
        assert_eq!(command.surface.as_str(), "both");
        assert_eq!(command.headless_policy, HeadlessPolicy::Text);
    }
}

#[test]
fn registry_ids_and_aliases_are_unique_and_exclude_extensions() {
    let mut names = HashSet::new();
    for command in command_registry() {
        assert!(names.insert(command.name), "duplicate /{}", command.name);
        for alias in command.aliases {
            assert!(names.insert(alias), "duplicate /{alias}");
        }
    }
    assert!(names.contains("checkpoint"));
    assert!(!names.contains("mcp"));
    assert!(!names.contains("llama"));
}
