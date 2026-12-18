//! `core/slash-commands.ts` 的公开 API 测试（TS 无对应测试文件，按 `docs/wiki/reference/ARCHITECTURE.md` §4.8 第 9 条新写）。
//!
//! `tests/fixtures/builtin_slash_commands.json` 固定内置命令的名称、描述、参数提示与顺序，
//! 包括 TS 参考实现的 24 项、`config`、`doctor`、`diff`、`plan`、`memory`、`fast`、四个 WP14/WP19 命令、六个 WP20 集成命令及新增的 WP15 内置命令（`agents`/`context` 归属面板表 `PANEL_COMMANDS`）。
//!
//! TS: `packages/coding-agent/src/core/slash-commands.ts`。

use kiana_core::slash_commands::{
    BUILTIN_SLASH_COMMANDS, BuiltinSlashCommand, SlashCommandInfo, SlashCommandSource,
    builtin_slash_commands, canonical_slash_command_name,
};
use kiana_core::source_info::{SourceInfo, SourceOrigin, SourceScope};
use serde::Deserialize;
use serde_json::json;

const FIXTURE: &str = include_str!("fixtures/builtin_slash_commands.json");

#[test]
fn builtin_table_matches_the_ts_golden_fixture() {
    let expected: Vec<BuiltinSlashCommand> =
        Vec::deserialize(kiana_json::parse(FIXTURE).expect("fixture JSON"))
            .expect("fixture is a BuiltinSlashCommand array");
    assert_eq!(expected.len(), 50);
    assert_eq!(&*BUILTIN_SLASH_COMMANDS, &expected);
    assert_eq!(builtin_slash_commands(), expected.as_slice());
}

#[test]
fn serialization_round_trips_the_fixture() {
    let fixture: serde_json::Value = kiana_json::parse(FIXTURE).expect("fixture");
    let serialized = serde_json::to_value(&*BUILTIN_SLASH_COMMANDS).expect("serialize");
    assert_eq!(serialized.as_array().expect("array of commands").len(), 50);
    assert_eq!(serialized, fixture);
}

#[test]
fn quit_description_uses_app_name_at_runtime() {
    let quit = builtin_slash_commands()
        .iter()
        .find(|command| command.name == "quit")
        .expect("quit is built in");
    assert_eq!(
        quit.description,
        format!("Quit {}", kiana_core::config::APP_NAME)
    );
    assert_eq!(quit.description, "Quit kiana");
}

#[test]
fn docs_only_commands_are_not_in_the_table() {
    // docs/slash-commands.md lists /llama and /mcp, but they are registered by extensions.
    assert!(
        builtin_slash_commands()
            .iter()
            .all(|command| command.name != "llama" && command.name != "mcp")
    );
}

#[test]
fn slash_command_info_serializes_source_info_camel_case() {
    let info = SlashCommandInfo {
        name: "review".into(),
        description: Some("Review the changes".into()),
        source: SlashCommandSource::Extension,
        source_info: SourceInfo {
            path: "/x/ext.ts".into(),
            source: "local".into(),
            scope: SourceScope::User,
            origin: SourceOrigin::TopLevel,
            base_dir: None,
        },
    };
    assert_eq!(
        serde_json::to_value(&info).expect("serialize"),
        json!({
            "name": "review",
            "description": "Review the changes",
            "source": "extension",
            "sourceInfo": {
                "path": "/x/ext.ts",
                "source": "local",
                "scope": "user",
                "origin": "top-level"
            }
        })
    );

    let without_description = SlashCommandInfo {
        description: None,
        ..info
    };
    let value = serde_json::to_value(&without_description).expect("serialize");
    assert_eq!(
        value,
        json!({
            "name": "review",
            "source": "extension",
            "sourceInfo": {
                "path": "/x/ext.ts",
                "source": "local",
                "scope": "user",
                "origin": "top-level"
            }
        })
    );
}

#[test]
fn slash_command_source_uses_the_ts_literals() {
    for (source, literal) in [
        (SlashCommandSource::Extension, "extension"),
        (SlashCommandSource::Prompt, "prompt"),
        (SlashCommandSource::Skill, "skill"),
    ] {
        assert_eq!(
            serde_json::to_value(source).expect("serialize"),
            json!(literal)
        );
    }
}

#[test]
fn stats_registered() {
    let names: Vec<_> = builtin_slash_commands()
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert!(
        names
            .windows(3)
            .any(|names| names == ["diff", "stats", "release-notes"])
    );
    assert!(builtin_slash_commands().iter().any(|command| {
        command.name == "stats"
            && command
                .argument_hint
                .as_deref()
                .unwrap_or("")
                .contains("--json")
    }));
}

#[test]
fn checkpoint_alias_uses_the_rewind_entry() {
    assert_eq!(canonical_slash_command_name("checkpoint"), "rewind");
    assert_eq!(canonical_slash_command_name("unknown"), "unknown");
    assert!(
        !builtin_slash_commands()
            .iter()
            .any(|command| command.name == "checkpoint")
    );
}
