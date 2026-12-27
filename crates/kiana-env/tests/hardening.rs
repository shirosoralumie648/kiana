use crate::common;

use common::{Daemon, TempDir};
use serde_json::json;

#[test]
fn malformed_requests_keep_releasing_the_same_concurrency_slot() {
    let dir = TempDir::with_prefix("kiana-env-rs-invalid-window-watch-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    for (field, invalid) in [
        ("minIntervalMs", json!(1e300)),
        ("minIntervalMs", json!(-1)),
        ("maxBytes", json!(u64::MAX)),
        ("maxLines", json!(-1)),
        ("bytesPerSecond", json!(-1)),
    ] {
        let mut window =
            json!({ "maxBytes": 1, "maxLines": 1, "minIntervalMs": 0, "bytesPerSecond": 1 });
        window[field] = invalid;
        for _ in 0..16 {
            let error = daemon.call_error(
                7,
                "exec",
                json!({ "cwd": dir.path_str(), "window": window }),
            );
            assert_eq!(error["code"], "EINVAL");
            assert!(error["message"].as_str().unwrap().contains(field));
        }
    }
    for invalid in [json!(0), json!(-1), json!(u64::MAX), json!(1e300)] {
        let error = daemon.call_error(
            7,
            "watch",
            json!({
                "targets": [{ "path": dir.path_str() }], "mode": "polling", "pollIntervalMs": invalid,
            }),
        );
        assert_eq!(error["code"], "EINVAL");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("pollIntervalMs")
        );
    }
    assert_eq!(daemon.call(7, "hello", json!({}))["protocol"], 1);
}

#[test]
fn large_readdir_pages_keep_every_entry_and_pread_rejects_wrapping_ranges() {
    let dir = TempDir::with_prefix("kiana-env-rs-readdir-budget-");
    let root = dir.scratch_dir().to_string_lossy().into_owned();
    const FILES: usize = 2_200;
    for index in 0..FILES {
        dir.write_file(&format!("scratch/{index:04}-{}", "a".repeat(225)), b"x");
    }
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let handle = daemon.call(1, "opendir", json!({ "path": root }))["handle"].clone();
    let mut names = std::collections::HashSet::new();
    for id in 2..8 {
        let page = daemon.call(id, "readdir", json!({ "handle": handle, "max": u64::MAX }));
        assert!(serde_json::to_vec(&page).unwrap().len() <= 1024 * 1024);
        for entry in page["entries"].as_array().unwrap() {
            assert!(names.insert(entry["name"].as_str().unwrap().to_owned()));
        }
        if page["done"] == true {
            assert!(id > 2, "fixture should exercise the byte budget");
            break;
        }
    }
    assert_eq!(names.len(), FILES);
    let file = format!("{root}/{}", names.iter().next().unwrap());
    let handle = daemon.call(10, "open", json!({ "path": file }))["handle"].clone();
    for offset in [u64::MAX, i64::MAX as u64] {
        let error = daemon.call_error(
            11,
            "pread",
            json!({ "handle": handle, "length": 2, "offset": offset }),
        );
        assert_eq!(error["code"], "EINVAL");
    }
    assert_eq!(daemon.call(12, "hello", json!({}))["protocol"], 1);
}

#[cfg(unix)]
#[test]
fn termination_signals_reap_the_running_child_with_stdin_open() {
    use std::time::Duration;
    let dir = TempDir::with_prefix("kiana-env-rs-signal-shutdown-");
    for (signal, name) in [
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
    ] {
        let mut daemon = Daemon::start(&[]);
        daemon.handshake();
        daemon.request(
            1,
            "exec",
            json!({
                "cwd": dir.path_str(), "command": "printf '%s\\n' \"$$\"; exec sleep 30",
            }),
        );
        let event = daemon.wait_event(1, Duration::from_secs(5));
        let child: libc::pid_t = event.text().trim().parse().unwrap();
        // SAFETY: daemon and child PIDs came from this test's own running processes.
        assert_eq!(
            unsafe { libc::kill(daemon.pid() as libc::pid_t, signal) },
            0
        );
        assert_eq!(daemon.wait(Duration::from_secs(5)).code(), Some(0));
        // SAFETY: signal zero only checks whether the child has been reaped.
        assert_eq!(unsafe { libc::kill(child, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        while daemon.recv(Duration::from_secs(5)).is_some() {}
        let stderr = daemon.stderr_text();
        assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
        let shutdown: serde_json::Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(
            shutdown,
            json!({
                "event": "shutdown", "reason": "signal", "signal": name,
                "active_process_groups": 1,
            })
        );
    }
}
