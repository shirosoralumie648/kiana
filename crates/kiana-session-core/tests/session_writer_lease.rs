//! I-01：会话 writer lease 的跨进程 Busy、进程内共享与外部条目采纳。
//!
//! 跨进程测试通过重新执行本测试二进制（`current_exe`）完成：子进程走
//! `child_writer_attempt`，父进程已持有 lease，子进程的 append 必须得到 `SessionBusy`
//! 且不修改文件。另一个测试确认子进程跳过析构直接退出后，内核释放锁，残留锁文件可回收。

use crate::common;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, Instant};

use common::{TempProject, user_message};
use kiana_session_core::compaction_support::{
    CommitTransaction, CompactionCommitError, HistorySnapshot, append_compaction_transactional,
};
use kiana_session_core::session_manager::{
    CURRENT_SESSION_VERSION, SessionEntry, SessionManager, SessionManagerError,
};
use kiana_session_core::session_writer_lease::{
    DEFAULT_TAKEOVER_TIMEOUT, SessionLeaseOwner, SessionWriterLease, is_busy_with_owner,
    read_owner, takeover_requested,
};

const CHILD_ENV: &str = "KIANA_SESSION_LEASE_CHILD";
const PATH_ENV: &str = "KIANA_SESSION_LEASE_PATH";
const READY_ENV: &str = "KIANA_SESSION_LEASE_READY";

fn temp_path(prefix: &str) -> (TempProject, String) {
    let temp = TempProject::with_prefix(prefix);
    let dir = temp.scratch_dir().to_string_lossy().into_owned();
    (temp, dir)
}

fn new_session_path(dir: &str) -> (String, SessionManager) {
    let mut manager = SessionManager::create(dir, Some(dir), None).unwrap();
    manager.append_message(user_message("first", 0)).unwrap();
    let path = manager.get_session_file().unwrap().to_string();
    (path, manager)
}

#[test]
fn exclusive_open_never_migrates_a_session_owned_in_this_process() {
    let (_temp, dir) = temp_path("kiana-exclusive-old-");
    let path = Path::new(&dir).join("old.jsonl");
    let original = format!(
        "{{\"type\":\"session\",\"id\":\"old\",\"version\":1,\"timestamp\":\"2025-01-01T00:00:00.000Z\",\"cwd\":{}}}\n",
        kiana_json::stringify(&serde_json::json!(dir))
    );
    std::fs::write(&path, &original).unwrap();
    let fresh = SessionWriterLease::try_acquire_fresh(&path).unwrap();
    assert!(
        SessionManager::open(path.to_str().unwrap(), None, None)
            .unwrap_err()
            .is_session_busy()
    );
    assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
    drop(fresh);
    let holder = SessionWriterLease::acquire(&path).unwrap();
    let path_str = path.to_str().unwrap();
    let error = SessionManager::open_exclusive(path_str, None, None).unwrap_err();
    assert!(error.is_session_busy());
    assert!(
        SessionManager::continue_recent_exclusive(&dir, Some(&dir))
            .unwrap_err()
            .is_session_busy()
    );
    assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
    assert!(!takeover_requested(&path));
    drop(holder);
    let owner = SessionManager::open_exclusive(path_str, None, None).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), original.as_bytes());
    assert!(
        SessionManager::open_exclusive(path_str, None, None)
            .unwrap_err()
            .is_session_busy()
    );
    assert!(!takeover_requested(&path));
    let mut cloned = owner.clone();
    cloned.append_message(user_message("clone", 2)).unwrap();
    drop(cloned);
    drop(owner);
    assert!(SessionManager::continue_recent_exclusive(&dir, Some(&dir)).is_ok());
}

#[test]
fn fresh_initialization_blocks_normal_writer_until_guard_is_released() {
    let (_temp, dir) = temp_path("kiana-exclusive-handoff-");
    let (path, owner) = new_session_path(&dir);
    drop(owner);
    let before = std::fs::read(&path).unwrap();
    let guard = SessionWriterLease::try_acquire_fresh(Path::new(&path)).unwrap();
    let mut normal = SessionManager::open(&path, None, None).unwrap();
    assert!(
        normal
            .append_message(user_message("blocked", 1))
            .unwrap_err()
            .is_session_busy()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!takeover_requested(Path::new(&path)));
    drop(guard);
    normal.append_message(user_message("allowed", 2)).unwrap();
}

