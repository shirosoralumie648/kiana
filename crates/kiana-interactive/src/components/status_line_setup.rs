//! Operational status fields for the SDK footer.

use kiana_config::settings::SettingsManager;
use serde_json::{Value, json};

pub(crate) fn ops_snapshot(settings: &SettingsManager) -> Value {
    let offline = kiana_core::config::is_offline_mode_nonempty();
    // Show the same export policy as doctor. A permitted exporter may still
    // have no endpoint, and the updater treats a nonempty "0" as offline.
    let telemetry_enabled =
        kiana_session::doctor::telemetry_disabled_reason(Some(settings.resolved().value()), false)
            .is_none();
    let cache = kiana_core::updates::VersionCache::load(&settings.agent_dir());
    let update_status = if offline {
        "offline"
    } else if settings.get_updates_settings().check == Some(false) {
        "disabled"
    } else {
        match cache {
            Ok(Some(cache)) => {
                if kiana_core::changelog::is_newer_package_version(
                    &cache.latest_version,
                    kiana_core::config::VERSION,
                ) {
                    "update_available"
                } else {
                    "up_to_date"
                }
            }
            Ok(None) => "unchecked",
            Err(_) => "cache_error",
        }
    };
    let managed = ["updates", "telemetry", "permissions"].iter().any(|key| {
        settings
            .get_key_info(key, None)
            .origin
            .is_some_and(|source| source.is_policy_source())
    });
    json!({
        "updates": {"status": update_status},
        "telemetry": {"enabled": telemetry_enabled},
        "policy": {"managed": managed},
    })
}

pub(crate) fn ops_badge(settings: &SettingsManager) -> String {
    let ops = ops_snapshot(settings);
    let updates = ops["updates"]["status"].as_str().unwrap_or("unknown");
    let telemetry = if ops["telemetry"]["enabled"].as_bool() == Some(true) {
        "allowed"
    } else {
        "blocked"
    };
    let policy = if ops["policy"]["managed"].as_bool() == Some(true) {
        "managed"
    } else {
        "local"
    };
    format!("Updates {updates} · OTLP {telemetry} · Policy {policy}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_distinguishes_export_policy_from_update_status() {
        const PROBE: &str = "KIANA_FOOTER_POLICY_TEST";
        if let Ok(expected) = std::env::var(PROBE) {
            let settings = SettingsManager::in_memory(Default::default());
            assert!(ops_badge(&settings).contains(&format!("Updates offline · OTLP {expected}")));
            let disabled = SettingsManager::in_memory(
                serde_json::from_value(json!({"telemetry":{"enabled":false}})).unwrap(),
            );
            assert!(ops_badge(&disabled).contains("OTLP blocked"));
            return;
        }
        // Keep process-wide switches out of other tests.
        for (telemetry, sdk_disabled, expected) in [
            ("true", "0", "allowed"),
            ("false", "0", "blocked"),
            ("true", "on", "blocked"),
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("footer_distinguishes_export_policy_from_update_status")
                .env(PROBE, expected)
                .env("KIANA_OFFLINE", "0")
                .env("KIANA_TELEMETRY", telemetry)
                .env("OTEL_SDK_DISABLED", sdk_disabled)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }
}
