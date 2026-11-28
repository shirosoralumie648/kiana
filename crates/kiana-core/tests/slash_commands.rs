//! `core/slash-commands.ts` 的公开 API 测试（TS 无对应测试文件，按 `ARCHITECTURE.md` §4.8 第 9 条新写）。
//!
//! 28 项表由 `tests/fixtures/builtin_slash_commands.json` 的 25 项与 `config`、`doctor`、`plan`
//! 三个原生扩展组成。fixture 是 TS 参考实现的 24 项 `BUILTIN_SLASH_COMMANDS` 加 `diff`
//! 的逐字节金样，保留名称、描述、参数提示与顺序。`diff` 排在 `session` 与 `changelog` 之间。
//!
//! TS: `packages/coding-agent/src/core/slash-commands.ts`。

use kiana_core::slash_commands::{
    BUILTIN_SLASH_COMMANDS, BuiltinSlashCommand, SlashCommandInfo, SlashCommandSource,
    builtin_slash_commands,
};
use kiana_core::source_info::{SourceInfo, SourceOrigin, SourceScope};
use serde::Deserialize;
use serde_json::json;

const FIXTURE: &str = include_str!("fixtures/builtin_slash_commands.json");

#[test]
fn builtin_table_matches_the_ts_golden_fixture() {
    let mut expected: Vec<BuiltinSlashCommand> =
        Vec::deserialize(kiana_json::parse(FIXTURE).expect("fixture JSON"))
            .expect("fixture is a BuiltinSlashCommand array");
    assert_eq!(expected.len(), 25, "fixture 是 TS 金样，保持 25 项不动");
    let native = [
        (
            "settings",
            json!({"name": "doctor", "description": "Run read-only environment diagnostics"}),
        ),
        (
            "settings",
            json!({"name": "config", "description": "Open the configuration panel (same as /settings)"}),
        ),
        (
            "hotkeys",
            json!({
                "name": "plan",
                "description": "Enter, inspect, approve, or exit plan mode",
                "argumentHint": "[prompt|status|edit|approve|off]"
            }),
        ),
    ];
    for (after, value) in native {
        let index = expected
            .iter()
            .position(|command| command.name == after)
            .unwrap();
        expected.insert(
            index + 1,
            BuiltinSlashCommand::deserialize(value).expect("native command"),
        );
    }
    assert_eq!(expected.len(), 28);
    assert_eq!(&*BUILTIN_SLASH_COMMANDS, &expected);
    assert_eq!(builtin_slash_commands(), expected.as_slice());
}

#[test]
fn serialization_round_trips_the_fixture() {
    let fixture: serde_json::Value = kiana_json::parse(FIXTURE).expect("fixture");
    let mut serialized = serde_json::to_value(&*BUILTIN_SLASH_COMMANDS).expect("serialize");
    let array = serialized.as_array_mut().expect("array of commands");
    assert_eq!(array.len(), 28);
    assert_eq!(array[0]["name"], "settings");
    assert_eq!(array[1]["name"], "config");
    assert_eq!(array[2]["name"], "doctor");
    let hotkeys = array
        .iter()
        .position(|command| command["name"] == "hotkeys")
        .unwrap();
    assert_eq!(array[hotkeys + 1]["name"], "plan");
    array.retain(|command| !matches!(command["name"].as_str(), Some("config" | "doctor" | "plan")));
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
        serde_json::to_string(&info).expect("serialize"),
        concat!(
            r#"{"name":"review","description":"Review the changes","source":"extension","#,
            r#""sourceInfo":{"path":"/x/ext.ts","source":"local","scope":"user","origin":"top-level"}}"#
        )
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
