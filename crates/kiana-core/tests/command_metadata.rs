use std::collections::BTreeSet;

use kiana_core::slash_commands::{
    CommandSurface, HeadlessPolicy, WORK_READ_SUBCOMMANDS, WORK_WRITE_SUBCOMMANDS,
    builtin_command_metadata, builtin_slash_commands, lookup_command_metadata,
};

#[test]
fn ids_unique_and_aliases_do_not_conflict() {
    let metadata = builtin_command_metadata();
    let mut ids = BTreeSet::new();
    for entry in metadata {
        assert!(
            ids.insert(entry.name),
            "duplicate command ID: {}",
            entry.name
        );
        assert_eq!(lookup_command_metadata(entry.name), Some(entry));
    }
    let mut aliases = BTreeSet::new();
    for entry in metadata {
        for alias in entry.aliases {
            assert!(!ids.contains(alias), "alias shadows command: {alias}");
            assert!(aliases.insert(*alias), "duplicate alias: {alias}");
            assert_eq!(lookup_command_metadata(alias), Some(entry));
        }
    }
    assert_eq!(aliases, BTreeSet::from(["checkpoint"]));
    assert_eq!(
        lookup_command_metadata("checkpoint"),
        lookup_command_metadata("rewind")
    );
}

#[test]
fn every_command_has_policy_and_surface() {
    let builtins = builtin_slash_commands();
    assert_eq!(builtins.len(), 48);
    let panels = BTreeSet::from([
        "agents",
        "charter",
        "context",
        "fleet",
        "flow",
        "permissions",
        "requirements",
        "restore",
        "sandbox",
        "tasks",
        "todos",
        "work",
        "workflow",
    ]);
    let mut expected: BTreeSet<_> = builtins
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert!(expected.is_disjoint(&panels));
    expected.extend(&panels);
    expected.insert("queue");
    expected.insert("agent");

    let metadata = builtin_command_metadata();
    let actual: BTreeSet<_> = metadata.iter().map(|entry| entry.name).collect();
    assert_eq!(actual, expected);
    for entry in metadata {
        let (policy, surface) = match entry.name {
            "skills" | "hooks" | "theme" | "agent" | "queue" | "rewind" | "undo" | "dream"
            | "charter" | "fleet" | "setup-github" => {
                (HeadlessPolicy::Unsupported, CommandSurface::Tui)
            }
            "doctor" => (HeadlessPolicy::Host, CommandSurface::Both),
            "help" | "status" | "cost" | "usage" | "autocompact" => {
                (HeadlessPolicy::Text, CommandSurface::Both)
            }
            panel if panels.contains(panel) => (HeadlessPolicy::Text, CommandSurface::Both),
            _ => (HeadlessPolicy::Prompt, CommandSurface::Both),
        };
        assert_eq!(entry.headless_policy, policy, "{}", entry.name);
        assert_eq!(entry.surface, surface, "{}", entry.name);
        assert_eq!(
            entry.is_panel,
            panels.contains(entry.name),
            "{}",
            entry.name
        );
    }
    assert_eq!(lookup_command_metadata("mcp"), None);
}

#[test]
fn builtin_wire_keys_and_order_match_the_existing_contract() {
    for command in builtin_slash_commands() {
        let value = serde_json::to_value(command).unwrap();
        let keys: Vec<_> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut expected = vec!["name", "description"];
        if command.argument_hint.is_some() {
            expected.push("argumentHint");
        }
        assert_eq!(keys, expected, "{}", command.name);
    }
}

#[test]
fn work_read_and_write_subcommands_are_disjoint_and_unique() {
    let read: BTreeSet<_> = WORK_READ_SUBCOMMANDS.iter().collect();
    let write: BTreeSet<_> = WORK_WRITE_SUBCOMMANDS.iter().collect();
    assert_eq!(read.len(), WORK_READ_SUBCOMMANDS.len());
    assert_eq!(write.len(), WORK_WRITE_SUBCOMMANDS.len());
    assert!(read.is_disjoint(&write));
}
