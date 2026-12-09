//! 单元测试覆盖可脱离真实终端验证的部分：请求解析与默认值、尺寸边界、`target` 截断、
//! 输入通道与 EBADF 语义、尺寸校验先于 ioctl 及输入队列背压。
//! 测试用 `/dev/null` 充当 master，使 ioctl 必然失败，从而能验证错误映射；真实 pty 的
//! 端到端行为不在这里（`run` 会真正 fork 进程）。

use super::*;
#[cfg(unix)]
use std::sync::mpsc;

/// A terminal whose master is `/dev/null` on unix: the ioctl calls fail without a real pseudo-terminal.
#[cfg(unix)]
fn terminal(input: SyncSender<Input>, pid: u32) -> Terminal {
    Terminal {
        input,
        master: Arc::new(std::fs::File::open("/dev/null").expect("open /dev/null")),
        pid,
    }
}

#[cfg(unix)]
fn registered(id: u32, input: SyncSender<Input>) -> Terminals {
    Terminals {
        handles: Mutex::new(HashMap::from([(id, Arc::new(terminal(input, 0)))])),
        ..Terminals::default()
    }
}

fn failed(result: Result<Value, Failure>) -> Failure {
    match result {
        Ok(value) => panic!("expected a failure, got {value}"),
        Err(failure) => failure,
    }
}

#[test]
fn sizes_are_checked_against_the_terminal_bounds() {
    // Both ends of the accepted range, and the cell count reported as a number.
    assert_eq!(size(&json!({ "cols": 1 }), "cols").unwrap(), 1);
    assert_eq!(size(&json!({ "cols": 4096 }), "cols").unwrap(), 4096);
    for bad in [
        json!({ "cols": 0 }),
        json!({ "cols": 4097 }),
        json!({ "cols": 80.5 }),
        json!({ "cols": -1 }),
        json!({ "cols": "80" }),
        json!({ "cols": true }),
        json!({ "cols": null }),
        json!({}),
    ] {
        let failure = failed(size(&bad, "cols").map(|_| json!(null)));
        assert_eq!(failure.code, "EINVAL", "{bad}");
        assert_eq!(failure.message, "cols must be between 1 and 4096");
        assert_eq!(
            failure.to_json(),
            json!({
                "code": "EINVAL",
                "message": "cols must be between 1 and 4096",
            })
        );
    }
    // The key is named in the message, so `rows` reports itself.
    assert_eq!(
        failed(size(&json!({ "rows": 0 }), "rows").map(|_| json!(null))).message,
        "rows must be between 1 and 4096"
    );
}

#[test]
fn a_request_defaults_to_the_users_shell_and_inherited_environment() {
    let request = PtyRequest::from_json(&json!({ "cwd": "/tmp", "cols": 80, "rows": 24 })).unwrap();
    assert!(
        request.argv.is_none(),
        "no argv means the user's login shell"
    );
    assert_eq!(request.cwd, "/tmp");
    assert!(request.env.is_empty());
    assert!(
        request.inherit_env,
        "the environment is inherited unless asked not to"
    );
    assert_eq!((request.cols, request.rows), (80, 24));
}

#[test]
fn the_terminal_default_respects_explicit_and_inherited_term() {
    let mut env = Map::new();
    default_term(&mut env, false, None);
    assert!(env.is_empty());
    default_term(&mut env, true, Some(std::ffi::OsStr::new("vt100")));
    assert!(env.is_empty());
    default_term(&mut env, true, None);
    assert_eq!(env["TERM"], "xterm-256color");
    env.insert("TERM".into(), json!("screen"));
    default_term(&mut env, true, None);
    assert_eq!(env["TERM"], "screen");
}

