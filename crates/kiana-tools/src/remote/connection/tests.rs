use super::start::random_token;
use super::wire::{MAX_FRAME, PING, REQUEST, RESULT, find_subslice, frame};
use super::*;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn frames_have_the_documented_header() {
    let mut json = Json::new();
    json.insert("op".to_owned(), Value::String("hello".to_owned()));
    let bytes = frame(REQUEST, 7, json, &[1, 2, 3]).expect("valid frame");
    let body = b"{\"op\":\"hello\"}";
    assert_eq!(
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize,
        9 + body.len() + 3
    );
    assert_eq!(bytes[4], REQUEST);
    assert_eq!(
        u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
        7
    );
    assert_eq!(
        u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]) as usize,
        body.len()
    );
    assert_eq!(&bytes[13..13 + body.len()], body);
    assert_eq!(&bytes[13 + body.len()..], &[1, 2, 3]);
}

#[test]
fn an_empty_json_object_is_two_braces() {
    let bytes = frame(PING, 0, Json::new(), &[]).expect("valid frame");
    assert_eq!(&bytes[13..], b"{}");
    assert_eq!(
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        11
    );
}

#[test]
fn frame_accepts_exactly_the_protocol_limit() {
    let payload = vec![0; MAX_FRAME - 9 - b"{}".len() + 1];
    let boundary =
        frame(REQUEST, 1, Json::new(), &payload[..payload.len() - 1]).expect("frame fits exactly");
    assert_eq!(boundary.len(), 4 + MAX_FRAME);
    let oversized = frame(REQUEST, 1, Json::new(), &payload).expect_err("frame is oversized");
    assert_eq!(oversized.code, "EINVAL");
    assert!(!is_connection_lost(&oversized));
}

#[tokio::test]
async fn oversized_request_returns_einval_before_trying_to_connect() {
    let connection = Connection::new(Vec::<String>::new());
    let options = RequestOptions {
        payload: Some(vec![0; MAX_FRAME]),
        ..RequestOptions::default()
    };
    let error = connection
        .request("unused", Json::new(), options)
        .await
        .expect_err("no daemon is needed to reject a too-large request");
    assert_eq!(error.code, "EINVAL");
}

