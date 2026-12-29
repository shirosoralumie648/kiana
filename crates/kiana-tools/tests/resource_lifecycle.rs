#![cfg(unix)]

use crate::remote_common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kiana_tools::remote::connection::Json;
use kiana_tools::remote::env::FileSystem;
use kiana_tools::remote::{
    Connection, RemoteExecutionEnv, RemoteExecutionEnvOptions, RemoteWatchOptions, RemoteWatcher,
    RequestOptions, TerminalOptions, open_terminal,
};
use serde_json::Value;

fn fixture(
    dir: &remote_common::TempDir,
    mut config: remote_common::FakeDaemonConfig,
) -> (Arc<Connection>, String) {
    let log = dir.join_str("frames.log");
    config.log = Some(log.clone());
    let config = remote_common::write_fake_daemon_config(dir, &config);
    let connection = Arc::new(Connection::new(remote_common::fake_daemon_command(&config)));
    (connection, log)
}

fn environment(connection: Arc<Connection>) -> RemoteExecutionEnv {
    RemoteExecutionEnv::new(RemoteExecutionEnvOptions {
        connection,
        id: "resource-lifecycle".to_owned(),
        cwd: "/work".to_owned(),
        shell_path: None,
        shell_env: None,
        watch: None,
    })
}

fn frames(log: &str) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn has_op(frame: &Value, op: &str) -> bool {
    frame["json"]
        .as_str()
        .and_then(|body| serde_json::from_str::<Value>(body).ok())
        .is_some_and(|body| body["op"] == op)
}

async fn wait_for_frame(log: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(frame) = frames(log).into_iter().find(&predicate) {
                return frame;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("expected frame reaches the daemon")
}

async fn expect_cancellation(log: &str, op: &str) {
    let request = wait_for_frame(log, |frame| has_op(frame, op)).await;
    wait_for_frame(log, |frame| {
        frame["kind"] == 5 && frame["id"] == request["id"]
    })
    .await;
}

fn terminal_options() -> TerminalOptions {
    TerminalOptions::new("/work", 80, 24, Arc::new(|_| {}))
}

#[allow(
    clippy::result_large_err,
    reason = "the test uses the public watcher result type"
)]
fn open_watch(
    connection: Arc<Connection>,
) -> impl Future<Output = Result<RemoteWatcher, kiana_tools::remote::RemoteError>> {
    RemoteWatcher::open(
        connection,
        vec![],
        Arc::new(|_| {}),
        RemoteWatchOptions::default(),
    )
}

#[tokio::test]
async fn dropped_readers_close_their_handles_once() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-readers-");
    let (connection, log) = fixture(&dir, remote_common::FakeDaemonConfig::default());
    let env = environment(Arc::clone(&connection));
    let context = remote_common::context();
    let binary = env
        .open_binary_reader("binary", None, context)
        .await
        .unwrap();
    drop(binary);
    let text = env.open_text_line_reader("text", context).await.unwrap();
    drop(text);
    let directory = env.open_dir_reader(".", context).await.unwrap();
    drop(directory);
    let explicitly_closed = env
        .open_binary_reader("closed", None, context)
        .await
        .unwrap();
    explicitly_closed.close(context).await;
    drop(explicitly_closed);
    connection
        .request("lstat", Json::new(), RequestOptions::default())
        .await
        .unwrap();
    assert_eq!(
        frames(&log)
            .iter()
            .filter(|frame| has_op(frame, "close"))
            .count(),
        4
    );
}

#[tokio::test]
async fn cancelled_open_closes_the_handle_from_the_late_reply() {
    const HANDLE: u64 = (1 << 53) + 1;
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-abandoned-open-");
    let gate = dir.join_str("reply-gate");
    let (connection, log) = fixture(
        &dir,
        remote_common::FakeDaemonConfig {
            open_reply_gate: Some(gate.clone()),
            file_handle: Some(HANDLE),
            ..Default::default()
        },
    );
    let env = environment(Arc::clone(&connection));
    let opening = tokio::spawn(async move {
        env.open_binary_reader("abandoned", None, remote_common::context())
            .await
    });
    wait_for_frame(&log, |frame| has_op(frame, "open")).await;
    opening.abort();
    assert!(matches!(opening.await, Err(error) if error.is_cancelled()));
    std::fs::File::create(Path::new(&gate)).unwrap();
    let close = wait_for_frame(&log, |frame| has_op(frame, "close")).await;
    let body: Value = serde_json::from_str(close["json"].as_str().unwrap()).unwrap();
    assert_eq!(body["handle"], HANDLE);
    assert!(connection.is_alive());
}

#[tokio::test]
async fn dropping_terminal_cancels_only_its_pty() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-terminal-");
    let (connection, log) = fixture(
        &dir,
        remote_common::FakeDaemonConfig {
            cancel_errors: true,
            ..Default::default()
        },
    );
    let terminal = open_terminal(Arc::clone(&connection), terminal_options())
        .await
        .unwrap();
    drop(terminal);
    expect_cancellation(&log, "pty").await;
    assert!(connection.is_alive());
}

#[tokio::test]
async fn dropping_terminal_open_cancels_before_started() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-terminal-open-");
    let (connection, log) = fixture(
        &dir,
        remote_common::FakeDaemonConfig {
            cancel_errors: true,
            pty_no_started: true,
            ..Default::default()
        },
    );
    let opening = tokio::spawn(open_terminal(Arc::clone(&connection), terminal_options()));
    wait_for_frame(&log, |frame| has_op(frame, "pty")).await;
    opening.abort();
    assert!(matches!(opening.await, Err(error) if error.is_cancelled()));
    expect_cancellation(&log, "pty").await;
    assert!(connection.is_alive());
}

#[tokio::test]
async fn dropping_watcher_cancels_only_its_watch() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-watch-");
    let (connection, log) = fixture(
        &dir,
        remote_common::FakeDaemonConfig {
            cancel_errors: true,
            ..Default::default()
        },
    );
    drop(open_watch(Arc::clone(&connection)).await.unwrap());
    expect_cancellation(&log, "watch").await;
    assert!(connection.is_alive());
}

#[tokio::test]
async fn dropping_watch_open_cancels_before_ready() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-watch-open-");
    let (connection, log) = fixture(
        &dir,
        remote_common::FakeDaemonConfig {
            cancel_errors: true,
            watch_no_ready: true,
            ..Default::default()
        },
    );
    let opening = tokio::spawn(open_watch(Arc::clone(&connection)));
    wait_for_frame(&log, |frame| has_op(frame, "watch")).await;
    opening.abort();
    assert!(matches!(opening.await, Err(error) if error.is_cancelled()));
    expect_cancellation(&log, "watch").await;
    assert!(connection.is_alive());
}

#[tokio::test]
async fn dropping_watcher_during_backoff_does_not_reopen_it() {
    let dir = remote_common::TempDir::with_prefix("kiana-env-resource-watch-backoff-");
    let (connection, log) = fixture(&dir, remote_common::FakeDaemonConfig::default());
    let watch = open_watch(Arc::clone(&connection)).await.unwrap();
    let pid = connection.info().await.unwrap().pid;
    let status = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    tokio::time::timeout(Duration::from_secs(5), async {
        while connection.is_alive() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("connection notices the disconnect");
    drop(watch);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(
        frames(&log)
            .iter()
            .filter(|frame| has_op(frame, "watch"))
            .count(),
        1
    );
    assert!(!connection.is_alive());
}