#[test]
fn a_request_takes_argv_and_keeps_non_string_environment_values() {
    let request = PtyRequest::from_json(&json!({
        "argv": ["/bin/sh", "-c", "echo hi"],
        "cwd": "/tmp",
        "env": { "TERM": "xterm-256color", "NUMBER": 2, "FLAG": true },
        "inheritEnv": false,
        "cols": 100,
        "rows": 30,
    }))
    .unwrap();
    assert_eq!(request.argv.unwrap(), ["/bin/sh", "-c", "echo hi"]);
    assert_eq!(request.env["TERM"], json!("xterm-256color"));
    // Non-string values stay in the map; the spawn filters them out when it builds the environment.
    assert_eq!(request.env["NUMBER"], json!(2));
    assert_eq!(request.env["FLAG"], json!(true));
    assert!(!request.inherit_env);
    assert_eq!((request.cols, request.rows), (100, 30));
    // A non-boolean `inheritEnv` falls back to the default.
    let request = PtyRequest::from_json(&json!({
        "cwd": "/tmp", "cols": 80, "rows": 24, "inheritEnv": "no"
    }))
    .unwrap();
    assert!(request.inherit_env);
}

#[test]
fn argv_must_be_a_non_empty_array_of_strings() {
    for argv in [
        json!([]),
        json!("sh"),
        json!(["sh", 5]),
        json!({ "0": "sh" }),
        json!(true),
    ] {
        let failure = failed(
            PtyRequest::from_json(&json!({ "argv": argv, "cwd": "/tmp", "cols": 80, "rows": 24 }))
                .map(|_| json!(null)),
        );
        assert_eq!(failure.code, "EINVAL");
        assert_eq!(failure.message, "argv must be a non-empty array of strings");
    }
}

#[test]
fn a_request_needs_a_working_directory() {
    for missing in [
        json!({ "cols": 80, "rows": 24 }),
        json!({ "cwd": 5, "cols": 80, "rows": 24 }),
    ] {
        let failure = failed(PtyRequest::from_json(&missing).map(|_| json!(null)));
        assert_eq!(failure.code, "EINVAL");
        assert_eq!(failure.message, "pty needs cwd");
    }
    // The working directory is checked before the terminal size.
    let failure =
        failed(PtyRequest::from_json(&json!({ "cols": 0, "rows": 0 })).map(|_| json!(null)));
    assert_eq!(failure.message, "pty needs cwd");
}

#[cfg(unix)]
#[test]
fn a_registered_terminal_is_found_and_a_write_reaches_its_channel() {
    let (input, receiver) = mpsc::sync_channel(1);
    let terminals = registered(7, input);
    let found = find(&terminals, &json!({ "target": 7 })).unwrap();
    assert!(
        Arc::ptr_eq(
            &found,
            &terminals
                .handles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[&7]
        ),
        "the map's terminal, not a copy"
    );
    assert_eq!(
        write(&terminals, &json!({ "target": 7 }), b"hi".to_vec()).unwrap(),
        json!({})
    );
    assert_eq!(receiver.try_recv().unwrap().bytes.as_slice(), b"hi");
}

#[cfg(unix)]
#[test]
fn writing_to_a_terminal_whose_program_ended_reports_ebadf() {
    let (input, receiver) = mpsc::sync_channel(1);
    let terminals = registered(1, input);
    drop(receiver);
    let failure = failed(write(&terminals, &json!({ "target": 1 }), b"x".to_vec()));
    assert_eq!(failure.code, "EBADF");
    assert_eq!(failure.message, "the terminal has ended");
}

#[cfg(unix)]
#[test]
fn console_operations_reject_missing_and_unknown_targets() {
    let (input, _receiver) = mpsc::sync_channel(1);
    let terminals = registered(1, input);
    for json in [
        json!({}),
        json!({ "target": null }),
        json!({ "target": "1" }),
        json!({ "target": -1 }),
    ] {
        let failure = failed(write(&terminals, &json, Vec::new()));
        assert_eq!(failure.code, "EINVAL", "{json}");
        assert_eq!(failure.message, "missing field target");
    }
    let failure = failed(write(&terminals, &json!({ "target": 999 }), Vec::new()));
    assert_eq!(failure.code, "EBADF");
    assert_eq!(failure.message, "no running terminal with this id");
    // `resize` and `foreground` look the target up the same way, before they validate anything else.
    let failure = failed(resize(&terminals, &json!({})));
    assert_eq!(failure.message, "missing field target");
    let failure = failed(resize(&terminals, &json!({ "target": 999 })));
    assert_eq!(failure.message, "no running terminal with this id");
    let failure = failed(foreground(&terminals, &json!({ "target": 999 })));
    assert_eq!(failure.code, "EBADF");
    assert_eq!(failure.message, "no running terminal with this id");
}

