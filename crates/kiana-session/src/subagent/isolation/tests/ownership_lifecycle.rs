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
