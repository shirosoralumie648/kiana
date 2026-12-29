//! `background.*` 设置：从原始 JSON 解析出后台任务的生效值，并对非法值给出诊断。

use serde_json::Value;

use super::diagnostics::SettingsDiagnostic;
use super::shell::{nonnegative_integer, warning};
use super::strict::FieldSchema;

pub(super) fn background_schema() -> FieldSchema {
    FieldSchema::object_open([
        ("maxConcurrency", FieldSchema::number()),
        ("model", FieldSchema::string()),
        ("retentionMs", FieldSchema::number()),
    ])
}

/// `background.model` 的取值：后台杂事使用的模型。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BackgroundModelSetting {
    /// 自动从当前服务商选择最便宜且够用的小模型，默认值。
    #[default]
    Auto,
    /// 关闭所有后台模型请求。
    Off,
    /// 用户指定的模型 id，只在当前服务商内解析。
    Model(String),
}

impl BackgroundModelSetting {
    /// 从设置字符串解析；`None` 表示无法识别。
    ///
    /// `"auto"`/`"off"` 不区分 ASCII 大小写；其他值按原样保留大小写作为模型 id，
    /// 但拒绝内部空白、控制字符和超过 256 字节的 id。
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("auto") {
            return Some(Self::Auto);
        }
        if trimmed.eq_ignore_ascii_case("off") {
            return Some(Self::Off);
        }
        if trimmed.is_empty() || trimmed.len() > 256 {
            return None;
        }
        if trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return None;
        }
        Some(Self::Model(trimmed.to_owned()))
    }

    /// 规范字符串形式：`"auto"`、`"off"` 或模型 id。
    pub fn as_str(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
            Self::Model(id) => id.as_str(),
        }
    }
}

/// 生效的 `background.*` 设置；非法字段已逐个回落为默认值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundSettings {
    /// `background.maxConcurrency`：同时运行的后台任务上限，至少为 1，默认 8。
    pub max_concurrency: u32,
    /// `background.model`：后台杂事使用的模型，默认自动选择。
    pub model: BackgroundModelSetting,
    /// `background.retentionMs`：已结束任务的保留时长，默认 7 天；0 表示不保留。
    pub retention_ms: u64,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self {
            max_concurrency: 8,
            model: BackgroundModelSetting::Auto,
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
            "model" => match value.as_str() {
                Some(raw) => match BackgroundModelSetting::parse(raw) {
                    Some(model) => settings.model = model,
                    None => diagnostics.push(warning(
                        "background.model must be \"auto\", \"off\", or a model id",
                    )),
                },
                None => diagnostics.push(warning("background.model must be a string")),
            },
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
