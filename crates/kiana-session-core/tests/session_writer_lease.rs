//! I-01：会话 writer lease 的跨进程 Busy、进程内共享与外部条目采纳。
//!
//! 跨进程测试通过重新执行本测试二进制（`current_exe`）完成：子进程走
//! `child_writer_attempt`，父进程已持有 lease，子进程的 append 必须得到 `SessionBusy`
//! 且不修改文件。另一个测试确认子进程跳过析构直接退出后，内核释放锁，残留锁文件可回收。

use crate::common;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Barrier;

use common::{temp_dir, user_message};
use kiana_session_core::compaction_support::{
    CommitTransaction, CompactionCommitError, HistorySnapshot, append_compaction_transactional,
};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};

const CHILD_ENV: &str = "KIANA_SESSION_LEASE_CHILD";
const PATH_ENV: &str = "KIANA_SESSION_LEASE_PATH";

fn temp_path(prefix: &str) -> (tempfile::TempDir, String) {
    let temp = temp_dir(prefix);
    let dir = temp.path().to_string_lossy().into_owned();
    std::fs::create_dir_all(&dir).unwrap();
    (temp, dir)
}

fn new_session_path(dir: &str) -> (String, SessionManager) {
    let mut manager = SessionManager::create(dir, Some(dir), None).unwrap();
    manager.append_message(user_message("first", 0)).unwrap();
    let path = manager.get_session_file().unwrap().to_string();
    (path, manager)
}

/// 子进程测试体：仅在设置 `KIANA_SESSION_LEASE_CHILD` 时执行。
///
/// 正常测试运行（无环境变量）时直接返回，不产生副作用。
#[test]
fn child_writer_attempt() {
    let Ok(mode) = std::env::var(CHILD_ENV) else {
        return;
    };
    let path = std::env::var(PATH_ENV).expect("child path");
    let mut manager = SessionManager::open(&path, None, None).expect("child open");
    if mode == "exit-with-lock" {
        manager.acquire_existing_writer_lease().expect("child lock");
        std::process::exit(27);
    }
    match manager.append_message(user_message("child", 1)) {
        Err(error) if error.to_string().contains("busy") => {
            println!("CHILD_BUSY");
            std::process::exit(0);
        }
        other => {
            eprintln!("child expected SessionBusy, got: {other:?}");
            std::process::exit(1);
        }
    }
}

#[test]
fn cross_process_writer_gets_busy_without_touching_the_file() {
    let (_temp, dir) = temp_path("kiana-lease-cross-");
    let (path, _parent) = new_session_path(&dir);
    let before = std::fs::read(&path).unwrap();

    let exe = std::env::current_exe().unwrap();
    let output = std::process::Command::new(exe)
        .arg("--exact")
        .arg(test_name!("child_writer_attempt"))
        .arg("--nocapture")
        .env(CHILD_ENV, "expect-busy")
        .env(PATH_ENV, &path)
        .output()
        .expect("spawn child test process");

    assert!(
        output.status.success(),
        "child should observe SessionBusy; status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("CHILD_BUSY"),
        "child test did not actually run the busy path; stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "a busy writer must not write a single byte"
    );
}

#[test]
fn cross_process_exit_releases_kernel_lock_and_next_writer_cleans_sidecar() {
    let (_temp, dir) = temp_path("kiana-lease-crash-");
    let (path, parent) = new_session_path(&dir);
    let name = Path::new(&path).file_name().unwrap().to_string_lossy();
    let sidecar = Path::new(&dir).join(format!(".{name}.lock"));
    assert!(sidecar.exists());
    drop(parent);
    assert!(!sidecar.exists());

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!("child_writer_attempt")])
        .env(CHILD_ENV, "exit-with-lock")
        .env(PATH_ENV, &path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(27));
    assert!(
        sidecar.exists(),
        "child exited without running its destructor"
    );

    let mut reopened = SessionManager::open(&path, None, None).unwrap();
    reopened
        .append_message(user_message("after exit", 1))
        .unwrap();
    drop(reopened);
    assert!(!sidecar.exists());
}