#[test]
fn exclusive_open_failure_releases_the_initialization_guard() {
    let (_temp, dir) = temp_path("kiana-exclusive-invalid-");
    let path = Path::new(&dir).join("invalid.jsonl");
    std::fs::write(&path, b"not a session\n").unwrap();
    assert!(SessionManager::open_exclusive(path.to_str().unwrap(), None, None).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"not a session\n");
    assert!(SessionWriterLease::try_acquire_fresh(&path).is_ok());
    assert!(!takeover_requested(&path));
}

#[test]
fn simultaneous_exclusive_opens_have_only_one_writer() {
    let (_temp, dir) = temp_path("kiana-exclusive-race-");
    let (path, owner) = new_session_path(&dir);
    drop(owner);
    let start = std::sync::Arc::new(Barrier::new(3));
    let finish = std::sync::Arc::new(Barrier::new(3));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            let start = start.clone();
            let finish = finish.clone();
            std::thread::spawn(move || {
                start.wait();
                let result = SessionManager::open_exclusive(&path, None, None);
                let success = result.is_ok();
                finish.wait();
                if let Err(error) = &result {
                    assert!(error.is_session_busy());
                }
                success
            })
        })
        .collect();
    start.wait();
    finish.wait();
    assert_eq!(
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|success| *success)
            .count(),
        1
    );
}

#[test]
fn exclusive_open_handles_new_nested_session_path() {
    let (_temp, dir) = temp_path("kiana-exclusive-new-");
    let path = Path::new(&dir).join("new/sub/session.jsonl");
    let path_str = path.to_str().unwrap();
    let mut manager = SessionManager::open_exclusive(path_str, None, None).unwrap();
    manager.append_message(user_message("new", 1)).unwrap();
    assert!(
        SessionManager::open_exclusive(path_str, None, None)
            .unwrap_err()
            .is_session_busy()
    );
    assert!(!takeover_requested(&path));
}

#[cfg(unix)]
#[test]
fn exclusive_open_normalizes_relative_path_with_missing_parent() {
    let (_temp, dir) = temp_path("kiana-exclusive-relative-");
    let path = Path::new(&dir).join("missing/sub/session.jsonl");
    let cwd = std::env::current_dir().unwrap();
    let mut relative = PathBuf::new();
    for _ in cwd
        .components()
        .filter(|part| matches!(part, std::path::Component::Normal(_)))
    {
        relative.push("..");
    }
    relative.push(path.strip_prefix("/").unwrap());
    let path_str = relative.to_str().unwrap();
    let mut manager = SessionManager::open_exclusive(path_str, None, None).unwrap();
    manager.append_message(user_message("relative", 1)).unwrap();
    assert!(
        SessionManager::open_exclusive(path.to_str().unwrap(), None, None)
            .unwrap_err()
            .is_session_busy()
    );
}

