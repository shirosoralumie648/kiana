#![cfg(unix)]

mod support;

use std::fs;

use kiana_config::trust::manager::ProjectTrustStore;
use support::{DEADLINE, Host, command};

#[test]
fn host_blocks_workspace_hook_until_trust_is_persisted() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let session = root.join("session.jsonl");
    let settings = root.join(".kiana/settings.json");
    let marker = root.join("project-hook-ran");
    fs::create_dir_all(root.join(".kiana/hooks")).unwrap();
    fs::write(root.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
    fs::write(
        &settings,
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"touch project-hook-ran"}]}]}}"#,
    )
    .unwrap();

    let launch = || {
        Host::spawn(
            command(&session)
                .args(["--offline", "--no-extensions", "--cwd"])
                .arg(root),
        )
    };
    let mut host = launch();
    assert_eq!(host.hello()["result"]["workspace_trusted"], false);
    host.eof();
    let (status, _, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert!(!marker.exists(), "untrusted project hook executed");

    let agent_dir = root.join("agent");
    ProjectTrustStore::new(agent_dir.to_str().unwrap())
        .set(root.to_str().unwrap(), Some(true))
        .unwrap();
    let mut host = launch();
    assert_eq!(host.hello()["result"]["workspace_trusted"], true);
    host.eof();
    let (status, _, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert!(
        marker.exists(),
        "trusted project hook did not execute: {stderr}"
    );
}
