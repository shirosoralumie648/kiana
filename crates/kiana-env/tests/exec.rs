//! `exec`（docs/semantics.md）：输出事件、exitCode、超时、取消、spill 文件、输出窗口。
//!
//! 对应 packages/env/test/remote.test.ts 里依赖 daemon 的断言（窗口 5 MB、20 次立即取消、无输出超时）。

use crate::common;

use common::{Daemon, EVENT, TempDir, assert_error, error};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// 收集一个请求的事件与最终帧。
fn collect(daemon: &mut Daemon, id: u32) -> (Vec<Value>, Vec<u8>, Value) {
    let (events, reply) = daemon.reply_with_events(id);
    let payload: Vec<u8> = events
        .iter()
        .flat_map(|event| event.payload.clone())
        .collect();
    let jsons = events.iter().map(|event| event.json.clone()).collect();
    match reply.kind {
        common::RESULT => (jsons, payload, reply.json),
        _ => (jsons, payload, reply.json),
    }
}

#[test]
fn sends_stdout_and_stderr_apart_with_the_exit_code() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-basic-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "argv": ["sh", "-c", "printf out; printf err >&2; exit 3"], "cwd": dir.path_str() }),
    );
    let (events, _, result) = collect(&mut daemon, 1);
    assert_eq!(result, json!({ "exitCode": 3 }));
    assert_eq!(events.len(), 2);
    let streams: Vec<&str> = events
        .iter()
        .map(|event| event["stream"].as_str().unwrap())
        .collect();
    assert!(streams.contains(&"stdout"));
    assert!(streams.contains(&"stderr"));
    for event in &events {
        assert_eq!(event["kind"], json!("output"));
        assert!(event.get("skipped").is_none());
    }
}

#[test]
fn a_string_command_runs_through_the_shell() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-shell-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "command": "echo hi", "cwd": dir.path_str() }),
    );
    let (_, payload, result) = collect(&mut daemon, 1);
    assert_eq!(result, json!({ "exitCode": 0 }));
    assert_eq!(payload, b"hi\n");
}

#[test]
fn a_command_killed_by_a_signal_reports_128_plus_the_signal() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-signal-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "argv": ["sh", "-c", "kill -TERM $$"], "cwd": dir.path_str() }),
    );
    let (_, _, result) = collect(&mut daemon, 1);
    assert_eq!(result["exitCode"], json!(143));
}

#[test]
fn environment_and_inherit_env_follow_node() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-env-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "command": "printf %s \"$FOO\"", "cwd": dir.path_str(), "env": { "FOO": "bar" } }),
    );
    let (_, payload, _) = collect(&mut daemon, 1);
    assert_eq!(payload, b"bar");
    daemon.request(
        2,
        "exec",
        json!({
            "argv": ["sh", "-c", "printf %s \"${HOME:-none}\""],
            "cwd": dir.path_str(),
            "env": {},
            "inheritEnv": false,
        }),
    );
    let (_, payload, _) = collect(&mut daemon, 2);
    assert_eq!(payload, b"none");
}

