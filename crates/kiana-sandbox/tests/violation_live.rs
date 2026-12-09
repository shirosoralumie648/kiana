#![cfg(target_os = "linux")]

use std::path::Path;

use kiana_sandbox::{
    SandboxError, SandboxManager, SandboxPolicy, SandboxType, SandboxViolation,
    SandboxViolationKind, SpawnOptions,
};
use tokio::io::AsyncReadExt;

async fn classify_failed_command(
    manager: &SandboxManager,
    program: &str,
    target: &Path,
) -> SandboxViolation {
    let options = SpawnOptions {
        env: Some(vec![("LC_ALL".into(), "C".into())]),
        ..Default::default()
    };
    let mut child = manager
        .spawn_relayed(program, &[target.to_str().unwrap().into()], &options)
        .unwrap();
    let mut stderr = String::new();
    child
        .child_mut()
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .await
        .unwrap();
    assert!(!child.child_mut().wait().await.unwrap().success());
    manager
        .classify_relay_denial(&child, &options, &stderr, Some(program))
        .unwrap_or_else(|| panic!("unclassified sandbox failure: {stderr:?}"))
}

#[tokio::test]
async fn landlock_reports_real_read_and_write_denials_from_relay_stderr() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let outside = fixture.path().join("outside");
    let guarded = fixture.path().join("guarded");
    for dir in [&workspace, &outside, &guarded] {
        std::fs::create_dir(dir).unwrap();
    }
    let secret = guarded.join("credential");
    std::fs::write(&secret, "dummy credential").unwrap();
    let target = outside.join("build output");
    let policy = SandboxPolicy::workspace_write(&workspace).with_unreadable_paths(vec![guarded]);
    let manager = match SandboxManager::with_type(SandboxType::LinuxLandlock, policy, &workspace) {
        Ok(manager) => manager,
        Err(SandboxError::Unavailable { reason, .. }) if reason.contains("running kernel") => {
            return;
        }
        Err(error) => panic!("could not prepare Landlock: {error}"),
    };
    let card = classify_failed_command(&manager, "/bin/cat", &secret).await;
    assert_eq!(card.kind, SandboxViolationKind::ReadDenied { path: secret });
    assert!(card.suggested_retry.is_none());

    let card = classify_failed_command(&manager, "/bin/touch", &target).await;
    assert_eq!(
        card.kind,
        SandboxViolationKind::WriteDenied {
            path: target.clone()
        }
    );
    assert!(card.suggested_retry.is_none());
    assert!(!target.exists());
}
