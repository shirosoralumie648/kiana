//! Deprecated settings forms handled by `settings::migrations`.
//!
//! `shellPath`/`shellCommandPrefix` 是 `shell.path`/`shell.commandPrefix` 的弃用别名：
//! 读取时仍兼容，写盘时迁移到规范键（WP05）。

use serde_json::Value;

use super::schema::SettingsInput;
use super::strict::FieldSchema;

/// A legacy settings path and its migration target.
#[derive(Debug, Clone, Copy)]
pub struct DeprecatedKey {
    pub path: &'static str,
    pub replacement: &'static str,
    pub note: &'static str,
}

/// Legacy paths recognized in raw settings before migration.
pub const DEPRECATED_KEYS: &[DeprecatedKey] = &[
    DeprecatedKey {
        path: "queueMode",
        replacement: "steeringMode",
        note: "Migration renames it to `steeringMode` when absent and retains the unused `queueMode` when an existing `steeringMode` takes precedence.",
    },
    DeprecatedKey {
        path: "websockets",
        replacement: "transport",
        note: "Migration maps `true` to `websocket` and `false` to `sse` when `transport` is absent and retains the unused `websockets` key when an existing `transport` takes precedence.",
    },
    DeprecatedKey {
        path: "retry.maxDelayMs",
        replacement: "retry.provider.maxRetryDelayMs",
        note: "Migration copies a number to `retry.provider.maxRetryDelayMs` when that key is absent or null, and always removes the old key.",
    },
    DeprecatedKey {
        path: "skills",
        replacement: "skills",
        note: "Migration moves `enableSkillCommands`, `activationTtlSeconds`, and `activationTtl` to their top-level settings when absent, and replaces `skills` with a nonempty `customDirectories` array or removes it.",
    },
    DeprecatedKey {
        path: "shellPath",
        replacement: "shell.path",
        note: "Migration moves the alias when `shell.path` is absent and removes it when `shell.path` is already set, provided `shell` is absent or an object.",
    },
    DeprecatedKey {
        path: "shellCommandPrefix",
        replacement: "shell.commandPrefix",
        note: "Migration moves the alias when `shell.commandPrefix` is absent and removes it when `shell.commandPrefix` is already set, provided `shell` is absent or an object.",
    },
];

/// Look up a dotted settings path and check whether its value uses the legacy form.
pub fn lookup(path: &str, value: &Value) -> Option<&'static DeprecatedKey> {
    DEPRECATED_KEYS
        .iter()
        .find(|key| key.path == path && (key.path != "skills" || value.is_object()))
}

impl DeprecatedKey {
    pub(super) fn input_schema(&self) -> FieldSchema {
        let mut segments = self.path.split('.');
        let mut schema = SettingsInput::field_schema(
            segments
                .next()
                .expect("split yields a first segment even for an empty path"),
        )
        .expect("schema for deprecated setting");
        for segment in segments {
            schema = schema
                .fields
                .remove(segment)
                .expect("schema for nested deprecated setting");
        }
        schema
    }
}

#[cfg(test)]
mod tests {
    use super::{DEPRECATED_KEYS, SettingsInput};
    use crate::settings::schema::Settings;

    #[test]
    fn deprecated_paths_and_replacements_are_declared() {
        for key in DEPRECATED_KEYS {
            let legacy_root = key.path.split('.').next().unwrap();
            assert!(SettingsInput::known_keys().contains(&legacy_root));
            key.input_schema();

            let mut segments = key.replacement.split('.');
            let root = segments.next().unwrap();
            assert!(Settings::known_keys().contains(&root));
            let mut schema = Settings::field_schema(root).unwrap();
            for segment in segments {
                schema = schema
                    .fields
                    .remove(segment)
                    .unwrap_or_else(|| panic!("missing segment {segment} in {}", key.replacement));
            }
        }
    }
}
