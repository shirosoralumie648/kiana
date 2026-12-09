//! Exercise sync inspection through the application binary with an isolated agent directory.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use kiana_memory::sync_layers::{MemoryLayer, MemorySharingPolicy};
use serde_json::Value;

const ACCOUNT: &[u8] = br#"{"revision":"18446744073709551615","base_revision":0,"updated_at_ms":0,"origin_device_id":"fixture-origin-not-public","payload":{"theme":"fixture-setting-not-public"}}"#;
const DEVICE: &[u8] =
    br#"{"sharingScope":"account_sync","localPath":"/fixture/device-not-public"}"#;
const TRUST: &[u8] = b"fixture trust content is never parsed or printed";

fn command(workspace: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(args)
        .current_dir(workspace)
        .env("HOME", workspace)
        .env("USERPROFILE", workspace)
        .env("KIANA_CODING_AGENT_DIR", workspace.join("agent"))
        .env("KIANA_LOG", "trace")
        .env("KIANA_TELEMETRY", "1")
        .env_remove("KIANA_OFFLINE")
        .stdin(Stdio::null());
    command
}

fn run(workspace: &Path, args: &[&str]) -> Output {
    command(workspace, args).output().expect("run kiana sync")
}

fn stdout(result: &Output, code: i32) -> &str {
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    std::str::from_utf8(&result.stdout).expect("UTF-8 output")
}

fn json_report(result: &Output, code: i32) -> Value {
    let raw = stdout(result, code);
    assert_eq!(raw.lines().count(), 1);
    let value = kiana_json::parse(raw).expect("JSON report");
    assert_eq!(value["outbound_requests"], 0);
    assert_eq!(value["disk_writes"], 0);
    value
}

fn create_settings(workspace: &Path) {
    let dir = workspace.join("agent");
    fs::create_dir(&dir).expect("fixture directory");
    fs::write(dir.join("account-settings.json"), ACCOUNT).expect("account fixture");
    fs::write(dir.join("device-settings.json"), DEVICE).expect("device fixture");
    fs::write(dir.join("trust.json"), TRUST).expect("trust fixture");
}

#[test]
fn help_and_text_report_cover_the_supported_commands_and_boundaries() {
    let workspace = tempfile::tempdir().expect("workspace");
    let help = run(workspace.path(), &["sync", "--help"]);
    for message in [
        "Usage: kiana sync",
        "status",
        "plan",
        "check-isolation",
        "--json",
        "--offline",
        "--ephemeral",
    ] {
        assert!(stdout(&help, 0).contains(message), "{message}");
    }
    let result = run(workspace.path(), &["sync", "check-isolation"]);
    for message in [
        "account-settings.json",
        "device-settings.json",
        "trust.json",
        "Account",
        "Project",
        "Device",
        "Ephemeral",
        "Isolation check passed",
    ] {
        assert!(stdout(&result, 0).contains(message), "{message}");
    }
    assert_eq!(fs::read_dir(workspace.path()).unwrap().count(), 0);
}

#[test]
fn status_reports_metadata_and_plan_requires_an_authenticated_destination() {
    let workspace = tempfile::tempdir().expect("workspace");
    create_settings(workspace.path());
    let status = run(workspace.path(), &["sync", "status", "--json"]);
    for private in [
        "fixture-setting-not-public",
        "fixture-origin-not-public",
        "device-not-public",
        "fixture trust content",
    ] {
        assert!(!stdout(&status, 0).contains(private));
    }
    let report = json_report(&status, 0);
    assert_eq!(report["command"], "status");
    assert_eq!(report["config"]["account"]["file"], "account-settings.json");
    assert_eq!(
        report["config"]["account"]["snapshot"]["revision"],
        "18446744073709551615"
    );
    assert_eq!(
        report["config"]["account"]["snapshot"]["top_level_fields"],
        1
    );
    assert_eq!(report["config"]["device"]["file"], "device-settings.json");
    assert_eq!(
        report["config"]["device"]["snapshot"]["top_level_fields"],
        2
    );
    assert_eq!(report["config"]["trust"]["file"], "trust.json");
    assert_eq!(report["config"]["trust"]["outbound_policy"], "never");

    let plan = run(workspace.path(), &["sync", "plan", "--json"]);
    let report = json_report(&plan, 0);
    assert_eq!(report["command"], "plan");
    assert_eq!(report["plan"]["blocked_by"], "no_authenticated_destination");
    for layer in ["account", "device", "trust"] {
        assert_eq!(report["config"][layer]["outbound_allowed"], false);
    }
}