#[test]
fn concurrent_appends_from_stale_opens_and_clones_all_follow_the_disk_tip() {
    let (_temp, dir) = temp_path("kiana-lease-threads-");
    let (path, mut first) = new_session_path(&dir);
    let stale = [
        SessionManager::open(&path, None, None).unwrap(),
        first.clone(),
        SessionManager::open(&path, None, None).unwrap(),
        first.clone(),
    ];
    let start = Barrier::new(stale.len());
    let head = first
        .append_message(user_message("main handle", 1))
        .unwrap();
    let ids = std::thread::scope(|scope| {
        stale
            .into_iter()
            .enumerate()
            .map(|(worker, mut manager)| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    (0..8)
                        .map(|index| {
                            manager
                                .append_custom_entry(
                                    "worker",
                                    Some(serde_json::json!([worker, index])),
                                )
                                .unwrap()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect::<HashSet<_>>()
    });
    let reopened = SessionManager::open(&path, None, None).unwrap();
    let entries = reopened.get_entries();
    assert_eq!(ids.len(), 32);
    assert_eq!(entries.len(), ids.len() + 2);
    assert_eq!(entries[1].id(), head);
    assert_eq!(
        entries[2..]
            .iter()
            .map(|entry| entry.id().to_owned())
            .collect::<HashSet<_>>(),
        ids
    );
    for pair in entries.windows(2) {
        assert_eq!(pair[1].parent_id(), Some(pair[0].id()));
    }
    assert_eq!(reopened.get_branch(None).len(), entries.len());
}

#[test]
fn explicit_local_branch_survives_adoption_of_another_handles_write() {
    let (_temp, dir) = temp_path("kiana-lease-branch-");
    let (path, mut first) = new_session_path(&dir);
    let branch_from = first.get_leaf_id().unwrap().to_owned();
    let mut second = first.clone();
    second.branch(&branch_from).unwrap();
    let sibling = first.append_message(user_message("sibling", 1)).unwrap();
    let chosen = second.append_message(user_message("chosen", 2)).unwrap();

    assert!(second.get_entry(&sibling).is_some());
    assert_eq!(
        second.get_entry(&chosen).unwrap().parent_id(),
        Some(branch_from.as_str())
    );
    assert!(
        SessionManager::open(&path, None, None)
            .unwrap()
            .get_entry(&sibling)
            .is_some()
    );
}

#[test]
fn compaction_snapshot_rejects_branch_and_external_changes() {
    let (_temp, dir) = temp_path("kiana-lease-compact-");
    let (path, mut first) = new_session_path(&dir);
    let root = first.get_leaf_id().unwrap().to_owned();
    let tip = first.append_message(user_message("second", 1)).unwrap();
    let snapshot = HistorySnapshot::capture(&first);
    first.branch(&root).unwrap();
    assert!(!snapshot.matches(&first));
    first.reset_leaf();
    assert!(!snapshot.matches(&first));
    first.branch(&tip).unwrap();
    assert!(snapshot.matches(&first));

    let transaction = CommitTransaction::begin(&first);
    let mut second = SessionManager::open(&path, None, None).unwrap();
    let foreign = second.append_message(user_message("external", 2)).unwrap();
    let result = append_compaction_transactional(
        &mut first, &snapshot, "summary", None, 100.0, None, None, None,
    );
    assert!(matches!(
        result,
        Err(CompactionCommitError::ConcurrentModification)
    ));
    transaction.rollback(&mut first);
    assert!(first.get_entry(&foreign).is_some());
    assert_eq!(
        SessionManager::open(&path, None, None)
            .unwrap()
            .get_entries()
            .len(),
        3
    );
}

#[test]
fn same_process_managers_share_one_lease_and_adopt_foreign_entries() {
    let (_temp, dir) = temp_path("kiana-lease-shared-");
    let (path, mut first) = new_session_path(&dir);
    let mut second = SessionManager::open(&path, Some(&dir), None).unwrap();

    let custom_id = second
        .append_custom_entry("foreign-entry", Some(serde_json::json!({"from": "second"})))
        .unwrap();
    let message_id = first.append_message(user_message("from first", 2)).unwrap();

    let branch = first.get_branch(None);
    assert!(
        branch.iter().any(|entry| entry.id() == custom_id),
        "first manager must adopt the second manager's entry"
    );
    let appended = branch
        .iter()
        .find(|entry| entry.id() == message_id)
        .expect("appended message");
    match appended {
        SessionEntry::Message(message) => {
            assert_eq!(
                message.parent_id.as_deref(),
                Some(custom_id.as_str()),
                "parentId must be recomputed against the adopted leaf"
            );
        }
        other => panic!("expected message entry, got {other:?}"),
    }
}

#[test]
fn deleted_session_file_is_not_resurrected() {
    let (_temp, dir) = temp_path("kiana-lease-missing-");
    let (path, mut manager) = new_session_path(&dir);
    std::fs::remove_file(&path).unwrap();

    let error = manager
        .append_message(user_message("after delete", 3))
        .expect_err("append after deletion must fail");
    assert!(
        error.to_string().contains("removed"),
        "expected SessionFileMissing, got: {error}"
    );
    assert!(
        !std::path::Path::new(&path).exists(),
        "append must not recreate a deleted session file"
    );
}
