#![cfg(unix)]

mod support;

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Instant;

use serde_json::json;
use support::{DEADLINE, Host, command, frames};

#[test]
fn eof_exits_cleanly() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("eof.jsonl");
    let mut host = Host::spawn(&mut command(&session));
    host.eof();
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert!(stdout.is_empty());
    support::assert_no_processes(&session);
}

#[test]
fn shutdown_can_be_first_request_and_flushes_ack() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("stop.jsonl");
    let mut host = Host::spawn(&mut command(&session));
    host.shutdown();
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert_eq!(
        frames(&stdout),
        [json!({"v": 1, "id": "stop", "result": {"accepted": true}})]
    );
    support::assert_no_processes(&session);
}

fn signal_exit(path: &Path, signal: libc::c_int, code: i32) {
    let mut host = Host::spawn(&mut command(path));
    host.hello();
    host.signal(signal);
    let (status, _, stderr) = host.finish(DEADLINE);
    assert_eq!(status.code(), Some(code), "{stderr}");
    support::assert_no_processes(path);

    let mut next = Host::spawn(&mut command(path));
    next.eof();
    assert!(next.finish(DEADLINE).0.success());
}

#[test]
fn sigterm_exits_143() {
    let workspace = tempfile::tempdir().unwrap();
    signal_exit(&workspace.path().join("term.jsonl"), libc::SIGTERM, 143);
}

#[test]
fn sigint_exits_130() {
    let workspace = tempfile::tempdir().unwrap();
    signal_exit(&workspace.path().join("int.jsonl"), libc::SIGINT, 130);
}

#[test]
fn blocked_log_writer_cannot_delay_shutdown() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("blocked.jsonl");
    let log = workspace.path().join("blocked.log");
    let fifo = CString::new(log.as_os_str().as_bytes()).unwrap();
    // SAFETY: fifo is a valid NUL-terminated path in the test workspace.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mut host = Host::spawn(command(&session).arg("--log").arg(&log));
    host.hello();
    let start = Instant::now();
    host.shutdown();
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert!(start.elapsed() <= DEADLINE);
    assert!(stderr.contains("host log flush timed out"), "{stderr}");
    assert!(frames(&stdout).iter().any(|frame| frame["id"] == "stop"));
    support::assert_no_processes(&session);
}

#[test]
fn live_shutdown_script() {
    let result = std::process::Command::new("bash")
        .arg("../../protocol/tests/e2e/e2e_shutdown.sh")
        .env("KIANA_HOST_BIN", env!("CARGO_BIN_EXE_kiana-host"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}
