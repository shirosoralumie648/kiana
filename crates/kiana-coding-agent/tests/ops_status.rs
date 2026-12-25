use std::path::Path;

use kiana_coding_agent::ops_status::OpsStatusSnapshot;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use serde_json::{Value, json};

fn snapshot(offline: bool) -> OpsStatusSnapshot {
    let layers = ConfigLayers::new().with_layer(ConfigLayer::new(
        ConfigLayerSource::User,
        json!({"theme":"dark"}),
    ));
    let mut status = OpsStatusSnapshot::collect(
        Path::new("agent"),
        Path::new("agent/sessions"),
        &layers,
        offline,
        None,
    );
    assert_eq!(
        status.config_fingerprint.as_deref(),
        Some(layers.resolve().unwrap().fingerprint())
    );
    status.version = "<version>".into();
    status.install_method = "standalone";
    status
}

#[test]
fn disabled_reason_offline() {
    let status = snapshot(true);
    assert!(!status.telemetry.enabled);
    assert_eq!(status.telemetry.disabled_reason.as_deref(), Some("offline"));
    assert_eq!(status.updates.status, "offline");
}

#[test]
fn snapshot_contract() {
    insta::assert_snapshot!("json", snapshot(true).to_json().replace('\\', "/"));
}

#[test]
fn null_fields_present() {
    let json: Value = serde_json::from_str(&snapshot(true).to_json()).unwrap();
    for path in [
        "/sessionId",
        "/telemetry/lastExportAt",
        "/telemetry/lastError",
        "/updates/latestVersion",
        "/updates/lastCheckedAt",
        "/updates/dismissedVersion",
    ] {
        assert_eq!(json.pointer(path), Some(&Value::Null), "{path}");
    }
    assert_eq!(json.as_object().unwrap().len(), 7);
}

#[test]
fn telemetry_and_updates_respect_their_own_offline_parsers() {
    // Keep process-wide environment overrides isolated from parallel tests.
    const PROBE: &str = "KIANA_OPS_TEST_OFFLINE_PARSER";
    if std::env::var_os(PROBE).is_some() {
        let status = snapshot(false);
        assert_eq!(status.updates.status, "offline");
        assert!(status.telemetry.enabled);
        assert_eq!(status.telemetry.disabled_reason, None);
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("telemetry_and_updates_respect_their_own_offline_parsers"),
        ])
        .env(PROBE, "1")
        .env("KIANA_OFFLINE", "0")
        .env_remove("KIANA_TELEMETRY")
        .env_remove("OTEL_SDK_DISABLED")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
