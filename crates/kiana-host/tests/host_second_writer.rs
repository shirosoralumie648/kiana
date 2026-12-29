#![cfg(unix)]

use crate::support;

use std::fs;

use serde_json::json;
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
fn switching_sessions_releases_the_previous_writer_lease() {
    let workspace = tempfile::tempdir().unwrap();
    let first = workspace.path().join("first.jsonl");
    let second = workspace.path().join("second.jsonl");
    let third = workspace.path().join("third.jsonl");
    let mut host = Host::spawn(command(&first).arg("--offline"));
    host.hello();
    for (previous, next) in [(&first, &second), (&second, &third)] {
        let mut writer = Host::spawn(command(next).arg("--offline"));
        writer.hello();
        host.send(&json!({"type":"switch_session", "id":"follow", "sessionPath":next}));
        let followed = host.response("follow", DEADLINE);
        assert_eq!(followed["success"], true, "{followed}");
        assert_eq!(
            followed["data"],
            json!({"cancelled": false, "readOnly": true})
        );

        let mut released = Host::spawn(command(previous).arg("--offline"));
        released.hello();
        released.shutdown();
        assert!(released.finish(DEADLINE).0.success());

        let active = Host::spawn(command(next).arg("--offline"));
        assert_eq!(active.finish(DEADLINE).0.code(), Some(4));
        writer.shutdown();
        assert!(writer.finish(DEADLINE).0.success());

        // The legacy rename reply does not report persistence failures. Verify the actual
        // session state and file after the old writer has released its lease.
        let original = fs::read(next).unwrap();
        host.send(&json!({"type":"set_session_name", "id":"rename", "name":"follower rename"}));
        host.response("rename", DEADLINE);
        host.send(&json!({"type":"get_state", "id":"follow-state"}));
        let state = host.response("follow-state", DEADLINE);
        let followed_file = state["data"]["sessionFile"].as_str().expect("session file");
        assert_eq!(
            fs::canonicalize(followed_file).unwrap(),
            fs::canonicalize(next).unwrap()
        );
        assert!(state["data"].get("sessionName").is_none(), "{state}");
        assert_eq!(fs::read(next).unwrap(), original);

        host.send(&json!({"type":"switch_session", "id":"switch", "sessionPath":next}));
        let switched = host.response("switch", DEADLINE);
        assert_eq!(switched["success"], true, "{switched}");
        assert_eq!(switched["data"], json!({"cancelled": false}));

        let active = Host::spawn(command(next).arg("--offline"));
        assert_eq!(active.finish(DEADLINE).0.code(), Some(4));
    }
    host.shutdown();
    assert!(host.finish(DEADLINE).0.success());
    let mut released = Host::spawn(command(&third).arg("--offline"));
    released.hello();
    released.shutdown();
    assert!(released.finish(DEADLINE).0.success());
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
