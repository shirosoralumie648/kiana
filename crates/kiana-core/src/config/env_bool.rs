//! Unified boolean environment variable parsing and offline-mode helpers.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

const TRUTHY_VALUES: [&str; 4] = ["1", "true", "yes", "on"];
const FALSY_VALUES: [&str; 4] = ["0", "false", "no", "off"];

static WARNED_INVALID_BOOLS: LazyLock<Mutex<HashSet<(String, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static OFFLINE_OVERRIDES: AtomicUsize = AtomicUsize::new(0);

/// Parse a boolean string (`1|true|yes|on` -> `Some(true)`, `0|false|no|off|""` -> `Some(false)`).
///
/// Leading and trailing whitespace is trimmed (matching JS whitespace) and matching is ASCII
/// case-insensitive. Unrecognized values return `None`.
pub fn parse_bool_str(value: &str) -> Option<bool> {
    let trimmed = kiana_json::js_trim(value);
    if trimmed.is_empty()
        || FALSY_VALUES
            .iter()
            .any(|falsy| trimmed.eq_ignore_ascii_case(falsy))
    {
        return Some(false);
    }
    if TRUTHY_VALUES
        .iter()
        .any(|truthy| trimmed.eq_ignore_ascii_case(truthy))
    {
        return Some(true);
    }
    None
}

/// Parse an environment variable's string value as a boolean, emitting a single deduplicated
/// `tracing::warn!` per `(name, raw)` pair when the value is unrecognized.
pub(crate) fn parse_named_bool_str(name: &str, value: &str) -> Option<bool> {
    if let Some(parsed) = parse_bool_str(value) {
        return Some(parsed);
    }
    warn_invalid_env_bool(name, value);
    None
}

/// Parse an [`OsStr`] value for environment variable `name` using the unified boolean truth table.
pub fn parse_os_bool(name: &str, value: &OsStr) -> Option<bool> {
    match value.to_str() {
        Some(text) => parse_named_bool_str(name, text),
        None => {
            let lossy = value.to_string_lossy();
            warn_invalid_env_bool(name, &lossy);
            None
        }
    }
}

/// Read and parse boolean environment variable `name`.
///
/// - Unset -> `None`
/// - `1` / `true` / `yes` / `on` (trimmed, case-insensitive) -> `Some(true)`
/// - `0` / `false` / `no` / `off` / empty or whitespace-only -> `Some(false)`
/// - Any other value -> logs a deduplicated `tracing::warn!` and returns `None`
pub fn parse_env_bool(name: &str) -> Option<bool> {
    let value = std::env::var_os(name)?;
    parse_os_bool(name, &value)
}

/// Read and parse boolean environment variable `name` from an optional injected env snapshot.
pub(crate) fn parse_env_bool_in(env: Option<&[(OsString, OsString)]>, name: &str) -> Option<bool> {
    match env {
        Some(entries) => entries
            .iter()
            .rev()
            .find(|(key, _)| key.as_os_str() == name)
            .and_then(|(_, value)| parse_os_bool(name, value)),
        None => parse_env_bool(name),
    }
}

/// Keep offline behavior active across worker threads for an embedded application invocation.
/// All in-process offline checks see this override until the last guard is dropped.
#[must_use]
pub struct OfflineOverride {
    _private: (),
}

impl OfflineOverride {
    /// Enable offline behavior for the lifetime of the returned guard.
    pub fn enable() -> Self {
        OFFLINE_OVERRIDES.fetch_add(1, Ordering::Relaxed);
        Self { _private: () }
    }
}

impl Drop for OfflineOverride {
    fn drop(&mut self) {
        OFFLINE_OVERRIDES.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Whether an embedded invocation has requested offline behavior.
pub fn offline_override_enabled() -> bool {
    OFFLINE_OVERRIDES.load(Ordering::Relaxed) != 0
}

/// Return whether offline mode is enabled by an embedded invocation or `KIANA_OFFLINE`.
pub fn is_offline_mode_enabled() -> bool {
    offline_override_enabled() || parse_env_bool("KIANA_OFFLINE").unwrap_or(false)
}

/// Whether an offline override or a nonempty `KIANA_OFFLINE` value is present.
/// Used by features that retain JavaScript environment truthiness.
pub fn is_offline_mode_nonempty() -> bool {
    offline_override_enabled()
        || std::env::var_os("KIANA_OFFLINE").is_some_and(|value| !value.is_empty())
}

/// Format an actionable message explaining that offline mode blocked a network action and how to
/// re-enable network access.
pub fn format_offline_blocked_message(action: &str) -> String {
    format!(
        "Offline mode is enabled (KIANA_OFFLINE), skipping {action}. Unset KIANA_OFFLINE or set KIANA_OFFLINE=0 to allow network access."
    )
}

fn warn_invalid_env_bool(name: &str, raw: &str) {
    let key = (name.to_owned(), raw.to_owned());
    let should_warn = {
        let mut warned = WARNED_INVALID_BOOLS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        warned.insert(key)
    };
    if should_warn {
        tracing::warn!(
            "Ignoring invalid boolean value {raw:?} for {name}; expected one of: 1, true, yes, on, 0, false, no, off"
        );
    }
}

#[doc(hidden)]
pub fn clear_env_bool_warnings_for_tests() {
    WARNED_INVALID_BOOLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

#[cfg(test)]
mod tests {
    use super::{OfflineOverride, offline_override_enabled};

    #[test]
    fn offline_override_is_shared_and_cleared_after_the_last_guard() {
        assert!(!offline_override_enabled());
        let first = OfflineOverride::enable();
        let second = OfflineOverride::enable();

        drop(first);
        std::thread::spawn(|| assert!(offline_override_enabled()))
            .join()
            .unwrap();

        drop(second);
        assert!(!offline_override_enabled());
    }
}