fn wait_for_ready(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < deadline, "子进程没有在 10 秒内就绪");
        std::thread::sleep(Duration::from_millis(10));
    }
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
    let ready = std::env::var(READY_ENV).map(PathBuf::from).ok();
    match mode.as_str() {
        "exit-with-lock" => {
            let mut manager = SessionManager::open(&path, None, None).expect("child open");
            manager.acquire_existing_writer_lease().expect("child lock");
            std::process::exit(27);
        }
        // 只拿 writer lease、不打开 SessionManager，用来模拟旧版本文件被旧进程占用。
        "hold-lease-until-takeover" => {
            let lease = SessionWriterLease::acquire(Path::new(&path)).expect("child lease");
            std::fs::write(ready.expect("ready path"), b"ready").unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !takeover_requested(Path::new(&path)) {
                if Instant::now() >= deadline {
                    eprintln!("child never saw takeover request");
                    std::process::exit(1);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(lease);
            std::process::exit(0);
        }
        // 持锁后等待父进程强杀，模拟原窗口崩溃。
        "hold-lease-sleep" => {
            let _lease = SessionWriterLease::acquire(Path::new(&path)).expect("child lease");
            std::fs::write(ready.expect("ready path"), b"ready").unwrap();
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        // 新窗口接手并写入一条消息。
        "takeover-and-append" => {
            let mut manager =
                SessionManager::open_with_takeover(&path, None, None, DEFAULT_TAKEOVER_TIMEOUT)
                    .expect("child takeover");
            manager
                .append_message(user_message("takeover", 9))
                .expect("child append");
            println!("CHILD_TOOK_OVER");
            return; // 正常退出，让 SessionManager 释放写租约。
        }
        _ => {}
    }
    let mut manager = SessionManager::open(&path, None, None).expect("child open");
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

#[test]
fn owner_metadata_is_private_and_cleaned_when_owner_is_gone() {
    let (_temp, dir) = temp_path("kiana-lease-owner-");
    let path = Path::new(&dir).join("session.jsonl");
    std::fs::write(&path, b"").unwrap();
    let name = path.file_name().unwrap().to_string_lossy();
    let owner_path = Path::new(&dir).join(format!(".{name}.lock.owner.json"));
    let lock_path = Path::new(&dir).join(format!(".{name}.lock"));

    let lease =
        SessionWriterLease::acquire_with_session(&path, "owner-session").expect("owner lease");
    let owner = read_owner(&path).expect("owner metadata");
    assert_eq!(owner.pid, std::process::id());
    assert_eq!(owner.session_id.as_deref(), Some("owner-session"));
    assert!(!owner.acquired_at.is_empty());
    assert!(owner.is_alive());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&owner_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "owner metadata must not be group/world readable"
        );
    }
    let busy = is_busy_with_owner(&path).expect("busy with owner");
    assert_eq!(busy.pid, std::process::id());
    drop(lease);
    assert!(is_busy_with_owner(&path).is_none());
    assert!(!owner_path.exists());
    assert!(!lock_path.exists());

    // 进程崩溃留下的 sidecar 与 owner 元数据：锁没人持有，查询时自动清理。
    std::fs::write(&lock_path, b"").unwrap();
    std::fs::write(
        &owner_path,
        serde_json::json!({
            "pid": u32::MAX - 1,
            "processStartToken": "dead",
            "sessionId": "ghost",
            "acquiredAt": "2026-01-01T00:00:00.000Z",
        })
        .to_string(),
    )
    .unwrap();
    assert!(is_busy_with_owner(&path).is_none());
    assert!(!lock_path.exists(), "stale sidecar should be reclaimed");
    assert!(
        !owner_path.exists(),
        "dead owner metadata should be removed"
    );

    // 只写了 owner 元数据、没有锁文件：同样按空闲处理并清理。
    std::fs::write(&owner_path, b"{\"pid\":1}").unwrap();
    assert!(is_busy_with_owner(&path).is_none());
    assert!(!owner_path.exists());

    // 缺失启动 token 时只按 PID 判断，不能误清活进程；token 不匹配才算旧进程。
    let live_without_token = SessionLeaseOwner {
        pid: std::process::id(),
        process_start_token: None,
        session_id: None,
        acquired_at: String::new(),
    };
    assert!(live_without_token.is_alive());
    let live_wrong_token = SessionLeaseOwner {
        process_start_token: Some("not-this-process".to_string()),
        ..live_without_token.clone()
    };
    assert!(!live_wrong_token.is_alive());
    let dead = SessionLeaseOwner {
        pid: u32::MAX - 1,
        process_start_token: None,
        session_id: None,
        acquired_at: String::new(),
    };
    assert!(!dead.is_alive());
}

#[test]
fn takeover_waits_for_old_writer_to_downgrade_without_losing_entries() {
    let (_temp, dir) = temp_path("kiana-lease-takeover-");
    let (path, mut old) = new_session_path(&dir);
    old.acquire_existing_writer_lease().unwrap();
    let before = old.get_entries().len();

    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!("child_writer_attempt"), "--nocapture"])
        .env(CHILD_ENV, "takeover-and-append")
        .env(PATH_ENV, &path)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn takeover child");
    let deadline = Instant::now() + DEFAULT_TAKEOVER_TIMEOUT;
    while !old.takeover_requested() {
        assert!(Instant::now() < deadline, "旧写者没有看到接手请求");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(is_busy_with_owner(Path::new(&path)).is_some());
    old.release_writer_lease();
    assert!(old.is_read_only());

    let output = child.wait_with_output().unwrap();
    let exited = Instant::now();
    assert!(
        output.status.success(),
        "child takeover failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("CHILD_TOOK_OVER"));

    // 原写者降级后继续只读跟随，新写者写入的消息被采纳。
    assert!(old.adopt_external_entries().unwrap());
    assert_eq!(old.get_entries().len(), before + 1);
    assert!(old.append_message(user_message("blocked", 10)).is_err());

    let reopened = SessionManager::open(&path, None, None).unwrap();
    assert_eq!(reopened.get_entries().len(), before + 1);
    let messages = reopened
        .get_branch(None)
        .into_iter()
        .filter(|entry| matches!(entry, SessionEntry::Message(_)))
        .count();
    assert_eq!(messages, 2, "原消息与接手后写入的消息都必须在，且不重复");
    let last = reopened.get_leaf_id().unwrap().to_owned();
    drop(reopened);

    // 新窗口正常退出后，原窗口可以直接接回，并接在子进程的消息后继续写入。
    old.upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT).unwrap();
    assert!(exited.elapsed() < Duration::from_secs(5));
    let id = old.append_message(user_message("resumed", 11)).unwrap();
    let reopened = SessionManager::open(&path, None, None).unwrap();
    let entries = reopened.get_entries();
    assert_eq!(entries.len(), before + 2);
    assert_eq!(entries.last().unwrap().id(), id);
    assert_eq!(entries.last().unwrap().parent_id(), Some(last.as_str()));
}

