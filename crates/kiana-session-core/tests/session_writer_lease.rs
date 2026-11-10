//! I-01：会话 writer lease 的跨进程 Busy、进程内共享与外部条目采纳。
//!
//! 跨进程测试通过重新执行本测试二进制（`current_exe`）完成：子进程走
//! `child_writer_attempt`，父进程已持有 lease，子进程的 append 必须得到 `SessionBusy`
//! 且不修改文件。`flock` 绑定 open file description，因此同进程第二个独立 open 也会冲突；
//! 这里用真实子进程进一步覆盖跨进程路径。

mod common;

use common::{temp_dir, user_message};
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

/// 子进程测试体：仅在 `KIANA_SESSION_LEASE_CHILD=1` 时执行。
///
/// 正常测试运行（无环境变量）时直接返回，不产生副作用。
#[test]
fn child_writer_attempt() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let path = std::env::var(PATH_ENV).expect("child path");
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
    let (temp, dir) = temp_path("kiana-lease-cross-");
    let (path, _parent) = new_session_path(&dir);
    let before = std::fs::read(&path).unwrap();

    let exe = std::env::current_exe().unwrap();
    let output = std::process::Command::new(exe)
        .arg("--exact")
        .arg("child_writer_attempt")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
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
fn same_process_managers_share_one_lease_and_adopt_foreign_entries() {
    let (temp, dir) = temp_path("kiana-lease-shared-");
    let (path, mut first) = new_session_path(&dir);
    let mut second = SessionManager::open(&path, Some(&dir), None).unwrap();

    let custom_id = second
        .append_custom_entry("foreign-entry", Some(serde_json::json!({"from": "second"})))
        .unwrap();
    let message_id = first
        .append_message(user_message("from first", 2))
        .unwrap();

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
    let (temp, dir) = temp_path("kiana-lease-missing-");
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
