use std::path::{Path, PathBuf};

use kiana_config::settings::layers::{ConfigLayers, MergedConfig};
use kiana_core::changelog::is_newer_package_version;
use kiana_core::config::VERSION;
use kiana_core::updates::VersionCache;
use serde::Serialize;

use crate::install_context::InstallMethod;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsStatusSnapshot {
    pub version: String,
    pub install_method: &'static str,
    pub telemetry: TelemetryStatus,
    pub updates: UpdatesStatus,
    pub paths: OpsPaths,
    pub config_fingerprint: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryStatus {
    pub enabled: bool,
    pub last_export_at: Option<u64>,
    pub last_error: Option<String>,
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatesStatus {
    pub latest_version: Option<String>,
    pub last_checked_at: Option<u64>,
    pub dismissed_version: Option<String>,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsPaths {
    pub agent_dir: PathBuf,
    pub log_path: PathBuf,
    pub sessions_dir: PathBuf,
}

pub(crate) fn offline_from_env() -> bool {
    std::env::var_os("KIANA_OFFLINE").is_some_and(|value| !value.is_empty())
}

impl OpsStatusSnapshot {
    pub fn collect(
        agent_dir: &Path,
        sessions_dir: &Path,
        config: &ConfigLayers,
        offline: bool,
        session_id: Option<String>,
    ) -> Self {
        let offline = offline || offline_from_env();
        let merged = config.resolve().ok();
        let value = merged.as_ref().map(MergedConfig::value);
        let telemetry_enabled = value
            .and_then(|value| value.pointer("/telemetry/enabled"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let otel_disabled = std::env::var("OTEL_SDK_DISABLED")
            .is_ok_and(|value| value.trim().eq_ignore_ascii_case("true"))
            || std::env::var("KIANA_TELEMETRY").is_ok_and(|value| value.trim() == "0");
        let disabled_reason = if offline {
            Some("offline")
        } else if otel_disabled {
            Some("environment")
        } else if !telemetry_enabled {
            Some("settings")
        } else {
            None
        };
        let updates_enabled = value
            .and_then(|value| value.pointer("/updates/check"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let cache = VersionCache::load(agent_dir);
        let (cache, status) = match cache {
            Ok(cache) => {
                let status = if offline {
                    "offline"
                } else if !updates_enabled {
                    "disabled"
                } else if let Some(cache) = &cache {
                    if is_newer_package_version(&cache.latest_version, VERSION) {
                        "update_available"
                    } else {
                        "up_to_date"
                    }
                } else {
                    "unchecked"
                };
                (cache, status)
            }
            Err(_) if offline => (None, "offline"),
            Err(_) => (None, "cache_error"),
        };
        let dismissed_version = value
            .and_then(|value| value.pointer("/updates/dismissedVersion"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                cache
                    .as_ref()
                    .and_then(|cache| cache.dismissed_version.clone())
            });
        Self {
            version: VERSION.to_owned(),
            install_method: InstallMethod::detect().as_str(),
            telemetry: TelemetryStatus {
                enabled: disabled_reason.is_none(),
                disabled_reason: disabled_reason.map(str::to_owned),
                ..TelemetryStatus::default()
            },
            updates: UpdatesStatus {
                latest_version: cache.as_ref().map(|cache| cache.latest_version.clone()),
                last_checked_at: cache.map(|cache| cache.checked_at_ms),
                dismissed_version,
                status,
            },
            paths: OpsPaths {
                agent_dir: agent_dir.to_owned(),
                log_path: kiana_config::logging::log_path(agent_dir),
                sessions_dir: sessions_dir.to_owned(),
            },
            config_fingerprint: merged
                .as_ref()
                .map(|config| config.fingerprint().to_owned()),
            session_id,
        }
    }

    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).expect("ops status contains JSON values");
        kiana_json::js_object::stringify(&value)
    }
}