#[test]
fn killed_writer_can_be_taken_over_within_timeout() {
    let (_temp, dir) = temp_path("kiana-lease-kill-");
    let (path, parent) = new_session_path(&dir);
    drop(parent);
    let ready = Path::new(&dir).join("ready");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!("child_writer_attempt")])
        .env(CHILD_ENV, "hold-lease-sleep")
        .env(PATH_ENV, &path)
        .env(READY_ENV, &ready)
        .spawn()
        .expect("spawn sleeping child");
    wait_for_ready(&ready);
    let busy = is_busy_with_owner(Path::new(&path)).expect("child holds lease");
    assert_eq!(busy.pid, child.id());
    assert!(read_owner(Path::new(&path)).is_some());

    child.kill().unwrap();
    let _ = child.wait();
    let started = Instant::now();
    let mut manager =
        SessionManager::open_with_takeover(&path, None, None, DEFAULT_TAKEOVER_TIMEOUT)
            .expect("takeover after kill");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "原进程不在后应立刻能接手"
    );
    manager
        .append_message(user_message("after kill", 11))
        .unwrap();
    let owner = read_owner(Path::new(&path)).expect("new owner metadata");
    assert_eq!(owner.pid, std::process::id());
    assert_eq!(
        SessionManager::open(&path, None, None)
            .unwrap()
            .get_entries()
            .len(),
        2
    );
}

#[test]
fn twenty_takeovers_keep_every_entry_once() {
    let (_temp, dir) = temp_path("kiana-lease-handoff-");
    let (path, mut writer) = new_session_path(&dir);
    let mut reader = SessionManager::open_read_only(&path, None, None).unwrap();
    let mut expected = vec![writer.get_leaf_id().unwrap().to_owned()];
    for round in 0..20 {
        // 当前写者降级，只读方接手并写入一条，然后交换角色。
        writer.release_writer_lease();
        assert!(writer.is_read_only());
        reader.adopt_external_entries().unwrap();
        reader.upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT).unwrap();
        let id = reader
            .append_message(user_message(&format!("round-{round}"), round as i64 + 2))
            .unwrap();
        expected.push(id);
        std::mem::swap(&mut writer, &mut reader);
        assert!(!writer.is_read_only());
        assert!(reader.is_read_only());
        assert!(matches!(
            reader.append_message(user_message("blocked", 100)),
            Err(SessionManagerError::ReadOnly { .. })
        ));
    }
    let reopened = SessionManager::open(&path, None, None).unwrap();
    let entries = reopened.get_entries();
    assert_eq!(entries.len(), expected.len());
    let actual: Vec<_> = entries.iter().map(SessionEntry::id).collect();
    assert_eq!(actual, expected);
    let unique: HashSet<_> = entries.iter().map(|entry| entry.id().to_owned()).collect();
    assert_eq!(unique.len(), expected.len());
    for pair in entries.windows(2) {
        assert_eq!(pair[1].parent_id(), Some(pair[0].id()));
    }
}