#[test]
fn reports_the_documented_spawn_errors() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-errors-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let missing = dir.join_str("missing");
    assert_error(
        &daemon.call_error(
            1,
            "exec",
            json!({ "argv": ["cargo", "test"], "cwd": missing }),
        ),
        "spawn_error",
        &format!(
            "Working directory does not exist: {missing:?}. Check that cwd points to an accessible directory on the remote host."
        ),
    );
    assert_error(
        &daemon.call_error(2, "exec", json!({ "argv": [], "cwd": dir.path_str() })),
        "spawn_error",
        "Empty argv: no program to run. Put the executable name or path first in argv.",
    );
    assert_error(
        &daemon.call_error(3, "exec", json!({})),
        "EINVAL",
        "exec needs cwd",
    );
    assert_error(
        &daemon.call_error(4, "exec", json!({ "cwd": dir.path_str() })),
        "EINVAL",
        "exec needs command or argv",
    );
    let shell_path = dir.join_str("missing-shell");
    let failure = daemon.call_error(
        5,
        "exec",
        json!({ "command": "true", "cwd": dir.path_str(), "shellPath": shell_path }),
    );
    assert_eq!(failure["code"], "shell_unavailable");
    let message = failure["message"].as_str().expect("shell diagnostic");
    assert!(message.contains(&format!("{shell_path:?}")), "{message}");
    assert!(message.contains("omit shellPath"), "{message}");

    let executable = dir.join_str("missing-executable");
    let failure = daemon.call_error(
        6,
        "exec",
        json!({ "argv": [executable], "cwd": dir.path_str() }),
    );
    assert_eq!(failure["code"], "spawn_error");
    let message = failure["message"].as_str().expect("spawn diagnostic");
    assert!(message.contains(&format!("{executable:?}")), "{message}");
    assert!(
        message.contains(&format!("{:?}", dir.path_str())),
        "{message}"
    );
    assert!(message.contains("executable path or PATH"), "{message}");

    dir.write_file("not-a-directory", b"");
    let cwd = dir.join_str("not-a-directory");
    assert_error(
        &daemon.call_error(7, "exec", json!({ "argv": ["sh"], "cwd": cwd })),
        "spawn_error",
        &format!(
            "Working directory is not a directory: {cwd:?}. Check that cwd points to an accessible directory on the remote host."
        ),
    );

    let failure = daemon.call_error(
        8,
        "exec",
        json!({ "argv": ["sh", 42], "cwd": dir.path_str() }),
    );
    assert_eq!(failure["code"], "EINVAL");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("argv must be a non-empty array of strings")
    );
}

#[test]
fn times_out_and_still_reports_the_spill_path() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-timeout-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": ["sh", "-c", "printf 'a\\nb\\nc\\n'; sleep 5"],
            "cwd": dir.path_str(),
            "timeoutMs": 100,
            "spill": { "afterBytes": 2, "afterLines": 1 },
        }),
    );
    let started = Instant::now();
    let (_, _, failure) = collect(&mut daemon, 1);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the timeout is honoured"
    );
    assert_error(
        &failure,
        "timeout",
        &format!(
            "Command \"sh\" in {:?} timed out after 100 ms. Check the command's output and increase timeoutMs if it needs more time.",
            dir.path_str()
        ),
    );
    let spill = failure["spillPath"].as_str().expect("spillPath");
    let content = std::fs::read(spill).expect("spill file");
    assert_eq!(content, b"a\nb\nc\n");
    assert!(
        spill.contains("/tmp-"),
        "spill file lives in a fresh tmp- directory"
    );
    assert!(spill.ends_with(".log"));
    assert!(spill.contains("kiana-output-"));
    let _ = error;
}

#[test]
fn a_spill_below_the_threshold_leaves_no_file() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-nospill-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": ["sh", "-c", "printf hello"],
            "cwd": dir.path_str(),
            "spill": { "afterBytes": 1000, "afterLines": 1000 },
        }),
    );
    let (_, _, result) = collect(&mut daemon, 1);
    assert_eq!(result, json!({ "exitCode": 0 }));
}

#[cfg(unix)]
#[test]
fn a_truncated_spill_preserves_its_prefix_and_the_real_exit_code() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-spill-truncated-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "cwd": dir.path_str(),
            "argv": ["sh", "-c", "printf 123456789; printf done > finished; exit 17"],
            "spill": { "afterBytes": 0, "afterLines": 0, "maxBytes": 5, "dir": dir.path_str() },
        }),
    );
    let (events, payload, result) = collect(&mut daemon, 1);
    assert!(events.iter().all(|event| event["kind"] == "output"));
    assert_eq!(payload, b"123456789");
    assert_eq!(result["exitCode"], 17);
    assert_eq!(result["spillTruncated"], true);
    assert_eq!(result["spillTruncatedReason"], "limit_exceeded");
    assert_eq!(result["spillBytes"], 5);
    assert_eq!(result["spillDroppedBytes"], 4);
    assert_eq!(
        std::fs::read(result["spillPath"].as_str().unwrap()).unwrap(),
        b"12345"
    );
    assert_eq!(std::fs::read(dir.join_str("finished")).unwrap(), b"done");
}

