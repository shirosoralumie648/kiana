//! Settings schema and allowlist parsing for hooks.

use indexmap::IndexMap;
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::{
    FieldSchema, FieldTypeSchema, SettingsSchemaError, closed_object, settings_object,
    validate_closed_schema,
};

pub(in crate::settings) const HOOK_TRUST_HASH_PATTERN: &str = "^[0-9a-f]{64}$";

pub(in crate::settings) fn is_hook_trust_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub(in crate::settings) fn normalized_hook_trust(value: &Value) -> Option<Value> {
    let mut hashes: Vec<_> = value
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|hash| is_hook_trust_hash(hash))
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    Some(serde_json::json!(hashes))
}

pub(in crate::settings) const HTTP_HOOK_ALLOWLIST_KEYS: [&str; 2] =
    ["allowedHttpHookUrls", "httpHookAllowedEnvVars"];

settings_object! {
    @object
    /// Alternative namespace for HTTP hook allowlists.
    pub struct HttpHookSecuritySettings [] {
        allowed_http_hook_urls: Vec<String> = "allowedHttpHookUrls",
        http_hook_allowed_env_vars: Vec<String> = "httpHookAllowedEnvVars",
    }
}

impl<'de> Deserialize<'de> for HttpHookSecuritySettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        validate_http_hook_security(&value).map_err(D::Error::custom)?;
        let Value::Object(fields) = value else {
            unreachable!("validated HTTP hook security settings are an object");
        };
        Ok(Self::from_map(fields.into_iter().collect()))
    }
}

pub(super) fn validate_http_hook_security(value: &Value) -> Result<(), SettingsSchemaError> {
    validate_closed_schema(
        value,
        &closed_object::<HttpHookSecuritySettings>(),
        "security",
    )
    .map_err(|(path, message)| SettingsSchemaError::new(path, message))
}

/// Read either spelling of an HTTP hook allowlist. Absence leaves the list
/// unrestricted, and an invalid shape is equivalent to an empty allowlist.
pub fn http_hook_allowlist(settings: &Value, key: &str) -> Option<Vec<String>> {
    let security = settings.get("security");
    if security.is_some_and(|value| !value.is_object()) {
        return Some(Vec::new());
    }
    let mut lists = [settings.get(key), security.and_then(|value| value.get(key))]
        .into_iter()
        .flatten()
        .map(|value| {
            value
                .as_array()
                .and_then(|values| values.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
                .unwrap_or_default()
        });
    let mut allowed = lists.next()?;
    if let Some(nested) = lists.next() {
        allowed.retain(|item| nested.contains(item));
    }
    Some(allowed.into_iter().map(str::to_owned).collect())
}
