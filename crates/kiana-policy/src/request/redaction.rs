//! Remote previews inspect the full request. Only audit summaries may truncate it.
use super::{PermissionRequest, Value, shorten_command};

impl PermissionRequest {
    /// Check the complete call before forwarding an approval preview. The
    /// audit summary deliberately truncates strings and arrays. A credential
    /// after that truncation point still makes a preview unsafe.
    pub fn contains_sensitive_arguments(&self) -> bool {
        fn sensitive(value: &Value, depth: u8) -> bool {
            depth > 32
                || match value {
                    Value::Object(map) => map
                        .iter()
                        .any(|(key, item)| is_sensitive_key(key) || sensitive(item, depth + 1)),
                    Value::Array(items) => items.iter().any(|item| sensitive(item, depth + 1)),
                    Value::String(text) => redact_secret_words(text).contains("[redacted]"),
                    _ => false,
                }
        }
        sensitive(&self.args, 0)
            || self.shell.as_ref().is_some_and(|shell| {
                shell.subcommands.iter().any(|segment| {
                    redact_secret_words(&segment.words.join(" ")).contains("[redacted]")
                })
            })
    }

    /// 审计事件里的参数摘要：敏感键与常见 `key=value`/`--flag value` 形式会被脱敏。
    ///
    /// 不是完整的安全边界：审批 UI 仍会显示真实命令，用户需要自己判断。这里的目的是保证
    /// 事件流/审计日志里不会出现 token、密码等明文。
    pub fn redacted_args_summary(&self) -> String {
        let value = redact_json(&self.args, 0);
        let text = kiana_json::js_object::stringify(&value);
        shorten_command(&redact_secret_words(&text), 400)
    }
}

/// 事件摘要用的 JSON 脱敏：敏感键整体替换，深层/超长结构截断。
fn redact_json(value: &Value, depth: u8) -> Value {
    if depth > 6 {
        return Value::String("…".to_string());
    }
    match value {
        Value::Object(map) => {
            let mut redacted = serde_json::Map::new();
            for (key, value) in map {
                if is_sensitive_key(key) {
                    redacted.insert(key.clone(), Value::String("[redacted]".to_string()));
                } else {
                    redacted.insert(key.clone(), redact_json(value, depth + 1));
                }
            }
            Value::Object(redacted)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(16)
                .map(|item| redact_json(item, depth + 1))
                .collect(),
        ),
        Value::String(text) => Value::String(shorten_command(&redact_secret_words(text), 200)),
        other => other.clone(),
    }
}

/// 键名是否像 secret。
fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
        "credential",
        "cookie",
        "private_key",
        "private-key",
        "access_key",
        "access-key",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

/// 对字符串里的常见 secret 形式做脱敏：
///
/// - `--password secret` / `--token=secret` / `api_key: secret`；
/// - `Authorization: Bearer <token>`；
/// - 独立单词 `Bearer <token>`。
pub(super) fn redact_secret_words(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>();
    let mut output: Vec<String> = Vec::with_capacity(words.len());
    let mut redact_next = false;
    for word in words {
        if redact_next {
            output.push("[redacted]".to_string());
            redact_next = false;
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if lower == "bearer" || lower.ends_with("bearer") {
            output.push(word.to_string());
            redact_next = true;
            continue;
        }
        if let Some((key, _value)) = word.split_once('=')
            && is_sensitive_key(key.trim_start_matches('-'))
        {
            output.push(format!("{key}=[redacted]"));
            continue;
        }
        if let Some((key, _value)) = word.split_once(':')
            && is_sensitive_key(key.trim_start_matches('-'))
        {
            output.push(format!("{key}:[redacted]"));
            continue;
        }
        if lower.starts_with("--") && is_sensitive_key(lower.trim_start_matches('-')) {
            output.push(word.to_string());
            redact_next = true;
            continue;
        }
        output.push(word.to_string());
    }
    // 保留原有空白形态不重要：这是事件摘要，不是可执行命令。
    output.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn approval_review_scans_past_audit_truncation_and_shell_quoting() {
        for args in [
            json!({"command":format!("echo {} --token value", "a".repeat(400))}),
            json!({"command":"echo '--password' 'value'"}),
            json!({"nested":[{"api_key":"value"}]}),
        ] {
            assert!(
                PermissionRequest::from_tool_call("bash", &args, "/workspace")
                    .contains_sensitive_arguments()
            );
        }
        let plain =
            PermissionRequest::from_tool_call("bash", &json!({"command":"echo ok"}), "/workspace");
        assert!(!plain.contains_sensitive_arguments());
    }
}
