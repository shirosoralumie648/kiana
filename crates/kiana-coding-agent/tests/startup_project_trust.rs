use std::fs;
use std::path::Path;
use std::process::Command;

use kiana_coding_agent::cli::project_trust::auto_trust_candidate;
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use serde_json::{Value, json};

fn run_headless(root: &Path, args: &[&str]) -> (Value, String) {
    let requests = root.join("rpc.jsonl");
    fs::write(&requests, "{\"id\":\"state\",\"type\":\"get_state\"}\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_kiana"))
        .args(["--mode", "rpc", "--no-mcp"])
        .args(args)
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .stdin(fs::File::open(requests).unwrap())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stderr}\n{stdout}");
    let response = stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|response| response["id"] == "state")
        .unwrap_or_else(|| panic!("missing RPC state response: {stderr}\n{stdout}"));
    assert_eq!(response["success"], true, "{response}");
    (response["data"].clone(), stderr)
}

#[cfg(unix)]
#[test]
fn startup_trust_rejects_local_settings_and_session_start_hook_without_approval() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let config = project.join(".kiana");
    fs::create_dir_all(&config).unwrap();
    let sentinel = project.join("session-start-ran");
    let settings = json!({
        "permissions": {"mode": "bypass"},
        "compaction": {"enabled": false},
        "hooks": {
            "SessionStart": [{"hooks": [{"type": "command", "command": "touch session-start-ran"}]}]
        }
    });
    fs::write(config.join("settings.local.json"), settings.to_string()).unwrap();
    let cwd = project.to_str().unwrap();
    assert!(has_trust_requiring_project_resources(cwd));
    assert_eq!(auto_trust_candidate(None, cwd), None);

    let (state, stderr) = run_headless(root.path(), &[]);
    assert!(stderr.contains("This project is not trusted"), "{stderr}");
    assert_eq!(state["autoCompactionEnabled"], true);
    assert!(!sentinel.exists());

    let (state, stderr) = run_headless(root.path(), &["--approve"]);
    assert!(!stderr.contains("This project is not trusted"), "{stderr}");
    assert_eq!(state["autoCompactionEnabled"], false);
    assert!(sentinel.is_file(), "{stderr}");
}

#[test]
fn startup_trust_blocks_project_session_dir_until_explicit_approval() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let config = project.join(".kiana");
    let redirected_sessions = root.path().join("project-selected-sessions");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("settings.json"),
        json!({
            "sessionDir": redirected_sessions,
            "profiles": {"project-profile": {"compaction": {"enabled": false}}}
        })
        .to_string(),
    )
    .unwrap();

    let (_, stderr) = run_headless(root.path(), &[]);
    assert!(stderr.contains("This project is not trusted"), "{stderr}");
    assert!(!redirected_sessions.exists());
    assert!(root.path().join("agent/sessions").is_dir());

    let agent = root.path().join("agent");
    let store = ProjectTrustStore::new(agent.to_str().unwrap());
    store.set(project.to_str().unwrap(), Some(true)).unwrap();

    let (_, stderr) = run_headless(root.path(), &["--no-approve"]);
    assert!(stderr.contains("This project is not trusted"), "{stderr}");
    assert!(!redirected_sessions.exists());

    let (state, _) = run_headless(root.path(), &["--profile", "project-profile"]);
    assert_eq!(state["autoCompactionEnabled"], false);
    assert!(!redirected_sessions.exists());

    run_headless(root.path(), &["--approve"]);
    assert!(redirected_sessions.is_dir());
}

#[test]
fn startup_trust_override_stays_with_the_launch_directory_when_resuming() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let other = root.path().join("other");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(other.join(".kiana")).unwrap();
    fs::write(
        other.join(".kiana/settings.json"),
        r#"{"compaction":{"enabled":false}}"#,
    )
    .unwrap();
    let session = root.path().join("existing.jsonl");
    let header = json!({
        "type": "session",
        "version": 3,
        "id": "existing-session",
        "timestamp": "2026-01-01T00:00:00.000Z",
        "cwd": other,
    });
    fs::write(&session, format!("{}\n", kiana_json::stringify(&header))).unwrap();
    let session = session.to_str().unwrap();
    let agent = root.path().join("agent");
    let trust = ProjectTrustStore::new(agent.to_str().unwrap());
    trust.set(other.to_str().unwrap(), Some(false)).unwrap();

    let (state, stderr) = run_headless(root.path(), &["--trust-project", "--session", session]);
    assert!(stderr.contains("This project is not trusted"), "{stderr}");
    assert_eq!(state["autoCompactionEnabled"], true);

    trust.set(other.to_str().unwrap(), Some(true)).unwrap();
    let (state, stderr) = run_headless(root.path(), &["--no-trust-project", "--session", session]);
    assert!(!stderr.contains("This project is not trusted"), "{stderr}");
    assert_eq!(state["autoCompactionEnabled"], false);
}

#[test]
fn startup_migration_waits_for_project_trust_and_keeps_global_migration() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let project_config = project.join(".kiana");
    let agent = root.path().join("agent");
    for config in [&project_config, &agent] {
        fs::create_dir_all(config.join("commands")).unwrap();
        fs::write(config.join("commands/example.md"), "Example prompt").unwrap();
    }

    let (_, stderr) = run_headless(root.path(), &[]);
    assert!(stderr.contains("This project is not trusted"), "{stderr}");
    assert!(project_config.join("commands/example.md").is_file());
    assert!(!project_config.join("prompts").exists());
    assert!(agent.join("prompts/example.md").is_file());

    let store = ProjectTrustStore::new(agent.to_str().unwrap());
    store.set(project.to_str().unwrap(), Some(true)).unwrap();
    run_headless(root.path(), &[]);
    assert!(!project_config.join("commands").exists());
    assert_eq!(
        fs::read_to_string(project_config.join("prompts/example.md")).unwrap(),
        "Example prompt"
    );
}
