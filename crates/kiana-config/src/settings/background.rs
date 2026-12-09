//! `background.*` 设置：从原始 JSON 解析出后台任务的生效值，并对非法值给出诊断。

use serde_json::Value;

use super::diagnostics::SettingsDiagnostic;
use super::shell::{nonnegative_integer, warning};
use super::strict::FieldSchema;

pub(super) fn background_schema() -> FieldSchema {
    FieldSchema::object_open([
        ("maxConcurrency", FieldSchema::number()),
        ("retentionMs", FieldSchema::number()),
    ])
}

/// 生效的 `background.*` 设置；非法字段已逐个回落为默认值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundSettings {
    /// `background.maxConcurrency`：同时运行的后台任务上限，至少为 1，默认 8。
    pub max_concurrency: u32,
    /// `background.retentionMs`：已结束任务的保留时长，默认 7 天；0 表示不保留。
    pub retention_ms: u64,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self {
            max_concurrency: 8,
            retention_ms: 604_800_000,
        }
    }
}

pub(crate) fn parse_background_settings(
    raw: Option<&Value>,
) -> (BackgroundSettings, Vec<SettingsDiagnostic>) {
    let mut settings = BackgroundSettings::default();
    let Some(raw) = raw else {
        return (settings, Vec::new());
    };
    let Some(object) = raw.as_object() else {
        return (settings, vec![warning("background must be an object")]);
    };

    let mut diagnostics = Vec::new();
    for (key, value) in object {
        match key.as_str() {
            "maxConcurrency" => {
                match nonnegative_integer(value).and_then(|value| u32::try_from(value).ok()) {
                    Some(value) if value >= 1 => settings.max_concurrency = value,
                    _ => diagnostics.push(warning(
                        "background.maxConcurrency must be an integer between 1 and 4294967295",
                    )),
                }
            }
            "retentionMs" => match nonnegative_integer(value) {
                Some(value) => settings.retention_ms = value,
                None => diagnostics.push(warning(
                    "background.retentionMs must be a non-negative integer",
                )),
            },
            _ => diagnostics.push(warning(format!(
                "background.{key} is not a recognized setting"
            ))),
        }
    }
    (settings, diagnostics)
}