#[cfg(unix)]
#[test]
fn a_spill_io_error_preserves_the_command_output_and_exit() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-spill-io-error-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "cwd": dir.path_str(),
            "argv": ["sh", "-c", "printf continued; exit 9"],
            "spill": { "afterBytes": 0, "afterLines": 0, "dir": dir.join_str("missing") },
        }),
    );
    let (_, payload, result) = collect(&mut daemon, 1);
    assert_eq!(payload, b"continued");
    assert_eq!(result["exitCode"], 9);
    assert_eq!(result["spillTruncatedReason"], "io_error");
    assert_eq!(result["spillDroppedBytes"], 9);
    assert!(result["spillPath"].is_null());
}

#[cfg(unix)]
#[test]
fn streams_binary_stdin_in_order_before_closing_the_pipe() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-pipe-stdin-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "cwd": dir.path_str(),
            "argv": ["sh", "-c", "cat > received; printf finished"],
            "pipeStdin": true,
        }),
    );
    // Requests can follow exec without waiting for the worker to spawn the child.
    let mut first = vec![0xff; 200_000];
    first[1] = 0;
    daemon.request_payload(2, "execWrite", json!({ "target": 1 }), &first);
    daemon.request_payload(
        3,
        "execWrite",
        json!({ "target": 1, "eof": true }),
        b"second",
    );
    assert_eq!(daemon.reply(2).kind, common::RESULT);
    assert_eq!(daemon.reply(3).kind, common::RESULT);
    let (_, output, result) = collect(&mut daemon, 1);
    assert_eq!(result["exitCode"], 0);
    assert_eq!(output, b"finished");
    first.extend_from_slice(b"second");
    assert_eq!(std::fs::read(dir.join_str("received")).unwrap(), first);
}

#[test]
fn an_immediate_cancel_settles_as_aborted() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-cancel-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    // The daemon registers each request before running it, so a cancel right behind it is never lost.
    let started = Instant::now();
    for attempt in 0..5u32 {
        let id = attempt + 1;
        daemon.request(
            id,
            "exec",
            json!({ "argv": ["sleep", "5"], "cwd": dir.path_str() }),
        );
        daemon.cancel(id, false);
        let failure = error(daemon.reply(id));
        assert_eq!(failure["code"], json!("aborted"), "attempt {attempt}");
        assert!(failure["message"].as_str().unwrap().contains("sleep"));
        assert!(failure["message"].as_str().unwrap().contains("Retry"));
    }
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_kill_cancel_settles_with_the_killed_process_status() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-kill-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "argv": ["sleep", "5"], "cwd": dir.path_str() }),
    );
    std::thread::sleep(Duration::from_millis(200));
    daemon.cancel(1, true);
    // `cleanup()` kills without aborting: the command settles with the killed process's status (137).
    let (_, _, result) = collect(&mut daemon, 1);
    assert_eq!(result["exitCode"], json!(137));
}

