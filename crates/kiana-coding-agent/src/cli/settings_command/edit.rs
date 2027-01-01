//! 单键写入的结果和提示，只有成功提交的设置才报告无作用的键。

use kiana_config::settings::strict::{FieldKind, strict_settings_schema};
use kiana_config::settings::{
    FingerprintExpectation, PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsManager, SettingsScope,
    SettingsValueError,
};
use serde_json::{Value, json};

use super::{CommandError, Output, format_fingerprint};

pub(super) fn edit(
    settings: &SettingsManager,
    scope: Option<SettingsScope>,
    key: &str,
    value: Option<Value>,
    expected: &FingerprintExpectation,
    output: &Output,
) -> Result<Value, CommandError> {
    let scope = scope.unwrap_or(SettingsScope::Global);
    let result = match &value {
        Some(value) => settings.set_value(scope, key, value.clone(), expected),
        None => settings.unset_value(scope, key, expected),
    }
    .map_err(|error| edit_error(error, expected))?;
    if let Some(warning) = result.audit_warning {
        output.write_line_stderr(&warning);
    }
    let mut response = json!({
        "key": key,
        "value": value,
        "scope": scope.as_str(),
        "fingerprint": format_fingerprint(result.fingerprint.as_deref()),
        "modified": result.modified,
    });
    if let Some(value) = value {
        let mut warnings = Vec::new();
        for setting in kiana_config::settings::status::inactive_settings(key, &value) {
            let suggestion = setting
                .replacement
                .map_or_else(String::new, |key| format!("请改用 `{key}`。"));
            output.write_line_stderr(&format!(
                "这项现在没有作用：`{}`。{suggestion}",
                setting.path
            ));
            warnings.push(json!({
                "code": "inactive-setting",
                "key": setting.path,
                "replacement": setting.replacement,
            }));
        }
        if !warnings.is_empty() {
            if !safe_warning_value(key, &value) {
                response["value"] = Value::Null;
            }
            response["warnings"] = Value::Array(warnings);
        }
    }
    Ok(response)
}

// 保留脚本依赖的普通标量。字符串只回显设置表的固定选项，避免泄露自由文本。
fn safe_warning_value(key: &str, value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return value.is_boolean() || value.is_number();
    };
    let schema = strict_settings_schema();
    let Some(field) = key
        .split('.')
        .try_fold(&schema, |node, name| node.fields.get(name))
    else {
        return false;
    };
    let fixed =
        |kind: &FieldKind| matches!(kind, FieldKind::Enum(options) if options.contains(&text));
    match &field.kind {
        FieldKind::Union(variants) => variants.iter().any(|variant| fixed(&variant.kind)),
        kind => fixed(kind),
    }
}

fn edit_error(error: SettingsValueError, expected: &FingerprintExpectation) -> CommandError {
    if let Some(actual) = error.conflict_actual_fingerprint() {
        let expected = match expected {
            FingerprintExpectation::Sha256(hash) => Some(hash.as_str()),
            FingerprintExpectation::Any | FingerprintExpectation::Absent => None,
        };
        return CommandError::new(3, "config_conflict", error.message())
            .with_detail("expected", json!(format_fingerprint(expected)))
            .with_detail("actual", json!(format_fingerprint(actual)));
    }
    let message = error.message();
    let code = match message.split_once('：').map(|(code, _)| code) {
        Some("unknown-field") => "unknown-field",
        Some("invalid-type") => "invalid-type",
        Some("invalid-value") => "invalid-value",
        Some("deprecated-key") => "deprecated-key",
        Some("read-only") => "read-only",
        _ if message.contains("read-only or not a regular file") => "read-only",
        _ if message == PROJECT_NOT_TRUSTED_WRITE_MESSAGE => "project-not-trusted",
        _ => "io",
    };
    CommandError::new(1, code, format!("修改设置失败：{message}"))
}