#[cfg(unix)]
#[test]
fn the_target_is_truncated_to_the_wide_of_a_terminal_id() {
    // `target` arrives as a JSON number (u64) and addresses a map keyed by u32, as the protocol specifies.
    let (input, receiver) = mpsc::sync_channel(1);
    let terminals = registered(7, input);
    let target = (1u64 << 32) + 7;
    assert_eq!(
        write(&terminals, &json!({ "target": target }), b"x".to_vec()).unwrap(),
        json!({})
    );
    assert_eq!(receiver.try_recv().unwrap().bytes.as_slice(), b"x");
}

#[cfg(unix)]
#[test]
fn resize_reports_ioctl_on_pty_and_foreground_reports_tcgetpgrp() {
    let (input, _receiver) = mpsc::sync_channel(1);
    let terminals = registered(1, input);
    // A master that is not a terminal (here `/dev/null`): the ioctl fails with the fixed syscall and path names.
    let failure = failed(resize(
        &terminals,
        &json!({ "target": 1, "cols": 80, "rows": 24 }),
    ));
    let json = failure.to_json();
    assert_eq!(json["syscall"], "ioctl");
    assert_eq!(json["path"], "pty");
    assert!(
        failure.message.ends_with(", ioctl 'pty'"),
        "{}",
        failure.message
    );
    assert_eq!(json["message"], failure.message);
    let failure = failed(foreground(&terminals, &json!({ "target": 1 })));
    let json = failure.to_json();
    assert_eq!(json["syscall"], "tcgetpgrp");
    assert_eq!(json["path"], "pty");
    assert!(
        failure.message.ends_with(", tcgetpgrp 'pty'"),
        "{}",
        failure.message
    );
    // The size is validated before the ioctl, so a bad size never reaches the terminal.
    let failure = failed(resize(
        &terminals,
        &json!({ "target": 1, "cols": 0, "rows": 24 }),
    ));
    assert_eq!(failure.code, "EINVAL");
    assert_eq!(failure.message, "cols must be between 1 and 4096");
}

#[cfg(unix)]
#[test]
fn write_reports_backpressure_without_discarding_queued_input() {
    let (input, receiver) = mpsc::sync_channel(1);
    let terminals = registered(1, input);
    let target = json!({ "target": 1, "waitMs": 0 });
    write(&terminals, &target, b"first".to_vec()).unwrap();
    let failure = failed(write(&terminals, &target, b"retry".to_vec()));
    assert_eq!(failure.code, "EAGAIN");
    assert_eq!(receiver.try_recv().unwrap().bytes.as_slice(), b"first");
    write(&terminals, &target, b"retry".to_vec()).unwrap();
    assert_eq!(receiver.try_recv().unwrap().bytes.as_slice(), b"retry");
}

#[cfg(unix)]
#[test]
fn a_waiting_write_retries_the_whole_input_frame_after_the_queue_drains() {
    let (input, receiver) = mpsc::sync_channel(1);
    let terminals = registered(1, input);
    let target = json!({ "target": 1, "waitMs": 1000 });
    write(&terminals, &target, b"first".to_vec()).unwrap();
    std::thread::scope(|scope| {
        let next = scope.spawn(|| write(&terminals, &target, vec![b'x'; 128 * 1024]));
        std::thread::sleep(Duration::from_millis(25));
        assert_eq!(receiver.recv().unwrap().bytes.as_slice(), b"first");
        next.join().unwrap().unwrap();
        assert_eq!(receiver.recv().unwrap().bytes, vec![b'x'; 128 * 1024]);
    });
}

#[test]
fn the_input_budget_holds_bytes_until_the_write_finishes_or_is_dropped() {
    let budget = Arc::new(AtomicUsize::new(0));
    let first = Input::reserve(vec![0; crate::frame::MAX_FRAME], &budget).unwrap();
    let second = Input::reserve(vec![0; crate::frame::MAX_FRAME], &budget).unwrap();
    let Err(full) = Input::reserve(vec![0], &budget) else {
        panic!("accepted bytes over the global input budget");
    };
    assert_eq!(full.code, "EAGAIN");
    drop(first);
    assert!(Input::reserve(vec![0], &budget).is_ok());
    drop(second);
    assert_eq!(budget.load(Ordering::Relaxed), 0);
}
