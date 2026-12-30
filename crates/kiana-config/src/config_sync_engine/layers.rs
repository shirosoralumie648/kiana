//! Classify and validate preference data at the account/device boundary.

use std::sync::LazyLock;

use kiana_core::artifact_store::redact_secrets;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ConfigSyncError;
use super::wire_integer::MAX_SAFE;
use crate::cloud_sync::{ConfigLayer, classify_setting_key};
use crate::models::resolver::parse_thinking_level;

/// Allowlisted account preferences, validated on construction and deserialization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct PortableAccountSettings(Map<String, Value>);

impl PortableAccountSettings {
    pub fn from_value(value: Value) -> Result<Self, ConfigSyncError> {
        let Value::Object(mut object) = value else {
            return Err(ConfigSyncError::ExpectedObject);
        };
        if object.iter().all(|(key, value)| {
            if split_section(key) {
                value.as_object().is_some_and(|children| {
                    !children.is_empty()
                        && children
                            .iter()
                            .all(|(child, value)| allowed_field(&format!("{key}.{child}"), value))
                })
            } else {
                !key.contains('.') && allowed_field(key, value)
            }
        }) {
            normalize_numbers(&mut object);
            Ok(Self(object))
        } else {
            Err(ConfigSyncError::NonPortableSetting)
        }
    }

    pub fn as_object(&self) -> &Map<String, Value> {
        &self.0
    }
}

impl TryFrom<Value> for PortableAccountSettings {
    type Error = ConfigSyncError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        Self::from_value(value)
    }
}

/// Settings for local paths, proxies, toolchains and remote-control ceilings.
/// Unknown and rejected account preferences are also retained here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineLocalSettings(Map<String, Value>);

impl MachineLocalSettings {
    pub fn from_value(value: Value) -> Result<Self, ConfigSyncError> {
        match value {
            Value::Object(object) => Ok(Self(object)),
            _ => Err(ConfigSyncError::ExpectedObject),
        }
    }

    pub fn as_object(&self) -> &Map<String, Value> {
        &self.0
    }
}

/// Preserve every field of a settings object, routing unknown or unsafe values locally.
pub fn split_settings_layers(settings: &Value) -> (PortableAccountSettings, MachineLocalSettings) {
    let mut portable = Map::new();
    let mut local = Map::new();
    for (key, value) in settings.as_object().into_iter().flatten() {
        if split_section(key)
            && let Some(children) = value.as_object()
            && !children.is_empty()
        {
            let (shared, device): (Map<_, _>, Map<_, _>) = children
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .partition(|(child, value)| allowed_field(&format!("{key}.{child}"), value));
            if !shared.is_empty() {
                portable.insert(key.clone(), Value::Object(shared));
            }
            if !device.is_empty() {
                local.insert(key.clone(), Value::Object(device));
            }
        } else if !key.contains('.') && allowed_field(key, value) {
            portable.insert(key.clone(), value.clone());
        } else {
            local.insert(key.clone(), value.clone());
        }
    }
    normalize_numbers(&mut portable);
    (
        PortableAccountSettings(portable),
        MachineLocalSettings(local),
    )
}

/// Local values win. `ui` and `markdown` apply that precedence per child.
pub fn merge_effective_settings(
    portable: &PortableAccountSettings,
    local: &MachineLocalSettings,
) -> Value {
    let mut effective = portable.0.clone();
    for (key, value) in &local.0 {
        if split_section(key)
            && let (Some(Value::Object(base)), Value::Object(overrides)) =
                (effective.get_mut(key), value)
        {
            base.extend(overrides.clone());
        } else {
            effective.insert(key.clone(), value.clone());
        }
    }
    Value::Object(effective)
}

pub(super) fn split_section(key: &str) -> bool {
    matches!(key, "ui" | "markdown")
}

fn allowed_field(key: &str, value: &Value) -> bool {
    match key {
        key if classify_setting_key(key) != ConfigLayer::PortableProfile => false,
        "telemetryPrivacyTier" => matches!(
            value.as_str(),
            Some("off" | "essential" | "diagnostics" | "full")
        ),
        // This is a preference over IDs. Project approvals and server definitions stay local.
        "mcpToggles" => {
            safe_mapping(value, Value::is_boolean)
                && value
                    .as_object()
                    .is_some_and(|entries| entries.keys().all(|id| safe_id(id)))
        }
        "alwaysThinkingEnabled" | "fastMode" | "fastModePerSessionOptIn" | "hideThinkingBlock" => {
            value.is_boolean()
        }
        "fontSize" | "editorPaddingX" => value
            .as_f64()
            .is_some_and(|n| (0.0..=MAX_SAFE as f64).contains(&n)),
        "defaultThinkingLevel" | "thinkingLevel" => is_thinking_level(value),
        "modelThinkingLevels" => safe_mapping(value, is_thinking_level),
        "enabledModels" | "fallbackDisabled" | "fallbackModels" => safe_text_array(value),
        "keybindings" | "shortcuts" | "keyboardShortcuts" => {
            safe_mapping(value, |v| safe_string(v) || safe_text_array(v))
        }
        _ => safe_string(value),
    }
}

// Kiana's writer emits integral floats as integers. Keep the in-memory snapshot equal
// to its disk and wire forms so an exact CAS retry stays idempotent.
fn normalize_numbers(object: &mut Map<String, Value>) {
    for key in ["fontSize", "editorPaddingX"] {
        if let Some(value) = object.get_mut(key)
            && let Some(number) = value.as_f64()
            && number.fract() == 0.0
        {
            *value = Value::from(number as u64);
        }
    }
}

fn is_thinking_level(value: &Value) -> bool {
    value.as_str().and_then(parse_thinking_level).is_some()
}

fn safe_mapping(value: &Value, check: impl Fn(&Value) -> bool) -> bool {
    static PRIVATE_FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)trust|credential|password|passwd|secret|token|api[._ -]?key|authorization|private[._ -]?key|cookie|__proto__|^constructor$|^prototype$").expect("hard-coded private field name regex is valid")
    });
    value.as_object().is_some_and(|object| {
        object
            .iter()
            .all(|(name, value)| !PRIVATE_FIELD.is_match(name) && safe_text(name) && check(value))
    })
}

fn safe_text_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(safe_string))
}

fn safe_string(value: &Value) -> bool {
    value.as_str().is_some_and(safe_text)
}

pub(super) fn safe_id(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && safe_text(value)
}

fn safe_text(value: &str) -> bool {
    static PRIVATE_TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix)
            \b(?:trust\.json|file(?::|%3a)(?:[/\\]|%2f|%5c))
            | (?:^|[\s\p{Cc}\p{P}\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}])
              (?:@|-(?:[filtoi]|isystem|iquote|idirafter))?(?:~|[a-z](?::|%3a))?(?:[/\\]|%2f|%5c)
            | \bbearer\s+\S+
            | \bbasic\s+[a-z0-9+/]{8,}={1,2}(?:\s|$)
            | \b(?:api[ _-]?key|credential|secret|token|passw(?:or)?d|authorization|cookie)
              \s*["']?\s*[:=]\s*\S+
            | \b(?:sk[-_]|github_pat_|gh[pousr]_|xox[baprs]-)[\w-]{8,}
        "#,
        )
        .expect("hard-coded private text regex is valid")
    });
    !PRIVATE_TEXT.is_match(value) && !redact_secrets(value).1
}