#[test]
fn read_only_open_does_not_take_lease_or_rewrite_old_version() {
    let (_temp, dir) = temp_path("kiana-lease-readonly-");
    let path = Path::new(&dir).join("legacy.jsonl");
    let legacy = format!(
        "{}\n{}\n",
        serde_json::json!({
            "type": "session",
            "id": "legacy-1",
            "version": 1,
            "timestamp": "2025-01-01T00:00:00.000Z",
            "cwd": dir,
        }),
        serde_json::json!({
            "type": "message",
            "timestamp": "2025-01-01T00:00:01.000Z",
            "message": {"role": "user", "content": "hi", "timestamp": 1},
        }),
    );
    std::fs::write(&path, &legacy).unwrap();
    let path_string = path.to_string_lossy().into_owned();

    let mut reader = SessionManager::open_read_only(&path_string, None, None).unwrap();
    assert!(reader.is_read_only());
    assert!(reader.needs_migration());
    assert_eq!(reader.get_entries().len(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), legacy.as_bytes());
    let files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(files.len(), 1, "只读打开不能留下锁文件或备份：{files:?}");

    let error = reader
        .append_message(user_message("blocked", 2))
        .expect_err("只读跟随不能写入");
    assert!(
        error.to_string().contains("只读"),
        "expected ReadOnly, got: {error}"
    );
    assert!(!reader.adopt_external_entries().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), legacy.as_bytes());

    // 另一个写者持锁时仍然可以只读打开，不会被判成 Busy。
    let lease = SessionWriterLease::acquire(&path).expect("external writer");
    let second = SessionManager::open_read_only(&path_string, None, None).unwrap();
    assert!(second.is_read_only());
    drop(lease);

    reader.upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT).unwrap();
    assert!(!reader.is_read_only());
    assert!(!reader.needs_migration());
    reader
        .append_message(user_message("after upgrade", 3))
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let header: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(header["version"].as_f64(), Some(CURRENT_SESSION_VERSION));
    assert_eq!(
        SessionManager::open(&path_string, None, None)
            .unwrap()
            .get_entries()
            .len(),
        2
    );
    let backups = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".bak-")
        })
        .count();
    assert_eq!(backups, 1, "接手迁移前必须留下备份");
}

#[test]
fn durable_selection_survives_reopen_and_new_message_including_root() {
    let (_temp, dir) = temp_path("kiana-branch-selection-");
    let (path, mut session) = new_session_path(&dir);
    let first = session.get_leaf_id().unwrap().to_owned();
    let abandoned = session
        .append_message(user_message("abandoned", 1))
        .unwrap();
    let before_branch = session.current_branch_shared();
    let before_projection = session.build_session_projection_shared();
    assert_eq!(before_branch.last().unwrap().id(), abandoned);
    assert_eq!(before_projection.messages.len(), 2);

    session.select_branch_durable(Some(&first)).unwrap();
    let selected_branch = session.current_branch_shared();
    let selected_projection = session.build_session_projection_shared();
    assert_eq!(selected_branch.last().unwrap().id(), first);
    assert_eq!(selected_projection.messages.len(), 1);
    assert!(!std::sync::Arc::ptr_eq(&before_branch, &selected_branch));
    assert!(!std::sync::Arc::ptr_eq(
        &before_projection,
        &selected_projection
    ));

    drop(session);
    let mut reopened = SessionManager::open(&path, None, None).unwrap();
    assert_eq!(reopened.build_session_projection_shared().messages.len(), 1);
    assert_eq!(reopened.get_leaf_id(), Some(first.as_str()));
    assert!(reopened.get_entry(&abandoned).is_some());
    assert!(
        !reopened
            .get_branch(None)
            .iter()
            .any(|entry| entry.id() == abandoned)
    );
    let continued = reopened
        .append_message(user_message("continued", 2))
        .unwrap();
    assert_eq!(
        reopened.get_entry(&continued).unwrap().parent_id(),
        Some(first.as_str())
    );
    let previous_projection = reopened.build_session_projection_shared();
    let previous_branch = reopened.current_branch_shared();
    reopened.select_branch_durable(None).unwrap();
    assert!(!previous_branch.is_empty());
    assert!(!previous_projection.messages.is_empty());
    assert!(reopened.current_branch_shared().is_empty());
    assert!(
        reopened
            .build_session_projection_shared()
            .messages
            .is_empty()
    );
    drop(reopened);
    let mut root = SessionManager::open(&path, None, None).unwrap();
    assert_eq!(root.get_leaf_id(), None);
    assert!(root.get_branch(None).is_empty());
    let new_root = root.append_message(user_message("new root", 3)).unwrap();
    assert_eq!(root.get_entry(&new_root).unwrap().parent_id(), None);
    drop(root);
    assert_eq!(
        SessionManager::open(&path, None, None)
            .unwrap()
            .get_leaf_id(),
        Some(new_root.as_str())
    );
}

