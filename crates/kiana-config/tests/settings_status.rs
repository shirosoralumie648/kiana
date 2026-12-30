//! 检查无作用设置清单与 schema 的一致性。

use kiana_config::settings::status::{INACTIVE_SETTINGS, inactive_settings};
use kiana_config::settings::strict::{FieldKind, FieldSchema, strict_settings_schema};
use serde_json::json;
use std::collections::BTreeSet;

/// 递归遍历严格 schema，收集所有叶子点分路径。
/// `FieldKind::Object` / `RequiredObject` 且有字段时继续下钻，其它（含 `Record`、`Array`）都算叶子。
fn schema_leaf_paths() -> BTreeSet<String> {
    fn walk(schema: &FieldSchema, prefix: &str, out: &mut BTreeSet<String>) {
        let is_object = matches!(
            &schema.kind,
            FieldKind::Object | FieldKind::RequiredObject(_)
        );
        if is_object && !schema.fields.is_empty() {
            for (key, child) in &schema.fields {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                walk(child, &path, out);
            }
        } else {
            out.insert(prefix.to_owned());
        }
    }

    let schema = strict_settings_schema();
    let mut leaves = BTreeSet::new();
    walk(&schema, "", &mut leaves);
    leaves
}

#[test]
fn inactive_entries_are_schema_leaves() {
    let leaves = schema_leaf_paths();
    let mut seen = BTreeSet::new();
    for setting in INACTIVE_SETTINGS {
        assert!(
            leaves.contains(setting.path),
            "INACTIVE_SETTINGS 的 `{}` 已不在严格 schema 的叶子集合里；删键时要同步删名单",
            setting.path
        );
        assert!(
            seen.insert(setting.path),
            "INACTIVE_SETTINGS 有重复项：{}",
            setting.path
        );
        if let Some(replacement) = setting.replacement {
            assert!(
                leaves.contains(replacement),
                "`{}` 的替代设置 `{replacement}` 不在 schema 叶子集合里",
                setting.path
            );
        }
    }
}

#[test]
fn match_only_the_supplied_schema_paths() {
    let value = json!({
        "statusLine": {"type": "items", "command": "private-marker"},
        "diff.wordLevel": true,
        "terminalTitle": {"enabled": true, "template": "private-marker"},
        "showCacheMissNotices": true,
        "ui": {"locale": "en", "notify": "off", "thinking": "hidden"}
    });
    let paths = |prefix: &str, input: &serde_json::Value| {
        inactive_settings(prefix, input)
            .map(|setting| setting.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        paths("", &value),
        [
            "statusLine.command",
            "statusLine.type",
            "terminalTitle.template"
        ]
    );
    assert_eq!(
        paths("statusLine", &value["statusLine"]),
        ["statusLine.command", "statusLine.type"]
    );
    assert!(paths("status", &value["statusLine"]).is_empty());
    for setting in INACTIVE_SETTINGS {
        assert_eq!(paths(setting.path, &json!(false)), [setting.path]);
        if let Some(replacement) = setting.replacement {
            assert!(paths(replacement, &json!(false)).is_empty());
        }
    }
}
