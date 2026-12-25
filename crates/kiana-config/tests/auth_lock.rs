//! 内核文件锁的同步、异步和跨进程行为。

use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kiana_config::auth::lock::{
    LockError, LockOptions, acquire_lock_sync_with_retry_at, lock_async, lock_sync, try_lock_async,
    try_lock_sync,
};
use tokio_util::sync::CancellationToken;

#[test]
fn excludes_other_holders_and_keeps_the_file_after_release() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let lockfile = directory.path().join("auth.json.lockfile");
    let options = LockOptions::sync_default();

    let guard = try_lock_sync(&target, &options).unwrap();
    assert_eq!(guard.path(), lockfile);
    assert!(lockfile.is_file());
    let error = try_lock_sync(&target, &options).unwrap_err();
    assert!(error.is_locked());
    assert_eq!(error.to_string(), "Lock file is already being held");
    guard.release();
    assert!(lockfile.is_file());

    try_lock_sync(&target, &options).unwrap().release();
}

#[test]
fn retries_contention_and_reports_missing_parent_without_creating_it() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let options = LockOptions::sync_default();
    let held = try_lock_sync(&target, &options).unwrap();
    let error = lock_sync(&target, &options).unwrap_err();
    assert!(error.is_locked());

    let releasing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        drop(held);
    });
    let guard = lock_sync(&target, &options).unwrap();
    releasing.join().unwrap();
    drop(guard);

    let missing = directory.path().join("missing");
    let target = missing.join("auth.json");
    let error = lock_sync(&target, &options).unwrap_err();
    assert_eq!(error.io_kind(), Some(io::ErrorKind::NotFound));
    assert_eq!(
        error.to_string(),
        format!(
            "ENOENT: no such file or directory, open '{}'",
            missing.join("auth.json.lockfile").display()
        )
    );
    assert!(!missing.exists());
}

#[test]
fn default_and_explicit_paths_lock_the_same_file() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("trust.json");
    let lockfile = directory.path().join("trust.json.lockfile");
    let guard = acquire_lock_sync_with_retry_at(directory.path(), &lockfile).unwrap();
    assert_eq!(guard.path(), lockfile);
    let error = try_lock_sync(&target, &LockOptions::sync_default()).unwrap_err();
    assert!(error.is_locked());
}

#[cfg(unix)]
#[test]
fn refuses_symbolic_links_at_the_lock_path() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    fs::write(&target, b"{}").unwrap();
    std::os::unix::fs::symlink(&target, directory.path().join("auth.json.lockfile")).unwrap();
    let error = try_lock_sync(&target, &LockOptions::sync_default()).unwrap_err();
    assert!(
        matches!(error, LockError::Io { source, .. } if source.raw_os_error() == Some(libc::ELOOP))
    );
    assert_eq!(fs::read(&target).unwrap(), b"{}");
}

#[tokio::test]
async fn async_wait_obeys_its_timeout_and_shares_the_sync_lock() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let held = try_lock_sync(&target, &LockOptions::sync_default()).unwrap();
    let wait = Duration::from_millis(80);
    let options = LockOptions::async_default().with_wait_timeout(wait);

    let start = Instant::now();
    let error = lock_async(&target, &options, None).await.unwrap_err();
    assert!(error.is_locked());
    assert!(start.elapsed() >= wait);
    drop(held);
    try_lock_async(&target, &options)
        .await
        .unwrap()
        .release()
        .await;
}

#[tokio::test]
async fn async_wait_can_be_cancelled_and_leaves_no_held_lock() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let held = try_lock_sync(&target, &LockOptions::sync_default()).unwrap();
    let options = LockOptions::async_default();
    let signal = CancellationToken::new();
    let wait_for_lock = lock_async(&target, &options, Some(&signal));
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        signal.cancel();
    };
    let (result, ()) = tokio::join!(wait_for_lock, cancel);
    assert!(matches!(result, Err(LockError::Aborted)));

    drop(held);
    assert!(try_lock_async(&target, &options).await.is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn detects_a_replaced_lock_path_at_commit_time() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let guard = try_lock_async(&target, &LockOptions::async_default())
        .await
        .unwrap();
    assert!(guard.compromised_error().is_none());

    fs::remove_file(guard.path()).unwrap();
    fs::write(guard.path(), b"").unwrap();
    assert!(matches!(
        guard.compromised_error(),
        Some(LockError::Compromised { .. })
    ));
}

#[test]
fn retains_the_file_and_releases_the_lock_when_holder_is_killed() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("auth.json");
    let ready = directory.path().join("ready");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name!("hold_lock_in_child_process")])
        .env("KIANA_TEST_KERNEL_LOCK_TARGET", &target)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.is_file() && Instant::now() < deadline {
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    let options = LockOptions::sync_default();
    let result = try_lock_sync(&target, &options);
    child.kill().unwrap();
    child.wait().unwrap();

    assert!(ready.is_file(), "child did not signal lock acquisition");
    assert!(result.unwrap_err().is_locked());
    assert!(directory.path().join("auth.json.lockfile").is_file());
    assert!(try_lock_sync(&target, &options).is_ok());
}

#[test]
fn hold_lock_in_child_process() {
    let Some(path) = std::env::var_os("KIANA_TEST_KERNEL_LOCK_TARGET") else {
        return;
    };
    let target = Path::new(&path);
    let _guard = try_lock_sync(target, &LockOptions::sync_default()).unwrap();
    fs::write(target.with_file_name("ready"), b"ready").unwrap();
    io::stdin().read_to_end(&mut Vec::new()).unwrap();
}
