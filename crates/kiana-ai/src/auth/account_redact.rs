//! 账号密钥脱敏（#578）。
//!
//! 收集已知凭据里的原始密钥值，并对文本、检查点和摘要中的密钥样式做替换。`Debug` 不打印密钥。

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use indexmap::IndexMap;
use regex::Regex;

use crate::auth::types::Credential;

/// 脱敏后的占位文本。
pub const REDACTED: &str = "[已脱敏]";

/// 取互斥锁；中毒时取回内部值继续。
fn lock_state<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 判断字段名是否像密钥字段。
fn is_secret_field_name(name: &str) -> bool {
    let compact: String = name
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        compact.as_str(),
        "key"
            | "apikey"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "secret"
            | "clientsecret"
            | "password"
            | "authorization"
            | "access"
            | "refresh"
            | "credential"
    ) || compact.ends_with("apikey")
        || compact.ends_with("token")
        || compact.ends_with("secret")
        || compact.ends_with("password")
}

fn collect_extra_secrets(extra: &IndexMap<String, serde_json::Value>, out: &mut Vec<String>) {
    for (key, value) in extra {
        if !is_secret_field_name(key) {
            continue;
        }
        if let Some(text) = value.as_str() {
            out.push(text.to_string());
        }
    }
}

/// 取出凭据里的原始密钥值，仅用于脱敏器内部登记。
fn credential_secret_values(credential: &Credential) -> Vec<String> {
    let mut secrets = Vec::new();
    match credential {
        Credential::ApiKey(api_key) => {
            if let Some(key) = api_key.key.as_deref() {
                secrets.push(key.to_string());
            }
            if let Some(env) = api_key.env.as_ref() {
                for (name, value) in env {
                    if is_secret_field_name(name) {
                        secrets.push(value.clone());
                    }
                }
            }
            collect_extra_secrets(&api_key.extra, &mut secrets);
        }
        Credential::OAuth(oauth) => {
            secrets.push(oauth.access.clone());
            secrets.push(oauth.refresh.clone());
            collect_extra_secrets(&oauth.extra, &mut secrets);
        }
    }
    secrets
}

/// 密钥脱敏器。`Debug` 不打印任何密钥。
#[derive(Clone, Default)]
pub struct SecretRedactor {
    secrets: Arc<Mutex<Vec<String>>>,
}

impl fmt::Debug for SecretRedactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretRedactor")
            .field("secret_count", &self.secret_count())
            .finish()
    }
}

impl SecretRedactor {
    /// 新建空脱敏器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个原始密钥值。
    pub fn add_secret(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 4 {
            return;
        }
        let mut guard = lock_state(&self.secrets);
        if !guard.iter().any(|existing| existing == trimmed) {
            guard.push(trimmed.to_string());
        }
    }

    /// 登记一条凭据中的密钥值。
    pub fn add_credential(&self, credential: &Credential) {
        for secret in credential_secret_values(credential) {
            self.add_secret(&secret);
        }
    }

    /// 已登记的密钥数量。
    pub fn secret_count(&self) -> usize {
        lock_state(&self.secrets).len()
    }

    /// 把文本里的已知密钥和常见密钥样式替换掉。
    pub fn redact_text(&self, text: &str) -> String {
        let mut secrets = lock_state(&self.secrets).clone();
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let mut output = text.to_string();
        for secret in secrets {
            if !secret.is_empty() {
                output = output.replace(&secret, REDACTED);
            }
        }
        static BEARER: OnceLock<Regex> = OnceLock::new();
        let bearer = BEARER
            .get_or_init(|| Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=\-]+").expect("有效正则"));
        output = bearer.replace_all(&output, "Bearer [已脱敏]").into_owned();
        for pattern in [
            r"sk-[A-Za-z0-9_\-]{6,}",
            r"sk_(?:live|test)_[A-Za-z0-9]{6,}",
            r"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{10,}",
            r"xox[baprs]-[A-Za-z0-9\-]{10,}",
            r"AIza[0-9A-Za-z_\-]{20,}",
        ] {
            if let Ok(regex) = Regex::new(pattern) {
                output = regex.replace_all(&output, REDACTED).into_owned();
            }
        }
        output
    }

    /// 递归脱敏 JSON 值；密钥字段名整体替换，其余字符串做文本脱敏。
    pub fn redact_value(&self, value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut output = serde_json::Map::new();
                for (key, val) in map {
                    if is_secret_field_name(key) {
                        output.insert(key.clone(), serde_json::Value::String(REDACTED.into()));
                    } else {
                        output.insert(key.clone(), self.redact_value(val));
                    }
                }
                serde_json::Value::Object(output)
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(|item| self.redact_value(item)).collect())
            }
            serde_json::Value::String(text) => serde_json::Value::String(self.redact_text(text)),
            other => other.clone(),
        }
    }

    /// 脱敏检查点。
    pub fn redact_checkpoint(&self, value: &serde_json::Value) -> serde_json::Value {
        self.redact_value(value)
    }
}