#[test]
fn durable_selection_rejects_read_only_and_missing_target_without_mutation() {
    let (_temp, dir) = temp_path("kiana-branch-readonly-");
    let (path, mut session) = new_session_path(&dir);
    let original = std::fs::read(&path).unwrap();
    let leaf = session.get_leaf_id().unwrap().to_owned();
    assert!(session.select_branch_durable(Some("missing")).is_err());
    assert_eq!(session.get_leaf_id(), Some(leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    drop(session);
    let mut reader = SessionManager::open_read_only(&path, None, None).unwrap();
    assert!(reader.select_branch_durable(None).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn branch_selection_does_not_publish_past_a_torn_tail() {
    use std::io::Write;

    let (_temp, dir) = temp_path("kiana-branch-torn-tail-");
    let (path, mut session) = new_session_path(&dir);
    let previous_leaf = session.get_leaf_id().unwrap().to_owned();
    let mut source = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    source.write_all(b"{\"type\":\"message\"").unwrap();
    drop(source);
    let original = std::fs::read(&path).unwrap();

    assert!(session.select_branch_durable(None).is_err());
    assert_eq!(session.get_leaf_id(), Some(previous_leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        SessionManager::open_read_only(&path, None, None)
            .unwrap()
            .get_leaf_id(),
        Some(previous_leaf.as_str())
    );
}

#[test]
fn branch_selection_preserves_legacy_rows_and_hides_unused_markers_from_tree() {
    let (_temp, dir) = temp_path("kiana-branch-legacy-tail-");
    let (path, mut session) = new_session_path(&dir);
    let first = session.get_leaf_id().unwrap().to_owned();
    let second = session.append_message(user_message("second", 1)).unwrap();
    let mut original = std::fs::read(&path).unwrap();
    assert_eq!(original.pop(), Some(b'\n'));
    std::fs::write(&path, &original).unwrap();

    session.select_branch_durable(Some(&first)).unwrap();
    let published = std::fs::read(&path).unwrap();
    assert!(published.starts_with(&original));
    assert_eq!(published[original.len()], b'\n');
    let tree = session.get_tree();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].entry.id(), first);
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].entry.id(), second);

    // An older reader may have appended under the custom entry itself.
    let marker = session.get_entries().last().unwrap().id().to_owned();
    session.branch(&marker).unwrap();
    let legacy_child = session
        .append_message(user_message("legacy child", 2))
        .unwrap();
    drop(session);
    let reopened = SessionManager::open(&path, None, None).unwrap();
    assert_eq!(reopened.get_leaf_id(), Some(legacy_child.as_str()));
    assert_eq!(reopened.get_branch(None).first().unwrap().id(), first);
    let tree = reopened.get_tree();
    let legacy_parent = tree[0]
        .children
        .iter()
        .find(|node| node.entry.id() == marker)
        .unwrap();
    assert_eq!(legacy_parent.children[0].entry.id(), legacy_child);
}

#[test]
fn branch_selection_refuses_stale_leaf_after_another_writer_appends() {
    let (_temp, dir) = temp_path("kiana-branch-stale-");
    let (path, mut session) = new_session_path(&dir);
    let mut other = session.clone();
    let new_leaf = other
        .append_message(user_message("new dialogue", 1))
        .unwrap();
    let original = std::fs::read(&path).unwrap();

    assert!(session.select_branch_durable(None).is_err());
    assert_eq!(session.get_leaf_id(), Some(new_leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn branch_selection_refuses_to_replace_shared_session_journal() {
    use std::os::unix::fs::PermissionsExt;

    let (_temp, dir) = temp_path("kiana-branch-shared-");
    let (path, mut session) = new_session_path(&dir);
    let previous_leaf = session.get_leaf_id().unwrap().to_owned();
    let original = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();

    assert!(session.select_branch_durable(None).is_err());
    assert_eq!(session.get_leaf_id(), Some(previous_leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[cfg(unix)]
#[test]
fn guarded_custom_append_uses_the_session_target_across_directories() {
    let (_temp, dir) = temp_path("kiana-journal-linked-parent-");
    let (path, original) = new_session_path(&dir);
    let expected_leaf = original.get_leaf_id().unwrap().to_owned();
    drop(original);

    let links = std::path::Path::new(&dir).join("links");
    std::fs::create_dir(&links).unwrap();
    let alias = links.join("session.jsonl");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    let mut through_alias = SessionManager::open(alias.to_str().unwrap(), None, None).unwrap();
    let id = through_alias
        .append_custom_if("fixture", serde_json::Value::Null, |manager| {
            manager.get_leaf_id() == Some(expected_leaf.as_str())
        })
        .unwrap()
        .unwrap();
    assert!(alias.symlink_metadata().unwrap().is_symlink());
    let reopened = SessionManager::open(&path, None, None).unwrap();
    assert_eq!(reopened.get_leaf_id(), Some(id.as_str()));
}

#[cfg(windows)]
#[test]
fn branch_selection_refuses_windows_hard_linked_journal() {
    let (_temp, dir) = temp_path("kiana-branch-hard-link-");
    let (path, mut session) = new_session_path(&dir);
    let alias = Path::new(&dir).join("alias.jsonl");
    std::fs::hard_link(&path, &alias).unwrap();
    let leaf = session.get_leaf_id().unwrap().to_owned();
    let original = std::fs::read(&path).unwrap();

    let error = session.select_branch_durable(None).unwrap_err();
    assert!(error.to_string().contains("multiple hard links"), "{error}");
    assert_eq!(session.get_leaf_id(), Some(leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read(&alias).unwrap(), original);
}

#[cfg(windows)]
#[test]
fn branch_selection_refuses_windows_custom_acl() {
    let (_temp, dir) = temp_path("kiana-branch-custom-acl-");
    let (path, mut session) = new_session_path(&dir);
    let leaf = session.get_leaf_id().unwrap().to_owned();
    let original = std::fs::read(&path).unwrap();
    // Convert inherited ACEs to explicit ACEs: access remains usable, but the
    // replacement would inherit its ACL instead of preserving this boundary.
    let result = std::process::Command::new("icacls")
        .arg(&path)
        .args(["/inheritance:d"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");

    let error = session.select_branch_durable(None).unwrap_err();
    assert!(
        error.to_string().contains("security would change"),
        "{error}"
    );
    assert_eq!(session.get_leaf_id(), Some(leaf.as_str()));
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn simultaneous_exclusive_opens_allow_only_one_writer() {
    let (_temp, dir) = temp_path("kiana-exclusive-race-");
    let (path, owner) = new_session_path(&dir);
    drop(owner);
    let start = std::sync::Arc::new(Barrier::new(3));
    let finish = std::sync::Arc::new(Barrier::new(3));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            let start = start.clone();
            let finish = finish.clone();
            std::thread::spawn(move || {
                start.wait();
                let result = SessionManager::open_exclusive(&path, None, None);
                let success = result.is_ok();
                finish.wait();
                if let Err(error) = result {
                    assert!(error.is_session_busy());
                }
                success
            })
        })
        .collect();
    start.wait();
    finish.wait();
    assert_eq!(
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|success| *success)
            .count(),
        1
    );
}
