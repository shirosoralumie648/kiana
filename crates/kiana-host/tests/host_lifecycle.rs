#![cfg(unix)]

use crate::support;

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
fn shutdown_requires_authenticated_hello_and_flushes_ack() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("stop.jsonl");
    let mut host = Host::spawn(&mut command(&session));
    host.shutdown();
    assert_eq!(
        host.response("stop", DEADLINE)["error"]["code"],
        "E_NOT_INITIALIZED"
    );
    host.hello();
    host.shutdown();
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    assert_eq!(
        frames(&stdout).last(),
        Some(&json!({"v": 1, "id": "stop", "result": {"accepted": true}}))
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

#[tokio::test]
async fn desktop_work_submit_commits_to_the_real_session() {
    use kiana_session::subagent::work_store::DurableWorkStore;
    use serde_json::Value;

    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("work.jsonl");
    let continuity = dir.path().join("continuity");
    let make_host = || {
        Host::spawn(
            command(&session)
                .env("KIANA_CONTINUITY_WORK", "1")
                .env("KIANA_CONTINUITY_DIR", &continuity),
        )
    };
    let mut first = make_host();
    first.hello();
    first.shutdown();
    assert!(first.finish(DEADLINE).0.success());
    let contents = std::fs::read_to_string(&session).unwrap();
    let header: Value = serde_json::from_str(contents.lines().next().unwrap()).unwrap();
    let owner = header["id"].as_str().unwrap();
    let store = DurableWorkStore::new(continuity.join("work"));
    let work = store.create_work(serde_json::from_value(json!({
        "workUid":"work-test", "workId":1, "conversationId":owner, "ownerConversationId":owner,
        "objective":"Review change", "constraints":[], "acceptanceCriteria":[], "defaultProfile":"general-purpose",
        "state":"open", "createdAtMs":1, "updatedAtMs":1, "createdBy":"user"
    })).unwrap()).await.unwrap();
    drop(store);
    let mut host = make_host();
    host.send(&json!({"v":1,"id":"handshake","method":"hello","params":{
        "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
        "token":support::TOKEN,"client":{"purpose":"desktop"}
    }}));
    assert!(host.response("handshake", DEADLINE)["result"].is_object());
    host.send(&json!({"v":1,"id":"submit","method":"work.command","params":{
        "work_uid":work.work_uid,"command":"acceptance.submit","expected_revision":work.revision,
        "payload":{},"idempotency_key":"submit-once"
    }}));
    let submitted = host.response("submit", DEADLINE);
    assert_eq!(submitted["result"]["state"], "committed", "{submitted}");
    host.send(&json!({"v":1,"id":"snapshot","method":"foreground.snapshot","params":{}}));
    let snapshot = host.response("snapshot", DEADLINE);
    assert_eq!(
        snapshot["result"]["work_views"][0]["lifecycle"], "Submitted",
        "{snapshot}"
    );
    host.shutdown();
    assert!(host.finish(DEADLINE).0.success());
}

#[test]
fn oversized_input_has_a_decodable_error_envelope() {
    use kiana_session_core::work_protocol::{
        SCHEMA_VERSION, envelope::Frame, framing::MAX_LINE_BYTES,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::spawn(&mut command(&dir.path().join("large.jsonl")));
    host.raw_input(&vec![b'x'; MAX_LINE_BYTES + 2]);
    host.eof();
    let (_, stdout, _) = host.finish(DEADLINE);
    let reply = &frames(&stdout)[0];
    assert_eq!(reply["schema_version"], SCHEMA_VERSION);
    assert_eq!(reply["error"]["code"], "E_LINE_TOO_LONG");
    assert!(matches!(
        Frame::decode(reply.clone()),
        Ok(Frame::Response(_))
    ));
}

#[test]
fn hello_rejects_missing_and_null_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("auth.jsonl");
    for params in [
        json!({"protocol":{"min":1,"max":1},"client":{"purpose":"test"}}),
        json!({"protocol":{"min":1,"max":1},"client":{"purpose":"test"},"token":null}),
    ] {
        let mut host = Host::spawn(&mut command(&session));
        host.send(&json!({"v":1,"id":"bad","method":"hello","params":params}));
        assert_eq!(
            host.response("bad", DEADLINE)["error"]["code"],
            "E_TOKEN_INVALID"
        );
        assert!(host.finish(DEADLINE).0.success());
    }
}