#[test]
fn reported_memory_boundaries_match_the_sync_engine_policy() {
    let workspace = tempfile::tempdir().expect("workspace");
    let result = run(workspace.path(), &["sync", "check-isolation", "--json"]);
    let report = json_report(&result, 0);
    assert_eq!(report["isolation"]["passed"], true);
    assert_eq!(report["isolation"]["config"]["passed"], true);
    let memory_isolation = &report["isolation"]["memory"];
    assert_eq!(memory_isolation["check"], "policy_only");
    assert_eq!(memory_isolation["outbound_denied_for_all_layers"], true);
    assert_eq!(memory_isolation["private_layers_outbound_policy"], "never");
    assert_eq!(memory_isolation["stored_content_inspected"], false);
    let opted_in = MemorySharingPolicy {
        allow_user_global_sync: true,
        allowed_project_ids: BTreeSet::from(["project-a".into()]),
    };
    let layers = report["memory"].as_array().expect("memory layers");
    assert_eq!(layers.len(), 4);
    for (actual, (label, policy, layer, project)) in layers.iter().zip([
        ("Account", "account_opt_in", MemoryLayer::UserGlobal, None),
        (
            "Project",
            "project_allowlist",
            MemoryLayer::ProjectShared,
            Some("project-a"),
        ),
        ("Device", "never", MemoryLayer::DeviceLocal, None),
        ("Ephemeral", "never", MemoryLayer::EphemeralSession, None),
    ]) {
        assert_eq!(actual["layer"], label);
        assert_eq!(actual["outbound_policy"], policy);
        assert_eq!(actual["outbound_allowed"], false);
        assert!(!MemorySharingPolicy::default().can_sync_outbound(layer, project));
        assert_eq!(
            opted_in.can_sync_outbound(layer, project),
            policy != "never"
        );
        assert_eq!(
            actual["storage"] == "local",
            MemorySharingPolicy::can_persist_local(layer)
        );
    }
    assert!(!opted_in.can_sync_outbound(MemoryLayer::ProjectShared, Some("project-b")));
}

#[test]
fn ephemeral_and_offline_options_prevent_activity_and_preserve_settings() {
    let workspace = tempfile::tempdir().expect("workspace");
    let path = workspace.path();
    for (args, offline, ephemeral, reason) in [
        (
            ["sync", "plan", "--offline", "--json"],
            true,
            false,
            "offline",
        ),
        (
            ["--offline", "sync", "plan", "--json"],
            true,
            false,
            "offline",
        ),
        (
            ["sync", "--ephemeral", "plan", "--json"],
            false,
            true,
            "ephemeral",
        ),
        (
            ["--ephemeral", "sync", "plan", "--json"],
            false,
            true,
            "ephemeral",
        ),
    ] {
        let result = run(path, &args);
        let report = json_report(&result, 0);
        assert_eq!(report["offline"], offline);
        assert_eq!(report["ephemeral"], ephemeral);
        assert_eq!(report["plan"]["blocked_by"], reason);
    }
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    create_settings(path);
    let agent_dir = path.join("agent");
    let files = [
        ("account-settings.json", ACCOUNT),
        ("device-settings.json", DEVICE),
        ("trust.json", TRUST),
    ];
    let unchanged_time = filetime::FileTime::from_unix_time(1_650_000_000, 0);
    for (file, _) in files {
        filetime::set_file_mtime(agent_dir.join(file), unchanged_time).expect("set fixture mtime");
    }
    let result = command(path, &["--ephemeral", "sync", "check-isolation", "--json"])
        .env("KIANA_OFFLINE", "YeS")
        .output()
        .expect("run offline sync isolation");
    let report = json_report(&result, 0);
    assert_eq!(report["offline"], true);
    assert_eq!(report["ephemeral"], true);
    assert_eq!(report["isolation"]["passed"], true);
    assert_eq!(fs::read_dir(path).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&agent_dir).unwrap().count(), 3);
    for (file, content) in files {
        let path = agent_dir.join(file);
        assert_eq!(fs::read(&path).unwrap(), content);
        assert_eq!(
            filetime::FileTime::from_last_modification_time(&fs::metadata(path).unwrap()),
            unchanged_time
        );
    }
}

#[test]
fn malformed_outbound_account_data_fails_the_isolation_check_without_leaking() {
    let workspace = tempfile::tempdir().expect("workspace");
    let path = workspace.path();
    create_settings(path);
    let account_path = path.join("agent/account-settings.json");
    let invalid = br#"{"revision":1,"base_revision":0,"updated_at_ms":0,"origin_device_id":"fixture","payload":{"defaultModel":"/private/must-not-appear"}}"#;
    fs::write(&account_path, invalid).expect("write malformed account snapshot");
    let result = run(path, &["sync", "check-isolation", "--json"]);
    assert!(!stdout(&result, 1).contains("must-not-appear"));
    let report = json_report(&result, 1);
    assert_eq!(report["isolation"]["passed"], false);
    assert_eq!(report["config"]["account"]["snapshot"]["state"], "invalid");
    assert_eq!(report["config"]["account"]["outbound_allowed"], false);
    assert_eq!(fs::read(account_path).unwrap(), invalid);
}
