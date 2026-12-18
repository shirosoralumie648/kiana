//! 检查点分键路径和目标值，在候选设置上应用编辑，供提交前验证。

use std::path::Path;

use serde_json::Value;

use super::load_policy::READ_ONLY_SETTINGS_MESSAGE;
use super::manager_types::{PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsValueError};
use super::strict;

/// 解析单键命令共用的点分路径，反斜杠可以转义点和反斜杠本身。
pub fn split_settings_key_path(path: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut chars = path.chars();
    while let Some(character) = chars.next() {
        match character {
            '.' if segment.is_empty() => return None,
            '.' => segments.push(std::mem::take(&mut segment)),
            '\\' => match chars.next()? {
                escaped @ ('.' | '\\') => segment.push(escaped),
                _ => return None,
            },
            _ => segment.push(character),
        }
    }
    if segment.is_empty() {
        return None;
    }
    segments.push(segment);
    Some(segments)
}

pub(super) fn settings_value_at<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| match value {
        Value::Array(items) => {
            let index = key.parse::<usize>().ok()?;
            if key != &index.to_string() {
                return None;
            }
            items.get(index)
        }
        _ => value.get(key),
    })
}

pub(super) fn edit_settings_key(
    root: &mut Value,
    path: &[String],
    value: Option<&Value>,
) -> Result<(), SettingsValueError> {
    let (key, parents) = path.split_last().expect("settings key path is not empty");
    let mut current = root;
    for parent in parents {
        let object = current
            .as_object_mut()
            .ok_or_else(invalid_settings_parent)?;
        current = object
            .entry(parent.clone())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
    }
    let object = current
        .as_object_mut()
        .ok_or_else(invalid_settings_parent)?;
    if let Some(value) = value {
        object.insert(key.clone(), value.clone());
    } else {
        object.shift_remove(key);
    }
    Ok(())
}

fn invalid_settings_parent() -> SettingsValueError {
    SettingsValueError::new("invalid-type：设置键的上级不是 JSON 对象。建议先修正上级设置。")
}

pub(super) fn audit_rejection_reason(message: &str) -> Option<&'static str> {
    match message {
        READ_ONLY_SETTINGS_MESSAGE => Some("read-only"),
        PROJECT_NOT_TRUSTED_WRITE_MESSAGE => Some("project-not-trusted"),
        _ => match message.split_once('：')?.0 {
            "unknown-field" => Some("unknown-field"),
            "invalid-type" => Some("invalid-type"),
            "invalid-value" => Some("invalid-value"),
            "deprecated-key" => Some("deprecated-key"),
            "read-only" => Some("read-only"),
            _ => None,
        },
    }
}

pub(super) fn validate_settings_key(
    path: &[String],
    value: &Value,
) -> Result<(), SettingsValueError> {
    let schema = strict::strict_settings_schema();
    let input = path.iter().rev().fold(value.clone(), |value, key| {
        Value::Object(serde_json::Map::from_iter([(key.clone(), value)]))
    });
    let text = kiana_json::stringify(&input);
    let diagnostics =
        strict::validate_strict_settings(Path::new("<input>"), &text, &input, &schema);
    let Some(diagnostic) = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind != strict::StrictDiagnosticKind::DeprecatedKey)
        .or_else(|| diagnostics.first())
    else {
        return Ok(());
    };

    use strict::StrictDiagnosticKind::{DeprecatedKey, InvalidType, InvalidValue, UnknownField};
    let suggestion = diagnostic.suggestion.as_deref();
    let reason = match diagnostic.kind {
        UnknownField => "未知设置键",
        DeprecatedKey => "设置键或值已弃用",
        InvalidType => "设置值的 JSON 类型无效",
        _ => "设置值不符合约束",
    };
    let suggestion = match (diagnostic.kind, suggestion) {
        (UnknownField | DeprecatedKey, Some(key)) => format!("建议使用 `{key}`。"),
        (UnknownField, None) => "建议核对设置键的拼写。".to_owned(),
        (InvalidType, _) if diagnostic.key_path == "theme" => {
            r#"建议使用 JSON 字符串，例如 "dark"。"#.to_owned()
        }
        (InvalidType, _) => "建议按设置架构要求的 JSON 类型填写。".to_owned(),
        (InvalidValue, Some(tip)) if tip.starts_with("expected one of ") => {
            format!("建议从以下值中选择：{}。", &tip["expected one of ".len()..])
        }
        _ => "建议核对设置架构中此项的取值要求。".to_owned(),
    };
    Err(SettingsValueError::new(format!(
        "{}：{reason} `{}`。{suggestion}",
        diagnostic.code, diagnostic.key_path
    )))
}
