//! 密钥识别、字段脱敏与错误文案清理。
//!
//! 规则：`${VAR}` 环境变量引用和 `!cmd` 命令型值不算密钥；疑似密钥只记录字段名，
//! 不把值写进任何清单、状态、暂存文件或错误文案。

use serde_json::Value;

pub fn is_env_ref(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with("${")
        && trimmed.ends_with('}')
        && trimmed.len() > 3
        && !trimmed[2..trimmed.len() - 1].contains('}')
}

pub fn is_command_value(value: &str) -> bool {
    value.trim_start().starts_with('!')
}

pub fn is_secret_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    const WORDS: &[&str] = &[
        "apikey",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "authorization",
        "privatekey",
        "accesskey",
        "sessionkey",
    ];
    WORDS.iter().any(|word| normalized.contains(word))
}

pub fn value_looks_secret(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || is_env_ref(trimmed) || is_command_value(trimmed) {
        return false;
    }
    if let Some(rest) = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .or_else(|| trimmed.strip_prefix("Basic "))
        .or_else(|| trimmed.strip_prefix("basic "))
    {
        let rest = rest.trim();
        return !rest.is_empty() && !is_env_ref(rest) && !is_command_value(rest);
    }
    let lower = trimmed.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "akia",
        "token=",
        "password=",
        "passwd=",
        "secret=",
        "api_key=",
        "apikey=",
        "access_token=",
    ];
    if PATTERNS.iter().any(|pattern| lower.contains(pattern)) {
        return true;
    }
    if trimmed.contains("-----BEGIN") && trimmed.contains("PRIVATE KEY-----") {
        return true;
    }
    false
}

/// `Bearer ${VAR}`、`Basic ${VAR}` 这类带前缀的环境变量或命令引用不算密钥。
pub fn is_wrapped_ref(value: &str) -> bool {
    let trimmed = value.trim();
    let rest = ["Bearer ", "bearer ", "Basic ", "basic "]
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix));
    match rest {
        Some(rest) => {
            let rest = rest.trim();
            is_env_ref(rest) || is_command_value(rest)
        }
        None => false,
    }
}

pub fn field_is_secret(key: &str, value: &str) -> bool {
    if is_env_ref(value) || is_command_value(value) || is_wrapped_ref(value) {
        return false;
    }
    is_secret_key(key) || value_looks_secret(value)
}

/// 在自由文本（指令、规则、提示词、技能文件）里寻找疑似密钥。
pub fn text_has_secret(text: &str) -> bool {
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY-----") {
        return true;
    }
    const TOKENS: &[&str] = &[
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AKIA",
    ];
    if TOKENS.iter().any(|token| text.contains(token)) {
        return true;
    }
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        for key in [
            "token=",
            "password=",
            "passwd=",
            "api_key=",
            "apikey=",
            "secret=",
            "access_token=",
        ] {
            if let Some(pos) = lower.find(key) {
                let rest = line[pos + key.len()..].trim_start();
                if !rest.is_empty() && !rest.starts_with("${") && !rest.starts_with('!') {
                    return true;
                }
            }
        }
        for key in ["bearer ", "basic "] {
            if let Some(pos) = lower.find(key) {
                let rest = line[pos + key.len()..].trim_start();
                if !rest.is_empty() && !rest.starts_with("${") && !rest.starts_with('!') {
                    return true;
                }
            }
        }
    }
    false
}

pub fn dedupe_keys(keys: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for key in keys {
        if !key.is_empty() && !out.contains(&key) {
            out.push(key);
        }
    }
    out.sort();
    out
}

/// 递归收集对象里的疑似密钥值，供错误文案替换使用；收集到的值不会再被输出。
pub fn collect_secret_values(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                collect_with_key(Some(key), child, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_with_key(None, child, out);
            }
        }
        _ => {}
    }
}

fn collect_with_key(key: Option<&str>, value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if let Some(key) = key {
                if field_is_secret(key, text) {
                    out.push(text.clone());
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_with_key(key, child, out);
            }
        }
        Value::Object(map) => {
            for (child_key, child) in map {
                if let Some(parent) = key {
                    if is_secret_key(parent) && child.is_string() {
                        if let Some(text) = child.as_str() {
                            if !is_env_ref(text) && !is_command_value(text) && !is_wrapped_ref(text)
                            {
                                out.push(text.to_string());
                            }
                        }
                    }
                }
                collect_with_key(Some(child_key), child, out);
            }
        }
        _ => {}
    }
}

pub fn sanitize_message(message: &str, secrets: &[String]) -> String {
    let mut out = message.to_string();
    let mut unique: Vec<&String> = secrets.iter().filter(|value| value.len() >= 4).collect();
    unique.sort_by_key(|value| std::cmp::Reverse(value.len()));
    unique.dedup();
    for secret in unique {
        out = out.replace(secret, "***");
    }
    out
}

/// 判断任意 JSON 值里是否出现疑似密钥（只看键名与值形态）。
pub fn json_has_secret(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, child)| match child {
            Value::String(text) => field_is_secret(key, text),
            _ if is_secret_key(key) && !child.is_null() => true,
            _ => json_has_secret(child),
        }),
        Value::Array(items) => items.iter().any(json_has_secret),
        Value::String(text) => value_looks_secret(text),
        _ => false,
    }
}