#[cfg(unix)]
#[test]
fn abort_and_timeout_give_a_termination_handler_time_to_run() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-graceful-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    // Start the child before signalling readiness. A foreground sleep spawned
    // after TERM can delay the shell's trap beyond the grace period.
    let script = r#"
        trap 'printf cleaned > handled; exit 43' TERM
        sleep 5 &
        child=$!
        printf ready
        wait "$child"
        exit 71
    "#;
    for (id, timeout, expected) in [(1, None, "aborted"), (2, Some(500), "timeout")] {
        daemon.request(
            id,
            "exec",
            json!({
                "cwd": dir.path_str(),
                "argv": ["sh", "-c", script],
                "timeoutMs": timeout,
                "graceMs": 600,
            }),
        );
        assert_eq!(
            daemon.wait_event(id, Duration::from_secs(5)).payload,
            b"ready"
        );
        if timeout.is_none() {
            daemon.cancel(id, false);
        }
        let reply = daemon.reply(id);
        assert_eq!(reply.kind, common::ERROR);
        assert_eq!(reply.json["code"], expected);
        assert_eq!(std::fs::read(dir.join_str("handled")).unwrap(), b"cleaned");
        std::fs::remove_file(dir.join_str("handled")).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn sends_an_explicit_interrupt_and_reports_the_handler_exit_code() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-explicit-signal-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "cwd": dir.path_str(),
            "argv": ["sh", "-c", "trap 'exit 42' INT; printf ready; while :; do sleep 1; done"],
        }),
    );
    assert_eq!(
        daemon.wait_event(1, Duration::from_secs(5)).payload,
        b"ready"
    );
    assert_eq!(
        daemon.call(2, "signal", json!({ "target": 1, "signal": "SIGINT" })),
        json!({})
    );
    assert_eq!(daemon.reply(1).json["exitCode"], 42);
}

#[cfg(unix)]
#[test]
fn escalates_when_the_process_ignores_termination() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-grace-escalation-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "cwd": dir.path_str(),
            "argv": ["sh", "-c", "trap '' TERM; printf ready; while :; do sleep 1; done"],
        }),
    );
    assert_eq!(
        daemon.wait_event(1, Duration::from_secs(5)).payload,
        b"ready"
    );
    let started = Instant::now();
    daemon.send_json(
        common::CANCEL,
        1,
        &json!({ "mode": "abort", "graceMs": 120 }),
    );
    let reply = daemon.reply(1);
    assert_eq!(reply.kind, common::ERROR);
    assert_eq!(reply.json["code"], "aborted");
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn times_out_a_command_that_produces_no_output() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-quiet-timeout-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let started = Instant::now();
    let failure = daemon.call_error(
        1,
        "exec",
        json!({ "argv": ["sleep", "5"], "cwd": dir.path_str(), "timeoutMs": 300 }),
    );
    assert_eq!(failure["code"], "timeout");
    assert!(failure["message"].as_str().unwrap().contains("300 ms"));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn keeps_fractional_timeout_and_a_bounded_shell_command_in_the_diagnostic() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-timeout-context-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let command = format!("sleep 5 # {}", "界".repeat(500));
    let failure = daemon.call_error(
        1,
        "exec",
        json!({
            "command": command,
            "shellPath": "/bin/sh",
            "cwd": dir.path_str(),
            "timeoutMs": 25.5,
        }),
    );
    assert_eq!(failure["code"], "timeout");
    let message = failure["message"].as_str().expect("timeout diagnostic");
    assert!(message.starts_with("Command \"sleep 5 # 界"), "{message}");
    assert!(message.contains("… in "), "{message}");
    assert!(message.contains("25.5 ms"), "{message}");
    assert!(!message.contains(&command), "{message}");
}

#[test]
fn transfers_only_about_a_window_of_output_with_exact_counts() {
    // packages/env/test/remote.test.ts, "transfers only about a window of output a caller keeps, with exact counts".
    let dir = TempDir::with_prefix("kiana-env-rs-exec-window-");
    let total = 5_000_000usize;
    let full: String = "0123456789abcdef\n".repeat(total.div_ceil(17));
    let full = &full[..total];
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": ["sh", "-c", format!("yes 0123456789abcdef | head -c {total}")],
            "cwd": dir.path_str(),
            "window": { "maxBytes": 1000, "maxLines": 20, "minIntervalMs": 20, "bytesPerSecond": 1_000_000 },
        }),
    );
    let (events, reply) = daemon.reply_with_events(1);
    assert_eq!(reply.kind, common::RESULT);
    assert_eq!(reply.json["exitCode"], json!(0));
    let mut counted = 0usize;
    let mut skipped = 0u64;
    let mut after_last_skip = Vec::new();
    let mut saw_skip = false;
    for event in &events {
        assert_eq!(event.json["kind"], json!("output"));
        if let Some(entry) = event.json.get("skipped") {
            saw_skip = true;
            let bytes = entry["bytes"].as_u64().expect("skipped.bytes");
            skipped += bytes;
            counted += bytes as usize;
            assert!(entry["newlines"].is_u64());
            assert!(entry["endsWithNewline"].is_boolean());
            after_last_skip.clear();
        }
        counted += event.payload.len();
        after_last_skip.extend_from_slice(&event.payload);
    }
    assert!(
        saw_skip,
        "output followed by more than the window is skipped"
    );
    assert_eq!(counted, total, "delivered plus skipped covers the stream");
    assert!(skipped > 0);
    let delivered = total - skipped as usize;
    assert!(delivered < total / 10, "delivered {delivered} of {total}");
    let tail = String::from_utf8_lossy(&after_last_skip).into_owned();
    assert!(full.ends_with(&tail));
    assert!(
        tail.len() > 1000 || tail.matches('\n').count() > 20,
        "the tail after the last skip is more than the window"
    );
}

