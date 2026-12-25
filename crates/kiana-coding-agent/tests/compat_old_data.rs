use crate::ops_support;

use std::fs;

use kiana_coding_agent::ops_status::OpsStatusSnapshot;
use kiana_config::settings::SettingsManager;
use ops_support::{Workspace, code, json_output, session};

const DATE: &str = "2026-01-01T00:00:00.000Z";

#[test]
fn missing_stats_cache_is_built() {
    let w = Workspace::new();
    session(&w.project_sessions().join("old.jsonl"), "old", DATE, 1);
    let cache = w.agent.join("stats-cache.json");
    assert!(!cache.exists());
    let output = w.run(&["stats", "--json"]);
    code(&output, 0);
    assert_eq!(json_output(&output)["sessions"], 1);
    assert!(cache.exists());
    assert_eq!(
        output.stdout,
        w.run(&["stats", "--json", "--no-cache"]).stdout
    );
}

#[test]
fn missing_version_cache_is_supported() {
    let w = Workspace::new();
    let output = w.run(&["doctor", "--json"]);
    code(&output, 0);
    assert_eq!(json_output(&output)["checks"][11]["name"], "updates");
    assert!(!w.agent.join("version.json").exists());
}

#[test]
fn legacy_settings_without_telemetry_or_updates() {
    let w = Workspace::new();
    let path = w.agent.join("settings.json");
    let old = b"{\"theme\":\"dark\"}\n";
    fs::write(&path, old).unwrap();
    let settings = SettingsManager::create(&w.cwd.to_string_lossy(), &w.agent.to_string_lossy());
    let status = OpsStatusSnapshot::collect(
        &w.agent,
        &w.agent.join("sessions"),
        &settings.config_layers(),
        true,
        None,
    );
    assert_eq!(status.telemetry.disabled_reason.as_deref(), Some("offline"));
    assert!(status.updates.latest_version.is_none());
    assert_eq!(fs::read(path).unwrap(), old);
}

#[test]
fn unknown_entry_survives_read_only_commands() {
    let w = Workspace::new();
    let path = w.project_sessions().join("old.jsonl");
    let bytes = ops_support::session_for_cwd(&path, "old", DATE, 2, &w.cwd);
    let list = w.run(&["sessions", "list", "--json"]);
    code(&list, 0);
    assert_eq!(json_output(&list)[0]["health"], "ok");
    let stats = w.run(&["stats", "--json", "--no-cache"]);
    code(&stats, 0);
    assert_eq!(json_output(&stats)["sessions"], 1);
    assert_eq!(json_output(&stats)["messages"], 2);
    assert_eq!(fs::read(path).unwrap(), bytes);
}
