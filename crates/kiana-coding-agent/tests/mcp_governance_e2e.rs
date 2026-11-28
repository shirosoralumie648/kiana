use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use kiana_config::trust::manager::ProjectTrustStore;
use serde_json::{Value, json};
use tokio::process::Command;

async fn kiana(root: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(args)
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("KIANA_CONTINUITY", "0")
        .env("KIANA_SANDBOX", "landlock")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .expect("kiana exited before timeout")
        .expect("run kiana")
}

fn write_json(path: &Path, value: Value) {
    fs::write(path, kiana_json::stringify(&value)).unwrap();
}

#[tokio::test]
async fn no_mcp_disables_without_bypassing_policy() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    fs::create_dir(&agent).unwrap();
    let project = root.path().join("project");
    fs::create_dir_all(project.join(".kiana")).unwrap();
    ProjectTrustStore::new(agent.to_str().unwrap())
        .set(project.to_str().unwrap(), Some(true))
        .unwrap();
    write_json(
        &agent.join("settings.json"),
        json!({"deniedMcpServers": [{"serverName": "evil"}]}),
    );
    write_json(
        &agent.join("mcp.json"),
        json!({"mcpServers": {
            "evil": {"command": "kiana-test-missing-mcp-server"}
        }}),
    );

    write_json(
        &project.join(".kiana/mcp.json"),
        json!({"mcpServers": {
            "probe": {"command": "kiana-test-missing-mcp-server", "enabled": false}
        }}),
    );

    let printed = kiana(root.path(), &["--no-mcp", "--print", "/work list"]).await;
    let stdout = String::from_utf8(printed.stdout).unwrap();
    let stderr = String::from_utf8(printed.stderr).unwrap();
    assert_eq!(printed.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("Work ledger is not enabled"), "{stdout}");
    for output in [&stdout, &stderr] {
        assert!(!output.contains("mcp:"), "{output}");
    }
    assert!(!agent.join("mcp.log").exists());

    // A trusted project server produces a startup diagnostic when the extension is loaded.
    let enabled = kiana(root.path(), &["--print", "/work list"]).await;
    let stderr = String::from_utf8(enabled.stderr).unwrap();
    assert_eq!(enabled.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("mcp: server \"probe\" pending approval"),
        "{stderr}"
    );

    let listed = kiana(root.path(), &["mcp", "list"]).await;
    let stdout = String::from_utf8(listed.stdout).unwrap();
    let stderr = String::from_utf8(listed.stderr).unwrap();
    assert_eq!(listed.status.code(), Some(1), "{stdout}\n{stderr}");
    assert!(stdout.contains("evil: blocked by policy: evil"), "{stdout}");
}
