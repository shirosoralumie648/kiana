#![cfg(unix)]

mod support;

use std::fs;

use support::{DEADLINE, Host, command};

#[test]
fn second_writer_busy_zero_bytes() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("session.jsonl");
    let mut first = Host::spawn(&mut command(&session));
    first.hello();
    let original = fs::read(&session).unwrap();
    assert!(!original.is_empty());

    let second = Host::spawn(command(&session).arg("--log").arg(&session));
    let (status, stdout, stderr) = second.finish(DEADLINE);
    assert_eq!(status.code(), Some(4), "{stderr}");
    assert!(stderr.contains("E_SESSION_BUSY"), "{stderr}");
    assert!(stdout.is_empty());
    assert_eq!(fs::read(&session).unwrap(), original);

    first.shutdown();
    assert!(first.finish(DEADLINE).0.success());
    let mut successor = Host::spawn(&mut command(&session));
    successor.hello();
    successor.shutdown();
    let (status, _, stderr) = successor.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert_eq!(fs::read(&session).unwrap(), original);
    support::assert_no_processes(&session);
}

#[test]
fn live_second_writer_script() {
    let result = std::process::Command::new("bash")
        .arg("../../protocol/tests/e2e/e2e_second_writer.sh")
        .env("KIANA_HOST_BIN", env!("CARGO_BIN_EXE_kiana-host"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}
