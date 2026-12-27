use kiana_policy::{
    ActionKind, PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision,
};
use serde_json::json;
use std::path::PathBuf;

fn engine(mode: PermissionMode, cwd: &std::path::Path) -> PermissionEngine {
    PermissionEngine::new(PermissionPolicy::new(mode, cwd))
}

#[test]
fn session_directory_grant_covers_nested_reads_but_not_other_dirs() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let sub = outside.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let a = outside.path().join("a.txt");
    let b = sub.join("b.txt");
    let other = tempfile::tempdir().unwrap();
    let c = other.path().join("c.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();

    let eng = engine(PermissionMode::Workspace, ws.path());
    let first = PermissionRequest::from_tool_call("read", &json!({"path":a}), ws.path());
    assert!(matches!(
        eng.evaluate(&first),
        PermissionDecision::Ask { .. }
    ));
    assert_eq!(
        first.session_read_directory().as_deref(),
        Some(outside.path())
    );
    assert!(eng.record_session_read_directory(&first));

    let second = PermissionRequest::from_tool_call("read", &json!({"path":b}), ws.path());
    assert!(matches!(
        eng.evaluate(&second),
        PermissionDecision::Allow { .. }
    ));
    let grep = PermissionRequest::from_tool_call(
        "grep",
        &json!({"pattern":"B","path":outside.path().to_str().unwrap()}),
        ws.path(),
    );
    assert!(matches!(
        eng.evaluate(&grep),
        PermissionDecision::Allow { .. }
    ));

    let elsewhere = PermissionRequest::from_tool_call("read", &json!({"path":c}), ws.path());
    assert!(matches!(
        eng.evaluate(&elsewhere),
        PermissionDecision::Ask { .. }
    ));

    // Non-read actions and non-builtin lookalike tools must never reuse a read directory grant.
    let write = PermissionRequest::from_tool_call(
        "write",
        &json!({"path":sub.join("x.txt"),"content":"x"}),
        ws.path(),
    );
    assert_eq!(write.session_read_directory(), None);
    assert!(matches!(
        eng.evaluate(&write),
        PermissionDecision::Ask { .. }
    ));
    let custom =
        PermissionRequest::from_tool_call_with("read", &json!({"path":b}), ws.path(), false);
    assert_eq!(custom.session_read_directory(), None);
    assert!(!eng.is_session_allowed(&custom));
}

#[test]
fn grep_ls_target_directory_vs_file_parent_and_revocation() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = outside.path().join("logs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.log");
    std::fs::write(&file, "log line").unwrap();

    let eng = engine(PermissionMode::Workspace, ws.path());
    let ls_dir =
        PermissionRequest::from_tool_call("ls", &json!({"path":dir.to_str().unwrap()}), ws.path());
    assert_eq!(
        ls_dir.session_read_directory().as_deref(),
        Some(dir.as_path())
    );
    let grep_file = PermissionRequest::from_tool_call(
        "grep",
        &json!({"pattern":"log","path":file.to_str().unwrap()}),
        ws.path(),
    );
    assert_eq!(
        grep_file.session_read_directory().as_deref(),
        Some(dir.as_path())
    );

    assert!(eng.record_session_read_directory(&ls_dir));
    let labels = eng.session_rules();
    assert_eq!(labels.len(), 1);
    assert!(labels[0].1.contains("logs"), "{}", labels[0].1);
    assert!(eng.revoke_session_rule(labels[0].0));
    assert!(matches!(
        eng.evaluate(&ls_dir),
        PermissionDecision::Ask { .. }
    ));

    assert!(eng.record_session_read_directory(&ls_dir));
    eng.clear_session_allow();
    assert!(matches!(
        eng.evaluate(&ls_dir),
        PermissionDecision::Ask { .. }
    ));
}

#[test]
fn remote_requests_never_offer_or_reuse_directory_grants() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = outside.path().join("logs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("app.log");
    std::fs::write(&file, "log line").unwrap();

    let eng = engine(PermissionMode::Workspace, ws.path());
    // Local sessions keep inferring the target directory from the local filesystem.
    let local_ls =
        PermissionRequest::from_tool_call("ls", &json!({"path":dir.to_str().unwrap()}), ws.path());
    assert_eq!(
        local_ls.session_read_directory().as_deref(),
        Some(dir.as_path())
    );

    // Remote sessions cannot inspect the remote filesystem, so no directory grant is inferred.
    let remote_ls =
        PermissionRequest::from_tool_call("ls", &json!({"path":dir.to_str().unwrap()}), ws.path())
            .with_remote();
    assert_eq!(remote_ls.session_read_directory(), None);
    assert!(!eng.record_session_read_directory(&remote_ls));
    assert!(eng.session_rules().is_empty());
    let remote_grep = PermissionRequest::from_tool_call(
        "grep",
        &json!({"pattern":"log","path":dir.to_str().unwrap()}),
        ws.path(),
    )
    .with_remote();
    assert_eq!(remote_grep.session_read_directory(), None);

    // A local directory grant must not authorize remote reads at the same path.
    let local_read = PermissionRequest::from_tool_call("read", &json!({"path":file}), ws.path());
    assert!(eng.record_session_read_directory(&local_read));
    let remote_read =
        PermissionRequest::from_tool_call("read", &json!({"path":file}), ws.path()).with_remote();
    assert!(!eng.is_session_allowed(&remote_read));
}

#[test]
fn explicit_deny_rule_still_beats_session_directory_grant() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let a = outside.path().join("a.txt");
    let b = outside.path().join("b.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    let eng = engine(PermissionMode::Workspace, ws.path());
    let first = PermissionRequest::from_tool_call("read", &json!({"path":a}), ws.path());
    assert!(eng.record_session_read_directory(&first));
    eng.add_rules([PermissionRule::PathPrefix {
        prefix: PathBuf::from(outside.path()),
        actions: Some(vec![ActionKind::Read]),
        decision: RuleDecision::Deny,
        reason: Some("policy blocked".into()),
    }]);
    let second = PermissionRequest::from_tool_call("read", &json!({"path":b}), ws.path());
    assert!(matches!(
        eng.evaluate(&second),
        PermissionDecision::Deny { .. }
    ));
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_not_covered_by_directory_grant() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let secret = tempfile::tempdir().unwrap();
    std::fs::write(secret.path().join("secret.txt"), "s").unwrap();
    let a = outside.path().join("a.txt");
    std::fs::write(&a, "A").unwrap();
    std::os::unix::fs::symlink(secret.path(), outside.path().join("link")).unwrap();

    let eng = engine(PermissionMode::Workspace, ws.path());
    let first = PermissionRequest::from_tool_call("read", &json!({"path":a}), ws.path());
    assert!(eng.record_session_read_directory(&first));
    let escaped = PermissionRequest::from_tool_call(
        "read",
        &json!({"path":outside.path().join("link/secret.txt")}),
        ws.path(),
    );
    assert!(matches!(
        eng.evaluate(&escaped),
        PermissionDecision::Ask { .. }
    ));
}
