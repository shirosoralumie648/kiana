use crate::ops_support;

use std::fs;

use ops_support::{Workspace, code, json_output, run, session};

#[test]
fn leading_global_flags_are_applied_before_subcommand_dispatch() {
    let workspace = Workspace::new();
    let configured = workspace.root().join("configured");
    let default = workspace.project_sessions().join("default.jsonl");
    session(
        &configured.join("configured.jsonl"),
        "configured",
        "2026-01-01T00:00:00Z",
        3,
    );
    session(&default, "default", "2026-01-02T00:00:00Z", 3);
    fs::write(
        workspace.agent.join("settings.json"),
        kiana_json::stringify(&serde_json::json!({
            "sessionDir": configured,
        })),
    )
    .unwrap();

    let ephemeral = workspace.run(&["--ephemeral", "sessions", "list"]);
    code(&ephemeral, 1);
    assert!(String::from_utf8_lossy(&ephemeral.stderr).contains("unavailable with --ephemeral"));

    let sync = run(workspace.command().env_remove("KIANA_OFFLINE").args([
        "--offline",
        "sync",
        "plan",
        "--json",
    ]));
    code(&sync, 0);
    assert_eq!(json_output(&sync)["offline"], true);

    let sessions = workspace.run(&["--no-config", "sessions", "list", "--all", "--json"]);
    code(&sessions, 0);
    let rows = json_output(&sessions);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["path"], default.to_str().unwrap());

    let stats = run(workspace.command().env_remove("KIANA_OFFLINE").args([
        "--offline",
        "stats",
        "--no-cache",
        "--json",
    ]));
    code(&stats, 0);
    assert_eq!(json_output(&stats)["sessions"], 1);

    fs::write(
        workspace.agent.join("settings.json"),
        "not a settings object",
    )
    .unwrap();
    let purge = workspace.run(&["--no-config", "sessions", "purge"]);
    code(&purge, 0);
    assert!(String::from_utf8_lossy(&purge.stdout).contains("Dry run:"));
    assert!(default.exists());

    let doctor = run(workspace.command().env_remove("KIANA_OFFLINE").args([
        "--no-config",
        "--offline",
        "doctor",
        "--json",
    ]));
    code(&doctor, 0);
    let report = json_output(&doctor);
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|check| check["name"] != "settings.global")
    );
}

#[test]
fn remote_workspaces_are_rejected_before_startup_in_ephemeral_and_offline_modes() {
    let workspace = Workspace::new();
    for (flags, environment_offline, message) in [
        (
            &["--ephemeral"][..],
            false,
            "--remote is unavailable with --ephemeral",
        ),
        (
            &["--offline"][..],
            false,
            "--remote is unavailable in offline mode",
        ),
        (&[][..], true, "--remote is unavailable in offline mode"),
    ] {
        let mut command = workspace.command();
        if !environment_offline {
            command.env_remove("KIANA_OFFLINE");
        }
        let output =
            run(command
                .args(flags)
                .args(["--remote", "fixture@host:/workspace", "--help"]));
        code(&output, 1);
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
}

#[test]
fn leading_no_config_skips_user_settings_and_prevents_edits() {
    let workspace = Workspace::new();
    let settings = workspace.agent.join("settings.json");
    let original = r#"{"defaultModel":"private-fixture-model"}"#;
    fs::write(&settings, original).unwrap();

    let get = workspace.run(&[
        "--no-config",
        "config",
        "get",
        "defaultModel",
        "--scope",
        "user",
        "--json",
    ]);
    code(&get, 0);
    assert!(json_output(&get)["value"].is_null());

    let edit = workspace.run(&[
        "--no-config",
        "config",
        "set",
        "defaultModel",
        "another-model",
    ]);
    code(&edit, 1);
    let rollback = workspace.run(&["--no-config", "config", "rollback", "--scope", "user"]);
    code(&rollback, 1);
    assert_eq!(fs::read_to_string(settings).unwrap(), original);
}
