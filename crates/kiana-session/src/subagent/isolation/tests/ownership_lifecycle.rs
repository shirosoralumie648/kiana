use super::*;

#[cfg(unix)]
#[test]
fn sweep_skips_records_owned_by_a_live_process() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let mut ownership = reflink_ownership(&state, "id-live");
    // 用真实存活的子进程充当“另一个正在运行的 kiana 进程”。
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn live process");
    ownership.pid = Some(child.id());
    write_ownership_record(&ownership).expect("write");

    let report = sweep_ownership_records(&state);
    assert_eq!(report.records, 1, "{report:?}");
    assert_eq!(report.skipped_live.len(), 1, "{report:?}");
    assert_eq!(report.cleaned, 0, "{report:?}");
    assert!(
        ownership.workspace_root.exists(),
        "another live process still owns the workspace"
    );
    assert!(ownership.record_path().exists());
    assert!(matches!(
        claim_workspace_ownership(&ownership.workspace_root),
        Err(IsolationError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));

    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn sweep_preserves_referenced_workspace_despite_pid_reuse() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path();
    let pid = std::process::id();
    let token = current_process_start_token().expect("start token");
    let mut live = reflink_ownership(state, "live");
    live.pid = Some(pid);
    live.process_start_token = Some(token.clone());
    write_ownership_record(&live).expect("write owner");

    let mut stale = reflink_ownership(state, "reused");
    stale.pid = Some(pid);
    stale.process_start_token = Some(format!("{token}0"));
    write_ownership_record(&stale).expect("write stale owner");

    let report = sweep_ownership_records_with_keep(state, &[pid]);
    assert_eq!(report.skipped_live.len(), 2);
    assert!(stale.workspace_root.is_dir());

    let report = sweep_ownership_records(state);
    assert_eq!(report.skipped_live, vec![live.record_path()]);
    assert_eq!(report.cleaned, 1);
    assert!(live.workspace_root.is_dir());
    assert!(!stale.workspace_root.exists());
}

#[test]
fn sweeping_and_claiming_respect_the_same_directory_lock() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path();
    let ownership = reflink_ownership(state, "resuming");
    write_ownership_record(&ownership).expect("write owner");
    let workspace = adopt_workspace(&ownership.workspace_root).expect("adopt");
    let lock = ownership_claim::try_lock_ownership(state)
        .expect("open lock")
        .expect("unheld lock");

    let report = sweep_ownership_records(state);
    assert_eq!(report.skipped_live, vec![ownership.record_path()]);
    assert!(matches!(
        workspace.claim(),
        Err(IsolationError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));
    drop(lock);

    workspace.claim().expect("claim after lock release");
    let fresh = load_ownership_record(&ownership.record_path(), state).expect("load owner");
    assert_eq!(fresh.pid, Some(std::process::id()));
    assert_eq!(fresh.process_start_token, current_process_start_token());
}

#[cfg(windows)]
#[test]
fn worktree_round_trips_windows_paths() {
    use std::path::{Component, Prefix};

    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("中文 仓库");
    init_repo(&repo);
    let sub = repo.join("源 目录");
    write(&sub.join("内容.txt"), b"base");
    run_git(&repo, &["add", "."]).expect("add");
    run_git(&repo, &["commit", "-q", "-m", "中文文件"]).expect("commit");
    let list = || run_git(&repo, &["worktree", "list", "--porcelain"]).expect("list");
    let before = list();
    let options = IsolationOptions::default();
    let workspace = create_workspace(IsolationMode::Worktree, &sub, &options).expect("worktree");
    let ownership = workspace.ownership();
    let record = ownership.record_path();
    for path in [
        workspace.root(),
        workspace.repo_root(),
        ownership.state_dir.as_path(),
        ownership.git_root.as_deref().expect("git root"),
        &record,
    ] {
        assert!(
            matches!(
                path.components().next(),
                Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
            ),
            "unexpected path {}",
            path.display()
        );
        assert!(path.exists());
    }
    let adopted = adopt_workspace(workspace.root()).expect("same session can resume");
    assert_eq!(adopted.root(), workspace.root());
    assert_eq!(
        adopted.ownership().original_root,
        sub.canonicalize().unwrap()
    );
    assert_ne!(
        adopted.ownership().original_root,
        repo.canonicalize().unwrap()
    );
    assert!(adopt_workspace(&repo).is_none());
    let file = workspace.root().join("内容.txt");
    assert_eq!(std::fs::read(&file).unwrap(), b"base");
    let baseline = workspace.capture_baseline(&options).expect("baseline");
    write(&file, b"updated");
    assert_eq!(std::fs::read(sub.join("内容.txt")).unwrap(), b"base");
    let delta = capture_delta(workspace.repo_root(), &baseline, &options).expect("delta");
    apply_patch(&repo, &delta.root_patch()).expect("apply");
    assert_eq!(std::fs::read(sub.join("内容.txt")).unwrap(), b"updated");
    let mut old = ownership.clone();
    old.state_dir = old.state_dir.canonicalize().unwrap();
    old.workspace_root = old.workspace_root.canonicalize().unwrap();
    old.worktree_path = Some(workspace.repo_root().canonicalize().unwrap());
    workspace.cleanup().expect("cleanup");
    // A missing checkout is common when cleaning an earlier Windows record.
    validate_ownership_targets(&old, &ownership.state_dir).expect("legacy path");
    validate_ownership_targets(ownership, &old.state_dir).expect("ordinary path");
    old.worktree_path = Some(old.state_dir.join("worktrees").join("sibling"));
    assert!(validate_ownership_targets(&old, &ownership.state_dir).is_err());
    assert!(!record.exists());
    assert!(!workspace.repo_root().exists());
    assert_eq!(list(), before);
}

#[cfg(windows)]
#[test]
fn git_worktree_long_path_error_keeps_the_cause_and_suggests_a_shorter_path() {
    let error = IsolationError::GitCommand {
        args: "worktree add".into(),
        status: Some(128),
        stderr: "cannot prepare checkout".into(),
    };
    let long_path = Path::new(r"C:\repo")
        .join("a".repeat(140))
        .join("b".repeat(116));
    let message = add_worktree_error(error, &long_path).to_string();
    assert!(message.contains("cannot prepare checkout"));
    assert!(message.contains("shorter project or state directory"));
}