#[test]
fn a_window_without_skips_delivers_each_stream_apart() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-window-small-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": ["sh", "-c", "printf a; printf b >&2; printf c"],
            "cwd": dir.path_str(),
            "window": { "maxBytes": 1000, "maxLines": 1000, "minIntervalMs": 0, "bytesPerSecond": 1e12 },
        }),
    );
    let (events, reply) = daemon.reply_with_events(1);
    assert_eq!(reply.kind, common::RESULT);
    // The two pipes are read concurrently, so only each stream's own order is fixed.
    let mut stdout = String::new();
    let mut stderr = String::new();
    for event in &events {
        assert!(event.json.get("skipped").is_none());
        let text = String::from_utf8_lossy(&event.payload).into_owned();
        match event.json["stream"].as_str().unwrap() {
            "stdout" => stdout.push_str(&text),
            "stderr" => stderr.push_str(&text),
            other => panic!("unexpected stream {other}"),
        }
    }
    assert_eq!((stdout.as_str(), stderr.as_str()), ("ac", "b"));
}

#[test]
fn rejects_malformed_window_and_spill_before_spawn() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-bad-output-options-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    for (option, value, diagnostic) in [
        ("window", json!(null), "window must be an object"),
        ("window", json!({ "maxBytes": 10 }), "window.minIntervalMs"),
        (
            "window",
            json!({ "maxBytes": 100, "maxLines": "20", "minIntervalMs": 0, "bytesPerSecond": 1000 }),
            "window.maxLines",
        ),
        ("spill", json!(true), "spill must be an object"),
        ("spill", json!({ "afterBytes": 10 }), "spill.afterLines"),
        (
            "spill",
            json!({ "afterBytes": u64::MAX, "afterLines": u64::MAX }),
            "256 MiB spill limit",
        ),
    ] {
        let mut request =
            json!({ "argv": ["kiana-env-no-such-executable"], "cwd": dir.path_str() });
        request[option] = value;
        let error = daemon.call_error(1, "exec", request);
        assert_eq!(error["code"], "EINVAL");
        assert!(error["message"].as_str().unwrap().contains(diagnostic));
    }
}

