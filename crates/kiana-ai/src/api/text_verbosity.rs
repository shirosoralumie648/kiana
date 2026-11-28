//! Resolves text verbosity for Responses APIs.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session_resources::register_session_resource_cleanup;
use crate::types::Model;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextVerbosity {
    Low,
    Medium,
    High,
}

impl TextVerbosity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTextVerbosity {
    pub value: Option<TextVerbosity>,
    pub warning: Option<String>,
}

/// Applies the request, model, and adapter defaults in that order.
pub fn resolve_text_verbosity(
    model: &Model,
    requested_raw: Option<&Value>,
    adapter_default: Option<TextVerbosity>,
) -> ResolvedTextVerbosity {
    let is_codex = model.api == "openai-codex-responses";
    if !is_codex
        && !matches!(
            model.api.as_str(),
            "openai-responses" | "azure-openai-responses"
        )
    {
        return ResolvedTextVerbosity {
            value: None,
            warning: None,
        };
    }

    let parse = |value: &Value| value.as_str().and_then(TextVerbosity::parse);
    let requested = requested_raw.and_then(parse);
    let warning = requested_raw
        .filter(|_| requested.is_none())
        .map(|raw| format!("Invalid textVerbosity {raw}. Expected low, medium, or high"));
    let compat = model.compat.as_ref();
    let compat_default = compat
        .and_then(|compat| compat.get("defaultVerbosity"))
        .and_then(parse);
    let supports_verbosity = compat
        .and_then(|compat| compat.get("supportsVerbosity"))
        .and_then(Value::as_bool)
        .unwrap_or(is_codex || compat_default.is_some());

    if supports_verbosity {
        ResolvedTextVerbosity {
            value: requested.or(compat_default).or(adapter_default),
            warning,
        }
    } else {
        ResolvedTextVerbosity {
            value: None,
            warning: warning.or_else(|| {
                requested.map(|_| {
                    format!(
                        "textVerbosity ignored for {}/{} ({}). The model does not support verbosity",
                        model.provider, model.id, model.api
                    )
                })
            }),
        }
    }
}

type WarningsBySession = HashMap<Option<String>, HashSet<String>>;

static WARNINGS: LazyLock<Mutex<WarningsBySession>> = LazyLock::new(|| {
    #[allow(clippy::result_large_err)]
    let _ = register_session_resource_cleanup(Arc::new(|session_id| {
        let mut warnings = WARNINGS.lock().unwrap_or_else(|error| error.into_inner());
        match session_id {
            Some(id) => {
                warnings.remove(&Some(id.to_owned()));
            }
            None => warnings.clear(),
        }
        Ok(())
    }));
    Mutex::new(HashMap::new())
});

fn record_warning(session_id: Option<&str>, warning: &str) -> bool {
    WARNINGS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(session_id.filter(|id| !id.is_empty()).map(str::to_owned))
        .or_default()
        .insert(warning.to_owned())
}

/// Emits each diagnostic once per session, or once per process without a session ID.
pub(super) fn warn_once(session_id: Option<&str>, warning: &str) {
    if record_warning(session_id, warning) {
        let _ = writeln!(std::io::stderr(), "Warning: {warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn azure_responses_uses_the_same_model_compat_rules() {
        let mut model = Model {
            api: "azure-openai-responses".into(),
            compat: Some(json!({"defaultVerbosity": "medium"})),
            ..Default::default()
        };
        assert_eq!(
            resolve_text_verbosity(&model, None, None).value,
            Some(TextVerbosity::Medium)
        );
        model.compat = Some(json!({"supportsVerbosity": false, "defaultVerbosity": "medium"}));
        let resolved = resolve_text_verbosity(&model, Some(&json!("high")), None);
        assert_eq!(resolved.value, None);
        assert!(resolved.warning.is_some());
    }

    #[test]
    fn warning_is_recorded_once_per_session_and_key() {
        let session = Some("text-verbosity-warning-test");
        assert!(record_warning(session, "first warning"));
        assert!(!record_warning(session, "first warning"));
        assert!(record_warning(session, "another warning"));
        assert!(record_warning(
            Some("text-verbosity-other-session"),
            "first warning"
        ));
    }
}
