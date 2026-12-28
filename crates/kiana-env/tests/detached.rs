//! Exercise reconnect through two independent daemon launches and real child processes.
#![cfg(unix)]

use crate::common;

use common::{Daemon, EVENT, RESULT, TempDir};
use serde_json::{Value, json};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(5);

fn attach(path: &str) -> Daemon {
    let mut daemon = Daemon::start(&["--resume-session", path]);
    daemon.handshake();
    daemon
}

fn next_output(daemon: &mut Daemon, id: u32) -> common::Frame {
    loop {
        let frame = daemon.wait_any(id, DEADLINE);
        assert_eq!(frame.kind, EVENT);
        if frame.json["kind"] == "output" {
            return frame;
        }
    }
}

fn wait_for(condition: impl Fn() -> bool) {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed() < DEADLINE,
            "condition did not become true"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn reconnect_replays_unread_exec_output_and_reattaches_the_pty() {
    let dir = TempDir::with_prefix("kiana-env-rs-resume-");
    let trigger = dir.path().join("trigger");
    let mut first = Daemon::start(&["--detach", "--keepalive-grace-ms", "35000"]);
    first.handshake();
    let info = first.call(1, "hello", json!({}));
    let session = info["resumeSession"].as_str().unwrap();
    assert_eq!(info["keepaliveGraceMs"], 35000);
    first.request(2, "exec", json!({
        "argv": [
            "/bin/sh", "-c",
            "printf 'seen\n'; while [ ! -f \"$1\" ]; do sleep 0.02; done; printf 'unread\n'; read value; printf 'pipe:%s\n' \"$value\"",
            "sh", trigger,
        ],
        "cwd": dir.path_str(), "inheritEnv": true, "pipeStdin": true,
    }));
    let before = next_output(&mut first, 2);
    assert_eq!(before.payload, b"seen\n");
    first.request(3, "pty", json!({
        "argv": ["/bin/sh", "-c", "stty -echo; printf 'tty-ready\n'; read value; printf 'tty:%s\n' \"$value\""],
        "cwd": dir.path_str(), "inheritEnv": true, "cols": 80, "rows": 24,
    }));
    let terminal_output = next_output(&mut first, 3);
    assert!(String::from_utf8_lossy(&terminal_output.payload).contains("tty-ready"));
    let after = terminal_output.json["seq"].as_u64().unwrap();
    assert!(after > before.json["seq"].as_u64().unwrap());

    let status = first.call(4, "status", json!({}));
    assert_eq!(status["maxActiveRequests"], 64);
    assert_eq!(status["maxHandles"], 4096);
    let processes = status["activeProcesses"].as_array().unwrap();
    for (id, kind) in [(2, "exec"), (3, "pty")] {
        assert!(processes.iter().any(|process| process["id"] == id
            && process["kind"] == kind
            && process["pid"].as_u64().unwrap() > 0));
    }
    first.close_stdin();
    assert!(first.wait(DEADLINE).success());
    std::fs::write(trigger, b"").unwrap();
    thread::sleep(Duration::from_millis(31_100));

    let mut second = attach(session);
    assert_eq!(second.call(5, "hello", json!({}))["pid"], info["pid"]);
    assert_eq!(
        second.call_error(6, "resume", json!({ "resumeFromSeq": u64::MAX }))["code"],
        "EINVAL"
    );
    let resume = second.call(7, "resume", json!({ "resume_from_seq": after }));
    assert_eq!(resume["truncated"], false);
    let replayed = next_output(&mut second, 2);
    assert_eq!(replayed.payload, b"unread\n");
    assert!(replayed.json["seq"].as_u64().unwrap() > after);

    let pty_replay = {
        second.request(8, "ptyReplay", json!({ "target": 3, "resumeFromSeq": 0 }));
        second.reply(8)
    };
    assert_eq!(pty_replay.kind, RESULT);
    assert_eq!(pty_replay.payload, terminal_output.payload);
    second.call_payload(
        9,
        "execWrite",
        json!({ "target": 2, "eof": true }),
        b"now\n",
    );
    second.call_payload(10, "ptyWrite", json!({ "target": 3 }), b"resumed\n");
    let (events, end) = second.reply_with_events(2);
    assert_eq!(end.json["exitCode"], 0);
    assert!(events.iter().any(|event| event.payload == b"pipe:now\n"));
    let (events, end) = second.reply_with_events(3);
    assert_eq!(end.json["exitCode"], 0);
    assert!(
        events
            .iter()
            .any(|event| String::from_utf8_lossy(&event.payload).contains("tty:resumed"))
    );

    second.close_stdin();
    assert!(second.wait(DEADLINE).success());
    // SAFETY: hello gave the worker PID for the exact session created by this test.
    assert_eq!(
        unsafe { libc::kill(info["pid"].as_u64().unwrap() as libc::pid_t, libc::SIGTERM) },
        0
    );
    wait_for(|| !Path::new(session).exists());
}

#[test]
fn silent_relay_detaches_and_expiry_reclaims_with_term() {
    let dir = TempDir::with_prefix("kiana-env-rs-detach-expiry-");
    let cleaned = dir.path().join("term");
    let mut first = Daemon::start(&[
        "--detach",
        "--silence-timeout-ms",
        "500",
        "--keepalive-grace-ms",
        "1000",
    ]);
    first.handshake();
    let info = first.call(1, "hello", json!({}));
    let session = info["resumeSession"].as_str().unwrap();
    first.request(2, "exec", json!({
        "argv": [
            "/bin/sh", "-c",
            "trap 'printf clean > \"$1\"; exit 0' TERM; printf 'alive\n'; while :; do sleep 0.1; done",
            "sh", cleaned,
        ],
        "cwd": dir.path_str(), "inheritEnv": true,
    }));
    let active = next_output(&mut first, 2);
    assert_eq!(active.payload, b"alive\n");
    // Leave stdin open so the heartbeat, rather than EOF, closes the relay.
    assert!(first.wait(DEADLINE).success());
    assert!(!cleaned.exists());

    let mut resumed = attach(session);
    resumed.call(3, "resume", json!({ "resumeFromSeq": active.json["seq"] }));
    let status: Value = resumed.call(4, "status", json!({}));
    assert_eq!(status["activeProcesses"][0]["id"], 2);
    resumed.close_stdin();
    assert!(resumed.wait(DEADLINE).success());
    wait_for(|| cleaned.exists());
    assert_eq!(std::fs::read(cleaned).unwrap(), b"clean");
}