#[cfg(unix)]
#[test]
fn window_skip_metadata_accounts_for_each_stream_on_the_wire() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-window-streams-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": ["/bin/sh", "-c", concat!(
                "printf 'ready\\n'; while [ ! -f go ]; do sleep .01; done; ",
                "i=0; while [ \"$i\" -lt 4096 ]; do ",
                "printf 'OOOO\\n'; printf 'EEEE\\n' >&2; i=$((i+1)); done"
            )],
            "cwd": dir.path_str(),
            "window": { "maxBytes": 64, "maxLines": 64, "minIntervalMs": 60_000, "bytesPerSecond": 1_000_000 },
        }),
    );
    // Read the first batch before releasing both writers. Subsequent output is held until exit.
    let ready = daemon.wait_event(1, Duration::from_secs(10));
    assert_eq!(ready.payload, b"ready\n");
    assert!(ready.json.get("skipped").is_none());
    dir.write_file("go", b"");
    let (events, reply) = daemon.reply_with_events(1);
    assert_eq!(reply.kind, common::RESULT);
    assert_eq!(reply.json["exitCode"], 0);
    let first = &events.first().expect("retained output").json;
    for stat in ["bytes", "newlines"] {
        assert_eq!(
            first["skipped"][stat].as_u64().unwrap(),
            first["stdout_skipped"][stat].as_u64().unwrap()
                + first["stderr_skipped"][stat].as_u64().unwrap()
        );
    }
    for (stream, marker, key) in [
        ("stdout", b'O', "stdout_skipped"),
        ("stderr", b'E', "stderr_skipped"),
    ] {
        let skipped = &first[key];
        let skipped_bytes = skipped["bytes"].as_u64().unwrap();
        let skipped_lines = skipped["newlines"].as_u64().unwrap();
        assert!(skipped_bytes > 0, "{stream} should be truncated");
        let mut retained = Vec::new();
        for (index, event) in events.iter().enumerate() {
            if index != 0 {
                assert!(event.json.get("skipped").is_none());
                assert!(event.json.get(key).is_none());
            }
            if event.json["stream"] == stream {
                retained.extend_from_slice(&event.payload);
            }
        }
        assert!(
            retained
                .iter()
                .all(|byte| *byte == marker || *byte == b'\n')
        );
        assert_eq!(skipped_bytes + retained.len() as u64, 4096 * 5);
        assert_eq!(
            skipped_lines + retained.iter().filter(|byte| **byte == b'\n').count() as u64,
            4096
        );
    }
}

#[test]
fn a_large_stdout_arrives_in_order() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-big-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({ "argv": ["sh", "-c", "seq 1 20000"], "cwd": dir.path_str() }),
    );
    let (_, payload, result) = collect(&mut daemon, 1);
    assert_eq!(result["exitCode"], json!(0));
    let expected: String = (1..=20000).map(|n| format!("{n}\n")).collect();
    assert_eq!(payload, expected.as_bytes());
}

#[test]
fn events_carry_the_request_id() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-ids-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        77,
        "exec",
        json!({ "argv": ["sh", "-c", "printf x"], "cwd": dir.path_str() }),
    );
    let event = daemon.wait_event(77, Duration::from_secs(10));
    assert_eq!(event.kind, EVENT);
    let (_events, reply) = daemon.reply_with_events(77);
    assert_eq!(reply.id, 77);
}

#[cfg(unix)]
#[test]
fn a_chatty_descendant_cannot_extend_exec_drain_indefinitely() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-hard-drain-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let started = Instant::now();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": [
                "/bin/sh",
                "-c",
                r#"(i=0; while [ "$i" -lt 100 ]; do printf x; sleep .04; i=$((i+1)); done) & exit 47"#
            ],
            "cwd": dir.path_str()
        }),
    );
    let (events, result) = daemon.reply_with_events(1);
    assert_eq!(result.json["exitCode"], 47);
    assert!(!events.is_empty());
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "daemon kept draining after its one-second cap"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn exec_receives_sigterm_after_abrupt_daemon_death() {
    let dir = TempDir::with_prefix("kiana-env-rs-exec-parent-death-");
    let marker = dir.path_str().to_owned() + "/stopped";
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    daemon.request(
        1,
        "exec",
        json!({
            "argv": [
                "/bin/sh",
                "-c",
                r#"trap 'printf stopped > "$MARKER"; exit 0' TERM; printf ready; i=0; while [ "$i" -lt 100 ]; do sleep .02; i=$((i+1)); done"#
            ],
            "cwd": dir.path_str(),
            "env": { "MARKER": marker },
        }),
    );
    assert_eq!(
        daemon.wait_event(1, Duration::from_secs(3)).payload,
        b"ready"
    );
    daemon.kill();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !std::fs::metadata(&marker).is_ok_and(|metadata| metadata.len() == 7) {
        assert!(
            Instant::now() < deadline,
            "exec child did not receive SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read(&marker).unwrap(), b"stopped");
}