#[test]
fn node_platform_translates_rust_names() {
    let info = RemoteInfo {
        os: "windows".to_owned(),
        arch: "aarch64".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(
        node_platform(&info),
        NodePlatform {
            platform: "win32".to_owned(),
            arch: "arm64".to_owned()
        }
    );
    let info = RemoteInfo {
        os: "macos".to_owned(),
        arch: "x86_64".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(
        node_platform(&info),
        NodePlatform {
            platform: "darwin".to_owned(),
            arch: "x64".to_owned()
        }
    );
    let info = RemoteInfo {
        os: "linux".to_owned(),
        arch: "x86".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(
        node_platform(&info),
        NodePlatform {
            platform: "linux".to_owned(),
            arch: "ia32".to_owned()
        }
    );
    let info = RemoteInfo {
        os: "freebsd".to_owned(),
        arch: "riscv64".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(
        node_platform(&info),
        NodePlatform {
            platform: "freebsd".to_owned(),
            arch: "riscv64".to_owned()
        }
    );
}

#[test]
fn remote_errors_default_like_the_typescript_class() {
    let error = RemoteError::new(Json::new());
    assert_eq!(error.code, "unknown");
    assert_eq!(error.message(), "Remote operation failed");
    assert!(error.path.is_none());
    assert!(!is_connection_lost(&error));

    let mut fields = Json::new();
    fields.insert("code".to_owned(), Value::String("ENOENT".to_owned()));
    fields.insert("message".to_owned(), Value::String("gone".to_owned()));
    fields.insert("path".to_owned(), Value::String("/x".to_owned()));
    let error = RemoteError::new(fields);
    assert_eq!(error.code, "ENOENT");
    assert_eq!(error.message(), "gone");
    assert_eq!(error.path.as_deref(), Some("/x"));

    let lost_error = RemoteError::lost("kiana-env connection lost");
    assert!(is_connection_lost(&lost_error));
    assert_eq!(lost_error.message(), "kiana-env connection lost");
}

#[tokio::test]
async fn a_missing_daemon_reports_a_diagnostic() {
    let connection = Connection::new(vec!["/definitely-not-a-real-kiana-env-command".to_owned()]);
    let error = connection
        .info()
        .await
        .expect_err("the program does not exist");
    assert_eq!(error.code, "spawn_error");
    assert!(
        error
            .message()
            .starts_with("The local kiana-env executable could not be found.")
    );
    assert!(
        error
            .message()
            .contains("cargo build --release -p kiana-env")
    );
    assert!(
        !error
            .message()
            .contains("definitely-not-a-real-kiana-env-command")
    );
    assert!(is_connection_lost(&error));
}

#[test]
fn find_subslice_locates_the_marker() {
    assert_eq!(
        find_subslice(b"xxKIANA-ENV ab\nrest", b"KIANA-ENV ab\n"),
        Some(2)
    );
    assert_eq!(find_subslice(b"nope", b"KIANA-ENV ab\n"), None);
    assert_eq!(find_subslice(b"", b"KIANA-ENV ab\n"), None);
}

#[test]
fn tokens_are_thirty_two_lowercase_hex_characters() {
    let token = random_token();
    assert_eq!(token.len(), 32);
    assert!(
        token
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_ne!(token, random_token());
}

/// 回归（review finding）：`spawn()` 同步抛出的 errno（ENAMETOOLONG 等）在 TS 里不是
/// `RemoteError`（没有 `lost`），`exec` 的 code 映射是 `unknown`，不是 `spawn_error`。
#[cfg(unix)]
#[tokio::test]
async fn a_synchronous_spawn_error_is_not_a_lost_connection() {
    let connection = Connection::new(vec![format!("/tmp/{}", "x".repeat(300))]);
    let error = connection
        .info()
        .await
        .expect_err("spawn fails synchronously");
    assert!(
        error
            .message()
            .contains("executable path is invalid or too long")
    );
    assert_eq!(error.code, "unknown");
    assert!(!is_connection_lost(&error));
}

/// E2BIG（参数超过 `MAX_ARG_STRLEN`，Linux 的限制）也是同步抛出。
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_e2big_spawn_error_is_not_a_lost_connection() {
    let connection = Connection::new(vec!["/bin/echo".to_owned(), "x".repeat(200_000)]);
    let error = connection.info().await.expect_err("spawn fails with E2BIG");
    assert!(error.message().contains("too many argument bytes"));
    assert_eq!(error.code, "unknown");
    assert!(!is_connection_lost(&error));
}

// -----------------------------------------------------------------------
// 回归（review findings）：close/hello/exit 的竞态
// -----------------------------------------------------------------------

#[cfg(unix)]
fn wait_for_pid(file: &std::path::Path) -> i32 {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(file)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the fake daemon did not write its pid");
}

#[cfg(unix)]
fn wait_for_process_exit(pid: i32) {
    for _ in 0..500 {
        // SAFETY: `kill(pid, 0)` 只检查进程是否存在，不发送信号。
        if unsafe { libc::kill(pid, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the daemon process {pid} is still alive");
}

/// 回归（review finding）：`close()` 落在 `#start` 的 closed 检查与 session 安装之间时，
/// 启动必须失败（"Connection closed"），子进程必须被杀掉——不能出现请求在 close() 之后仍然
/// 成功、daemon 继续运行的情况。TS 里这两步在同一个同步回合，不可能被打断。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_between_the_check_and_the_session_install_kills_the_child() {
    use std::sync::mpsc;

    let directory = tempfile::tempdir().expect("temporary directory");
    let pid_file = directory.path().join("pid");
    // 用符号链接而不是刚写好的脚本：并发测试的 fork 可能短暂继承写 fd，让 exec 报
    // ETXTBSY（Node 与 Rust 的同步 spawn 失败），与本用例无关。
    let program = directory.path().join("daemon-sh");
    std::os::unix::fs::symlink("/bin/sh", &program).expect("link the shell");
    let program = program.to_string_lossy().into_owned();

    let connection = Arc::new(Connection::new(vec![
        program.clone(),
        "-c".to_owned(),
        format!("echo $$ > '{}'; exec sleep 60", pid_file.display()),
        "sh".to_owned(),
    ]));
    let (reached_sender, reached) = mpsc::channel::<()>();
    let (release_sender, release) = mpsc::channel::<()>();
    *lock(&test_hooks::BEFORE_SESSION_INSTALL) = Some((
        program,
        Box::new(move || {
            let _ = reached_sender.send(());
            let _ = release.recv();
        }),
    ));

    let request_connection = Arc::clone(&connection);
    let request = tokio::spawn(async move {
        request_connection
            .request("ping", Json::new(), RequestOptions::default())
            .await
    });

    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("start reaches the window between the check and the install");
    // 子进程已经 spawn（钩子在 spawn 之后）；等它写下 pid 再 close。
    let pid = wait_for_pid(&pid_file);
    connection.close();
    release_sender.send(()).expect("release the start");

    let result = tokio::time::timeout(Duration::from_secs(10), request)
        .await
        .expect("the start fails promptly after close()")
        .expect("the request task does not panic");
    let error = result.expect_err("a request must not succeed after close()");
    assert_eq!(error.message(), "Connection closed");
    assert!(!is_connection_lost(&error));

    // close() 时 session 还没有安装；由 start 在锁内的复查负责杀掉子进程。
    wait_for_process_exit(pid);
}

/// 回归（review finding）：hello 还在等待时 close()，启动报 "Connection closed"
/// （TS 的 close 同步 teardown 拒绝了 hello），不是退出码消息。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_during_hello_reports_connection_closed() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let pid_file = directory.path().join("pid");
    let program = directory.path().join("daemon-sh");
    std::os::unix::fs::symlink("/bin/sh", &program).expect("link the shell");
    let program = program.to_string_lossy().into_owned();
    let connection = Arc::new(Connection::new(vec![
        program,
        "-c".to_owned(),
        format!("echo $$ > '{}'; exec sleep 60", pid_file.display()),
        "sh".to_owned(),
    ]));
    let request_connection = Arc::clone(&connection);
    let request = tokio::spawn(async move {
        request_connection
            .request("ping", Json::new(), RequestOptions::default())
            .await
    });
    // daemon 启动后永不回 hello；pid 文件说明 hello 已经发出。
    let pid = wait_for_pid(&pid_file);
    connection.close();
    let error = tokio::time::timeout(Duration::from_secs(10), request)
        .await
        .expect("the start fails promptly after close()")
        .expect("the request task does not panic")
        .expect_err("no request succeeds after close()");
    assert_eq!(error.message(), "Connection closed");
    assert!(!is_connection_lost(&error));
    wait_for_process_exit(pid);
}

/// 回归（review finding）：子进程在 hello 之前退出时报 TS 的 `failed` 消息（退出码），
/// 不是通用的 `kiana-env connection lost`。
#[cfg(unix)]
#[tokio::test]
async fn an_exit_before_hello_reports_the_exit_code() {
    let connection = Connection::new(vec!["sh".to_owned(), "-c".to_owned(), "exit 3".to_owned()]);
    let error = connection
        .info()
        .await
        .expect_err("the child exits before hello");
    assert!(
        error
            .message()
            .contains("exited with code 3 before it was ready")
    );
    assert!(error.message().contains("kiana-env --help"));
    assert!(is_connection_lost(&error));
}

#[cfg(unix)]
#[tokio::test]
async fn an_exit_by_signal_before_hello_reports_an_interruption() {
    let connection = Connection::new(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "kill -9 $$".to_owned(),
    ]);
    let error = connection.info().await.expect_err("the child is killed");
    assert!(
        error
            .message()
            .contains("stopped without an exit status before it was ready")
    );
    assert!(error.message().contains("kiana-env --help"));
    assert!(is_connection_lost(&error));
}

#[cfg(unix)]
const UNIT_DAEMON_ENV: &str = "KIANA_ENV_UNIT_DAEMON_MODE";
#[cfg(unix)]
const UNIT_DAEMON_TOKEN_ENV: &str = "KIANA_ENV_UNIT_DAEMON_TOKEN";

/// 重新执行本测试二进制的“daemon”：写同步行、回答 hello，然后退出或保持空闲。
///
/// 未设置标记变量时立即返回（普通 `cargo test` 也会运行这个用例）。
#[cfg(unix)]
#[test]
fn unit_daemon_child() {
    let Ok(mode) = std::env::var(UNIT_DAEMON_ENV) else {
        return;
    };
    if !matches!(
        mode.as_str(),
        "hello_then_exit" | "hello_then_idle" | "close_stdout"
    ) {
        return;
    }
    use std::io::{Read, Write};
    let token = std::env::var(UNIT_DAEMON_TOKEN_ENV).unwrap_or_default();
    let stdout = std::io::stdout();
    {
        let mut stdout = stdout.lock();
        let _ = writeln!(stdout, "KIANA-ENV {token}");
        let _ = stdout.flush();
    }
    let mut stdin = std::io::stdin();
    let mut header = [0u8; 4];
    if stdin.read_exact(&mut header).is_err() {
        std::process::exit(1);
    }
    let length = u32::from_be_bytes(header) as usize;
    let mut body = vec![0u8; length];
    if stdin.read_exact(&mut body).is_err() {
        std::process::exit(1);
    }
    let id = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
    let hello = serde_json::json!({
        "protocol": 1,
        "version": "1.1.0",
        "os": "linux",
        "arch": "x86_64",
        "home": "/home/u",
        "separator": "/",
        "tmpdir": "/tmp",
        "cwd": "/work",
        "driveCwds": {},
        "pid": std::process::id(),
    });
    if mode != "hello_then_exit" {
        // SAFETY: Only this test child changes its signal disposition.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    }
    let json = hello.as_object().cloned().expect("hello is an object");
    let reply = frame(RESULT, id, json, &[]).expect("valid frame");
    let _ = stdout.lock().write_all(&reply);
    let _ = stdout.lock().flush();
    if mode == "close_stdout" {
        // Wait for the test's request to be in flight before closing the pipe.
        if stdin.read_exact(&mut header).is_err() {
            std::process::exit(1);
        }
        // SAFETY: This child owns its stdout and does not use it again.
        unsafe { libc::close(libc::STDOUT_FILENO) };
    }
    if mode != "hello_then_exit" {
        std::thread::sleep(Duration::from_secs(60));
    }
    std::process::exit(0);
}

/// 回归（同类并发问题）：`close()` 的 teardown 不能插在 `#send` 的存活检查与 pending 登记
/// 之间——TS 里两者在同一个同步回合，插进去的 teardown 会先 drain 空的 pending，请求就
/// 永远等不到结果（挂起）。修复后请求以 `lost` 立刻结算。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_between_the_liveness_check_and_the_pending_install_settles_the_request() {
    use std::sync::mpsc;

    let executable = std::env::current_exe()
        .expect("the test binary path")
        .to_string_lossy()
        .into_owned();
    let connection = Arc::new(Connection::new(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        format!(
            "{UNIT_DAEMON_ENV}=hello_then_idle {UNIT_DAEMON_TOKEN_ENV}=\"$4\" exec \"$1\" --exact remote::connection::tests::unit_daemon_child --nocapture"
        ),
        "sh".to_owned(),
        executable,
    ]));
    let info = connection.info().await.expect("hello with the idle daemon");
    let daemon_pid = info.pid as i32;

    let (reached_sender, reached) = mpsc::channel::<()>();
    let (release_sender, release) = mpsc::channel::<()>();
    *lock(&test_hooks::BEFORE_PENDING) = Some((
        "ping".to_owned(),
        Box::new(move || {
            let _ = reached_sender.send(());
            let _ = release.recv();
        }),
    ));

    let request_connection = Arc::clone(&connection);
    let request = tokio::spawn(async move {
        request_connection
            .request("ping", Json::new(), RequestOptions::default())
            .await
    });
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("the request reaches the window before registering pending");
    connection.close();
    release_sender.send(()).expect("release the request");
    let error = tokio::time::timeout(Duration::from_secs(10), request)
        .await
        .expect("the request settles after close() instead of hanging")
        .expect("the request task does not panic")
        .expect_err("the daemon was torn down");
    assert!(is_connection_lost(&error));
    assert_eq!(error.message(), "kiana-env connection lost");

    // daemon 忽略了 SIGTERM；用 SIGKILL 清理并等退出观察任务回收它。
    // SAFETY: `kill` 只向本测试启动的子进程发信号。
    unsafe {
        libc::kill(daemon_pid, libc::SIGKILL);
    }
    wait_for_process_exit(daemon_pid);
}

/// 回归（review finding）：daemon 回了 hello 之后立刻退出时，已经派发的 hello 优先
/// （TS 里 stdout 的 data 事件通常先于 'exit'），启动成功，而不是报
/// `exited ... before it was ready`。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hello_reply_that_arrives_before_the_exit_starts_the_connection() {
    let executable = std::env::current_exe()
        .expect("the test binary path")
        .to_string_lossy()
        .into_owned();
    let command = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        format!(
            "{UNIT_DAEMON_ENV}=hello_then_exit {UNIT_DAEMON_TOKEN_ENV}=\"$4\" exec \"$1\" --exact remote::connection::tests::unit_daemon_child --nocapture"
        ),
        "sh".to_owned(),
        executable,
    ];
    let connection = Connection::new(command);
    let info = connection
        .info()
        .await
        .expect("the hello reply starts the connection");
    assert_eq!(info.protocol, 1.0);
    assert_eq!(info.os, "linux");
}

#[cfg(unix)]
fn unit_daemon_connection(mode: &str) -> Connection {
    let executable = std::env::current_exe().expect("current test binary");
    Connection::new(vec![
        "sh".to_owned(),
        "-c".to_owned(),
        format!(
            "{UNIT_DAEMON_ENV}={mode} {UNIT_DAEMON_TOKEN_ENV}=\"$4\" exec \"$1\" --exact remote::connection::tests::unit_daemon_child --nocapture"
        ),
        "sh".to_owned(),
        executable.to_string_lossy().into_owned(),
    ])
}

#[cfg(unix)]
#[tokio::test]
async fn stdout_eof_settles_a_request_while_the_process_is_still_alive() {
    let connection = unit_daemon_connection("close_stdout");
    let info = connection.info().await.expect("hello");
    let error = tokio::time::timeout(
        Duration::from_secs(1),
        connection.request("wait_for_eof", Json::new(), RequestOptions::default()),
    )
    .await
    .expect("EOF is reported without waiting for timeout or process exit")
    .expect_err("EOF loses the session");
    assert!(is_connection_lost(&error));
    assert!(!connection.is_alive());
    // SAFETY: Signal zero only tests this child PID for existence.
    assert_eq!(unsafe { libc::kill(info.pid as i32, 0) }, 0);
    connection.close_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_the_connection_escalates_and_reaps_a_term_resistant_child() {
    let connection = unit_daemon_connection("hello_then_idle");
    let info = connection.info().await.expect("hello");
    let start = std::time::Instant::now();
    drop(connection);
    tokio::task::spawn_blocking(move || wait_for_process_exit(info.pid as i32))
        .await
        .expect("the supervisor reaped the daemon");
    assert!(start.elapsed() >= Duration::from_secs(2));
}

#[cfg(unix)]
#[tokio::test]
async fn request_id_wrap_skips_zero_and_pending_ids() {
    let connection = unit_daemon_connection("hello_then_idle");
    let session = connection.session().await.expect("hello");
    let ids = Arc::new(Mutex::new(Vec::new()));
    let options = RequestOptions {
        on_start: Some(Arc::new({
            let ids = ids.clone();
            move |id, _| lock(&ids).push(id)
        })),
        ..RequestOptions::default()
    };
    for _ in 0..3 {
        connection.set_next_id(u32::MAX);
        drop(connection.request_now(session, "stay_pending", Json::new(), options.clone()));
    }
    assert_eq!(*lock(&ids), [u32::MAX, 1, 2]);
    connection.close_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_daemon_that_never_settles_cancel_loses_the_session() {
    let connection = unit_daemon_connection("hello_then_idle");
    let session = connection.session().await.expect("hello");
    let signal = AbortSignal::new();
    let request = connection.request_now(
        session,
        "ignore_cancel",
        Json::new(),
        RequestOptions {
            signal: Some(signal.clone()),
            ..RequestOptions::default()
        },
    );
    signal.abort_without_reason();
    let error = tokio::time::timeout(Duration::from_secs(6), request)
        .await
        .expect("cancel cannot keep a request alive indefinitely")
        .expect_err("an unresponsive peer loses the session");
    assert!(is_connection_lost(&error));
    assert_eq!(error.message(), "kiana-env cancellation timed out");
    connection.close();
}

#[cfg(unix)]
#[tokio::test]
async fn a_full_stdin_queue_rejects_new_sync_requests_and_tears_down_on_required_cleanup() {
    use super::session::STDIN_CAPACITY;

    let connection = unit_daemon_connection("hello_then_idle");
    let session = connection.session().await.expect("hello");
    for _ in 0..STDIN_CAPACITY {
        drop(connection.request_now(
            session,
            "fill_queue",
            Json::new(),
            RequestOptions::default(),
        ));
    }
    let overflow = connection
        .request_now(session, "overflow", Json::new(), RequestOptions::default())
        .await
        .expect_err("the queue cannot accept another synchronous request");
    assert_eq!(overflow.code, "EAGAIN");
    assert!(connection.is_alive());
    let cleanup = connection
        .close_handle_now(session, 1)
        .await
        .expect_err("a blocked mandatory cleanup fails the session");
    assert_eq!(cleanup.code, "EAGAIN");
    assert!(!connection.is_alive());
    connection.close();
}

#[cfg(unix)]
#[tokio::test]
async fn abort_releases_a_request_waiting_for_stdin_capacity() {
    use super::session::STDIN_CAPACITY;

    let connection = unit_daemon_connection("hello_then_idle");
    let session = connection.session().await.expect("hello");
    for _ in 0..STDIN_CAPACITY {
        drop(connection.request_now(
            session,
            "fill_queue",
            Json::new(),
            RequestOptions::default(),
        ));
    }
    let signal = AbortSignal::new();
    let mut request = std::pin::pin!(connection.request(
        "never_sent",
        Json::new(),
        RequestOptions {
            signal: Some(signal.clone()),
            ..RequestOptions::default()
        },
    ));
    std::future::poll_fn(|cx| {
        assert!(request.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    signal.abort_without_reason();
    let error = request.await.expect_err("abort before queue admission");
    assert_eq!(error.code, "aborted");
    assert!(connection.is_alive());
    connection.close();
}
