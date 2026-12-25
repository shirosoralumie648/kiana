#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kiana_lsp::normalize::HoverContent;
use kiana_lsp::{
    LspClient, LspConfig, LspError, LspNotification, LspOperation, LspResponse, LspServerConfig,
    LspServerManager, ServerState, ServerStatus,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::task::LocalSet;
use tokio_util::sync::CancellationToken;
use url::Url;

const HOVER: &str = "textDocument/hover";
const PROMPT: Duration = Duration::from_millis(200);
const TEST_DEADLINE: Duration = Duration::from_secs(5);

#[test]
fn fake_lsp_server_entry() {
    if let Ok(scenario) = std::env::var("KIANA_FAKE_LSP_SCENARIO") {
        support::fake_lsp::run(&scenario);
    }
}

struct Fake {
    root: TempDir,
    path: PathBuf,
    config: LspServerConfig,
}

impl Fake {
    fn new(scenario: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source file.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let mut config = LspServerConfig::new(std::env::current_exe().unwrap().to_str().unwrap());
        config.args = ["--exact", test_name!("fake_lsp_server_entry")]
            .map(str::to_owned)
            .to_vec();
        config
            .env
            .insert("KIANA_FAKE_LSP_SCENARIO".to_owned(), scenario.to_owned());
        config
            .env
            .insert("KIANA_FAKE_AUTH_TOKEN".into(), "sensitive".into());
        config.file_extensions.push(".rs".to_owned());
        Self { root, path, config }
    }

    async fn start(&self) -> LspClient {
        LspClient::start(self.config.clone(), self.root.path())
            .await
            .unwrap()
    }

    fn hover(&self, line: u32) -> Value {
        hover_params(&self.path, line)
    }

    fn manager(&self) -> LspServerManager {
        let config = LspConfig {
            servers: [("fake".to_owned(), self.config.clone())]
                .into_iter()
                .collect(),
        };
        LspServerManager::new(config, self.root.path())
    }

    fn log_starts(&mut self) -> PathBuf {
        let log = self.root.path().join("starts");
        self.config.env.insert(
            "KIANA_FAKE_LSP_STARTS".into(),
            log.to_str().unwrap().to_owned(),
        );
        log
    }
}

fn hover_params(path: &Path, line: u32) -> Value {
    json!({
        "textDocument": { "uri": Url::from_file_path(path).unwrap().as_str() },
        "position": { "line": line, "character": 0 },
    })
}

async fn notification(receiver: &mut broadcast::Receiver<LspNotification>, method: &str) -> Value {
    tokio::time::timeout(TEST_DEADLINE, async {
        loop {
            let message = receiver.recv().await.unwrap();
            if message.method == method {
                return message.params;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {method}"))
}

async fn shutdown(client: &LspClient) {
    client.shutdown().await.unwrap();
    let status = client.try_wait().unwrap().expect("child was not reaped");
    assert!(status.success(), "server did not exit cleanly: {status}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_and_document_lifecycle_on_a_shared_client() {
    let mut fake = Fake::new("diagnostics");
    fake.config.initialization_options = Some(json!({"enabled": true}));
    fake.config.settings = Some(json!({"rust": {"check": {"command": "clippy"}}}));
    for key in [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "NODE_OPTIONS",
        "NPM_CONFIG_NODE_OPTIONS",
        "BASH_ENV",
        "ENV",
        "PYTHONSTARTUP",
    ] {
        fake.config.env.insert(key.to_owned(), "blocked".into());
    }
    for (key, value) in [
        ("KIANA_SAFE_SETTING", "retained"),
        ("RUSTC_WRAPPER", "sccache"),
        ("MY_AUTH_MODE", "offline"),
    ] {
        fake.config.env.insert(key.into(), value.into());
    }
    let manager = std::sync::Arc::new(fake.manager());
    let path = fake.path.clone();
    let cloned = manager.clone();
    let client = tokio::spawn(async move {
        cloned
            .client_for_file_shared(&path, &CancellationToken::new())
            .await
            .unwrap()
    })
    .await
    .unwrap();
    let token = CancellationToken::new();
    let mut events = client.subscribe_notifications();
    let uri = client.open_document(&fake.path, &token).await.unwrap();
    notification(&mut events, "textDocument/publishDiagnostics").await;
    assert_eq!(client.diagnostics(&uri)[0]["message"], "push");
    let pulled = client.pull_diagnostics(&uri, &token).await.unwrap();
    assert_eq!(pulled[0]["message"], "pull");
    assert_eq!(client.pull_diagnostics(&uri, &token).await.unwrap(), pulled);
    assert_eq!(client.diagnostics(&uri).len(), 2);

    std::fs::write(&fake.path, "fn updated() {}\n").unwrap();
    client.save_document(&fake.path, &token).await.unwrap();
    notification(&mut events, "fake/saved").await;
    assert_eq!(client.document_version(&uri), Some(2));
    assert!(
        client.diagnostics(&uri).is_empty(),
        "old diagnostics were retained"
    );
    client.close_document(&fake.path, &token).await.unwrap();
    notification(&mut events, "fake/closed").await;
    assert_eq!(client.document_version(&uri), None);
    assert_eq!(client.open_document(&fake.path, &token).await.unwrap(), uri);
    assert_eq!(client.document_version(&uri), Some(3));
    manager.shutdown_all().await.unwrap();
    assert!(client.try_wait().unwrap().unwrap().success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_all_runs_servers_in_parallel() {
    let fake = Fake::new("parallel_shutdown");
    let ready = fake.root.path().join("rust-ready");
    let peer = fake.root.path().join("go-ready");
    let mut rust = fake.config.clone();
    let mut go = fake.config.clone();
    go.file_extensions = vec!["go".to_owned()];
    for (config, ready, peer) in [
        (&mut rust, ready.as_path(), peer.as_path()),
        (&mut go, &peer, &ready),
    ] {
        config.env.insert(
            "KIANA_FAKE_SHUTDOWN_READY".into(),
            ready.to_str().unwrap().to_owned(),
        );
        config.env.insert(
            "KIANA_FAKE_SHUTDOWN_PEER".into(),
            peer.to_str().unwrap().to_owned(),
        );
    }
    let config = LspConfig {
        servers: [("rust".into(), rust), ("go".into(), go)]
            .into_iter()
            .collect(),
    };
    let manager = LspServerManager::new(config, fake.root.path());
    let token = CancellationToken::new();
    let rust = manager
        .client_for_file_shared(Path::new("main.rs"), &token)
        .await
        .unwrap();
    let go = manager
        .client_for_file_shared(Path::new("main.go"), &token)
        .await
        .unwrap();
    tokio::time::timeout(TEST_DEADLINE, manager.shutdown_all())
        .await
        .unwrap()
        .unwrap();
    assert!(rust.try_wait().unwrap().unwrap().success());
    assert!(go.try_wait().unwrap().unwrap().success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_all_interrupts_an_incomplete_startup() {
    let mut fake = Fake::new("hold_initialize");
    let log = fake.log_starts();
    fake.config.startup_timeout = Duration::from_secs(30);
    let manager = fake.manager();
    let token = CancellationToken::new();
    let shutdown = async {
        while !log.is_file() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        manager.shutdown_all().await.unwrap();
    };
    let (startup, ()) = tokio::time::timeout(TEST_DEADLINE, async {
        tokio::join!(manager.client_for_file_shared(&fake.path, &token), shutdown)
    })
    .await
    .unwrap();
    assert!(matches!(startup, Err(LspError::Cancelled)));
    assert_eq!(
        manager.status("fake").await.unwrap().unwrap().state,
        ServerState::Stopped
    );
}

#[tokio::test]
async fn manager_retries_startup_timeouts_after_backoff() {
    let mut fake = Fake::new("hold_initialize_once");
    let log = fake.log_starts();
    fake.config.startup_timeout = Duration::from_millis(300);
    let manager = fake.manager();
    let token = CancellationToken::new();
    assert!(matches!(
        tokio::time::timeout(
            TEST_DEADLINE,
            manager.client_for_file_shared(&fake.path, &token)
        )
        .await
        .unwrap(),
        Err(LspError::StartupFailed { source, .. })
            if matches!(source.as_ref(), LspError::Timeout { .. })
    ));
    let backoff = manager.status("fake").await.unwrap().unwrap();
    assert_eq!(backoff.state, ServerState::Backoff);
    assert!(backoff.retry_at.is_some());
    assert!(
        backoff
            .process_diagnostics()
            .unwrap()
            .stderr_tail
            .contains("still loading the workspace")
    );
    let client = tokio::time::timeout(
        TEST_DEADLINE,
        manager.client_for_file_shared(&fake.path, &token),
    )
    .await
    .unwrap()
    .unwrap();
    let running = manager.status("fake").await.unwrap().unwrap();
    assert_eq!(running.state, ServerState::Running);
    assert_eq!(running.restart_count, 1);
    assert!(running.last_error.is_none());
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 2);
    manager.shutdown_all().await.unwrap();
    assert!(client.try_wait().unwrap().unwrap().success());
}

#[tokio::test]
async fn project_markers_use_separate_servers_with_workspace_relative_documents() {
    let mut fake = Fake::new("handshake");
    fake.config.root_markers.push("Cargo.toml".into());
    let root = fake.root.path();
    let a = Path::new("a/main.rs");
    let b = Path::new("b/main.rs");
    for path in [a, b] {
        let folder = root.join(path.parent().unwrap());
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("Cargo.toml"), "").unwrap();
        std::fs::write(root.join(path), "fn main() {}\n").unwrap();
    }
    let manager = fake.manager();
    let token = CancellationToken::new();
    let client_a = manager.client_for_file_shared(a, &token).await.unwrap();
    let client_b = manager.client_for_file_shared(b, &token).await.unwrap();
    assert_ne!(client_a.pid(), client_b.pid());
    assert_eq!(
        client_a
            .open_document(a, &token)
            .await
            .unwrap()
            .to_file_path()
            .unwrap(),
        root.join(a)
    );
    assert_eq!(
        client_b
            .open_document(b, &token)
            .await
            .unwrap()
            .to_file_path()
            .unwrap(),
        root.join(b)
    );
    manager.shutdown_all().await.unwrap();
}

#[tokio::test]
async fn lsp_rpc_handshake_and_did_open() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("handshake");
            let client = fake.start().await;
            let cancellation = CancellationToken::new();
            assert_eq!(client.server_capabilities()["hoverProvider"], true);
            let uri = client.document_uri(&fake.path).unwrap();
            assert_eq!(client.document_version(&uri), None);
            let result = client
                .request_operation(
                    &fake.path,
                    LspOperation::Hover,
                    fake.hover(1),
                    &cancellation,
                )
                .await
                .unwrap();
            let LspResponse::Hover(Some(result)) = result else {
                panic!("expected normalized hover");
            };
            assert_eq!(
                result.contents,
                vec![HoverContent::PlainText {
                    value: "hover 1".to_owned()
                }]
            );
            assert_eq!(client.document_version(&uri), Some(1));
            std::fs::write(&fake.path, "fn updated() {}\n").unwrap();
            assert_eq!(
                client
                    .request_for_file(&fake.path, HOVER, fake.hover(2), &cancellation)
                    .await
                    .unwrap()["contents"]["value"],
                "fn updated() {}\n"
            );
            assert_eq!(client.document_version(&uri), Some(2));
            shutdown(&client).await;
        })
        .await;
}

#[tokio::test]
#[cfg(unix)]
async fn graceful_shutdown_releases_descendant_fifo() {
    LocalSet::new()
        .run_until(async {
            use std::ffi::CString;
            use std::io::{ErrorKind, Read};
            use std::os::unix::fs::OpenOptionsExt;

            let mut fake = Fake::new("handshake");
            let path = fake.root.path().join("descendant.fifo");
            let fifo_path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: the path is NUL-terminated and stays alive through the call.
            let created = unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) };
            assert_eq!(created, 0, "{}", std::io::Error::last_os_error());
            let mut fifo = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path)
                .unwrap();
            fake.config.env.insert(
                "KIANA_TEST_DESCENDANT_FIFO".into(),
                "descendant.fifo".into(),
            );
            let client = fake.start().await;
            let mut buf = [0];
            assert_eq!(
                fifo.read(&mut buf).unwrap_err().kind(),
                ErrorKind::WouldBlock,
                "descendant holds the open write descriptor"
            );
            shutdown(&client).await;
            let read = tokio::time::timeout(TEST_DEADLINE, async {
                loop {
                    match fifo.read(&mut buf) {
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        result => break result,
                    }
                }
            })
            .await;
            assert_eq!(read.expect("descendant kept its descriptor").unwrap(), 0);
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_id_pairing() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("id_pairing");
            let client = fake.start().await;
            let result = client
                .request_for_file(&fake.path, HOVER, fake.hover(9), &CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(result["contents"]["value"], "hover 9");
            shutdown(&client).await;
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_cancel_sends_cancel_request() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("silent");
            let client = fake.start().await;
            let cancellation = CancellationToken::new();
            let mut events = client.subscribe_notifications();
            let request = client.request_for_file(&fake.path, HOVER, fake.hover(0), &cancellation);
            let cancel = async {
                let received = notification(&mut events, "fake/requestReceived").await;
                cancellation.cancel();
                let cancelled = notification(&mut events, "fake/cancelReceived").await;
                assert_eq!(cancelled["id"], received["id"]);
            };
            let (result, ()) = tokio::join!(request, cancel);
            assert!(matches!(result, Err(LspError::Cancelled)));
            shutdown(&client).await;
        })
        .await;
}

#[cfg(unix)]
async fn kill(client: &LspClient) {
    let pid = client.pid().expect("server is running");
    let status = tokio::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .await
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
async fn assert_killed_and_reaped(client: &LspClient) {
    use std::os::unix::process::ExitStatusExt;

    let exit = tokio::time::timeout(TEST_DEADLINE, client.wait_for_exit())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exit.signal(), Some(9));
    assert_eq!(client.try_wait().unwrap(), Some(exit));
}

#[cfg(unix)]
#[tokio::test]
async fn lsp_rpc_kill_9_returns_structured_error() {
    use std::os::unix::process::ExitStatusExt;

    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("silent");
            let client = fake.start().await;
            let mut events = client.subscribe_notifications();
            let token = CancellationToken::new();
            let first = client.request_for_file(&fake.path, HOVER, fake.hover(1), &token);
            let second = client.request_for_file(&fake.path, HOVER, fake.hover(2), &token);
            let crash = async {
                notification(&mut events, "fake/requestReceived").await;
                notification(&mut events, "fake/requestReceived").await;
                kill(&client).await;
            };
            let (first, second, ()) =
                tokio::time::timeout(TEST_DEADLINE, async { tokio::join!(first, second, crash) })
                    .await
                    .unwrap();
            for result in [first, second] {
                let Err(LspError::ProcessExited {
                    command,
                    status,
                    stderr_tail,
                }) = result
                else {
                    panic!("expected a structured process exit, got {result:?}");
                };
                assert_eq!(command, fake.config.command);
                assert_eq!(status.and_then(|status| status.signal()), Some(9));
                assert!(stderr_tail.contains("still indexing hover results"));
            }
            assert_killed_and_reaped(&client).await;
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_timeout() {
    let mut fake = Fake::new("silent");
    let timeout = Duration::from_millis(300);
    fake.config.request_timeout = timeout;
    let manager = fake.manager();
    let token = CancellationToken::new();
    let client = manager.client_for_file(&fake.path, &token).await.unwrap();
    let mut events = client.subscribe_notifications();
    client.open_document(&fake.path, &token).await.unwrap();
    let start = Instant::now();
    let result = tokio::time::timeout(
        TEST_DEADLINE,
        manager.request(&fake.path, HOVER, fake.hover(0), &token),
    )
    .await
    .unwrap();
    let Err(LspError::RequestTimedOut {
        command,
        method,
        timeout: actual,
        diagnostics,
    }) = result
    else {
        panic!("expected a structured request timeout, got {result:?}");
    };
    assert_eq!(command, fake.config.command);
    assert_eq!(method, HOVER);
    assert_eq!(actual, timeout);
    assert!(
        diagnostics
            .stderr_tail
            .contains("still indexing hover results")
    );
    assert!(diagnostics.exit_status.is_none());
    assert!(start.elapsed() >= timeout);
    let state = manager.status("fake").await.unwrap().unwrap();
    assert_eq!(state.state, ServerState::Running);
    assert_eq!(state.process_diagnostics(), Some(diagnostics));
    let requested = notification(&mut events, "fake/requestReceived").await;
    let cancelled = notification(&mut events, "fake/cancelReceived").await;
    assert_eq!(requested["id"], cancelled["id"]);
    manager.shutdown_all().await.unwrap();
}

#[tokio::test]
async fn lsp_rpc_child_no_leak() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("handshake");
            let client = fake.start().await;
            assert!(client.try_wait().unwrap().is_none());
            shutdown(&client).await;
            // Repeated shutdown uses the already reaped child.
            shutdown(&client).await;
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_startup_timeout() {
    let mut fake = Fake::new("hold_initialize");
    let timeout = Duration::from_millis(300);
    fake.config.startup_timeout = timeout;
    let result = tokio::time::timeout(
        TEST_DEADLINE,
        LspClient::start(fake.config.clone(), fake.root.path()),
    )
    .await
    .unwrap();
    let Err(LspError::StartupFailed {
        command,
        source,
        diagnostics,
    }) = result
    else {
        panic!("expected startup timeout details");
    };
    assert_eq!(command, fake.config.command);
    assert!(matches!(
        source.as_ref(),
        LspError::Timeout { method, timeout: actual }
            if method == "initialize" && *actual == timeout
    ));
    assert!(
        diagnostics
            .stderr_tail
            .contains("still loading the workspace")
    );
    assert!(diagnostics.exit_status.is_some());
}

#[tokio::test]
async fn lsp_rpc_startup_failure_keeps_rpc_error_and_stderr() {
    let fake = Fake::new("fail_initialize");
    let result = tokio::time::timeout(
        TEST_DEADLINE,
        LspClient::start(fake.config.clone(), fake.root.path()),
    )
    .await
    .unwrap();
    let Err(LspError::StartupFailed {
        command,
        source,
        diagnostics,
    }) = result
    else {
        panic!("expected a structured startup error");
    };
    assert_eq!(command, fake.config.command);
    assert!(matches!(
        source.as_ref(),
        LspError::Rpc { code: -32000, message, .. } if message == "invalid server settings"
    ));
    assert!(
        diagnostics
            .stderr_tail
            .contains("could not load the workspace configuration")
    );
}

#[tokio::test]
async fn lsp_rpc_startup_exit_keeps_only_bounded_stderr_tail() {
    let fake = Fake::new("crash_initialize");
    let result = tokio::time::timeout(
        TEST_DEADLINE,
        LspClient::start(fake.config.clone(), fake.root.path()),
    )
    .await
    .unwrap();
    let Err(error) = result else {
        panic!("expected child to exit during startup");
    };
    assert!(matches!(
        &error,
        LspError::ProcessExited { command, .. } if command == &fake.config.command
    ));
    let diagnostics = error.process_diagnostics().unwrap();
    assert_eq!(
        diagnostics.exit_status.and_then(|status| status.code()),
        Some(43)
    );
    assert!(diagnostics.stderr_tail.len() <= 4 * 1024);
    assert!(diagnostics.stderr_tail.lines().count() <= 32);
    assert!(
        diagnostics
            .stderr_tail
            .contains("outdated startup diagnostic 95")
    );
    assert!(
        !diagnostics
            .stderr_tail
            .contains("outdated startup diagnostic 0")
    );
    assert!(
        diagnostics
            .stderr_tail
            .ends_with("final startup diagnostic")
    );
    let display = error.to_string();
    assert!(display.contains("exit code 43"));
    assert!(display.contains("final startup diagnostic"));
}

#[tokio::test]
async fn lsp_rpc_shutdown_timeout_reaps_child() {
    let mut fake = Fake::new("hold_shutdown");
    let timeout = Duration::from_millis(300);
    fake.config.shutdown_timeout = timeout;
    let manager = fake.manager();
    let client = manager
        .client_for_file(&fake.path, &CancellationToken::new())
        .await
        .unwrap();
    let result = tokio::time::timeout(TEST_DEADLINE, manager.shutdown_all())
        .await
        .unwrap();
    let Err(LspError::RequestTimedOut {
        method,
        timeout: actual,
        diagnostics,
        ..
    }) = result
    else {
        panic!("expected a shutdown timeout, got {result:?}");
    };
    assert_eq!(method, "shutdown");
    assert_eq!(actual, timeout);
    assert!(
        diagnostics
            .stderr_tail
            .contains("still waiting for background tasks")
    );
    assert!(diagnostics.exit_status.is_some());
    assert_eq!(client.try_wait().unwrap(), diagnostics.exit_status);
    let stopped = manager.status("fake").await.unwrap().unwrap();
    assert_eq!(stopped.state, ServerState::Stopped);
    assert_eq!(stopped.process_diagnostics(), Some(diagnostics));
}

#[tokio::test]
async fn lsp_rpc_concurrent_requests() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("concurrent");
            let manager = fake.manager();
            let cancellation = CancellationToken::new();
            let first = manager.request(&fake.path, HOVER, fake.hover(1), &cancellation);
            let second = manager.request(&fake.path, HOVER, fake.hover(2), &cancellation);
            let (first, second) =
                tokio::time::timeout(TEST_DEADLINE, async { tokio::join!(first, second) })
                    .await
                    .unwrap();
            assert_eq!(first.unwrap()["contents"]["value"], "hover 1");
            assert_eq!(second.unwrap()["contents"]["value"], "hover 2");
            let client = manager
                .client_for_file(&fake.path, &cancellation)
                .await
                .unwrap();
            manager.shutdown_all().await.unwrap();
            assert!(
                client
                    .try_wait()
                    .unwrap()
                    .expect("child was not reaped")
                    .success()
            );
            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Stopped,
                    restart_count: 0,
                    last_error: None,
                    progress: Vec::new(),
                    retry_at: None,
                })
            );
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_cancel_returns_within_200ms() {
    LocalSet::new()
        .run_until(async {
            let fake = Fake::new("silent");
            let client = fake.start().await;
            let token = CancellationToken::new();
            let mut events = client.subscribe_notifications();
            let request = async {
                let result = client
                    .request_for_file(&fake.path, HOVER, fake.hover(0), &token)
                    .await;
                (result, Instant::now())
            };
            let cancel = async {
                notification(&mut events, "fake/requestReceived").await;
                let start = Instant::now();
                token.cancel();
                start
            };
            let ((result, returned), cancelled) =
                tokio::time::timeout(TEST_DEADLINE, async { tokio::join!(request, cancel) })
                    .await
                    .unwrap();
            assert!(matches!(result, Err(LspError::Cancelled)));
            assert!(returned.saturating_duration_since(cancelled) < PROMPT);
            shutdown(&client).await;
        })
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn lsp_rpc_restart_after_kill() {
    LocalSet::new()
        .run_until(async {
            let mut fake = Fake::new("restart");
            fake.config.max_restarts = 1;
            let log = fake.log_starts();
            let manager = fake.manager();
            let token = CancellationToken::new();
            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Stopped,
                    restart_count: 0,
                    last_error: None,
                    progress: Vec::new(),
                    retry_at: None,
                })
            );
            assert!(!log.exists());
            let first = manager.client_for_file(&fake.path, &token).await.unwrap();
            let first_pid = first.pid().unwrap();
            crash_request(&manager, &fake, &first, &token).await;

            let restarted = manager
                .request(&fake.path, HOVER, fake.hover(0), &token)
                .await
                .unwrap();
            assert_eq!(restarted["contents"]["value"], "hover 0");
            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Running,
                    restart_count: 1,
                    last_error: None,
                    progress: Vec::new(),
                    retry_at: None,
                })
            );
            let second = manager.client_for_file(&fake.path, &token).await.unwrap();
            let second_pid = second.pid().unwrap();
            assert_ne!(first_pid, second_pid);
            crash_request(&manager, &fake, &second, &token).await;

            let failed = manager.status("fake").await.unwrap().unwrap();
            assert_eq!(failed.state, ServerState::Failed);
            assert_eq!(failed.restart_count, 1);
            let failure = failed.last_error.unwrap();
            assert!(matches!(
                &failure,
                LspError::ServerFailed { attempts: 1, .. }
            ));
            assert!(
                failure
                    .to_string()
                    .contains("One automatic restart was attempted.")
            );
            for _ in 0..2 {
                let result = tokio::time::timeout(
                    PROMPT,
                    manager.request(&fake.path, HOVER, fake.hover(0), &token),
                )
                .await
                .unwrap();
                assert!(matches!(result, Err(LspError::ServerFailed { .. })));
            }
            assert_eq!(
                std::fs::read_to_string(log).unwrap(),
                format!("{first_pid}\n{second_pid}\n")
            );
            manager.shutdown_all().await.unwrap();
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_runtime_exit_is_visible_without_claiming_a_restart() {
    let mut fake = Fake::new("crash_on_hover");
    fake.config.max_restarts = 0;
    let log = fake.log_starts();
    let manager = fake.manager();
    let token = CancellationToken::new();
    let error = tokio::time::timeout(
        TEST_DEADLINE,
        manager.request(&fake.path, HOVER, fake.hover(0), &token),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(matches!(&error, LspError::ProcessExited { .. }));
    let process = error.process_diagnostics().unwrap();
    assert_eq!(
        process.exit_status.and_then(|status| status.code()),
        Some(47)
    );
    assert!(
        process
            .stderr_tail
            .contains("runtime diagnostic immediately before exiting")
    );

    let failed = manager.status("fake").await.unwrap().unwrap();
    assert_eq!(failed.state, ServerState::Failed);
    assert_eq!(failed.restart_count, 0);
    assert_eq!(failed.process_diagnostics(), Some(process));
    let failure = failed.last_error.unwrap();
    assert!(matches!(
        &failure,
        LspError::ServerFailed { attempts: 0, last_error, .. } if **last_error == error
    ));
    let display = failure.to_string();
    assert!(display.contains("No automatic restart was attempted."));
    assert!(display.contains("exit code 47"));

    let retry = manager
        .request(&fake.path, HOVER, fake.hover(0), &token)
        .await
        .unwrap_err();
    assert_eq!(retry, failure);
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn disabled_server_does_not_spawn_through_client_or_manager() {
    let mut fake = Fake::new("handshake");
    let enabled = fake.config.clone();
    fake.config.disabled = true;
    let log = fake.log_starts();

    let direct = LspClient::start(fake.config.clone(), fake.root.path()).await;
    assert!(matches!(
        direct,
        Err(LspError::ServerDisabled { command }) if command == fake.config.command
    ));
    let config = LspConfig {
        servers: [
            ("disabled".into(), fake.config.clone()),
            ("enabled".into(), enabled),
        ]
        .into_iter()
        .collect(),
    };
    let manager = LspServerManager::new(config, fake.root.path());
    let client = manager
        .client_for_file(&fake.path, &CancellationToken::new())
        .await
        .unwrap();
    assert!(client.pid().is_some());
    assert_eq!(
        manager.status("enabled").await.unwrap().unwrap().state,
        ServerState::Running
    );
    assert_eq!(
        manager.status("disabled").await.unwrap().unwrap().state,
        ServerState::Stopped
    );
    assert!(!log.exists(), "the disabled server was started");
    manager.shutdown_all().await.unwrap();
}

#[cfg(unix)]
async fn crash_request(
    manager: &LspServerManager,
    fake: &Fake,
    client: &LspClient,
    token: &CancellationToken,
) {
    let mut events = client.subscribe_notifications();
    let waiting = manager.request(&fake.path, HOVER, fake.hover(99), token);
    let crash = async {
        notification(&mut events, "fake/requestReceived").await;
        kill(client).await;
    };
    let (result, ()) = tokio::time::timeout(TEST_DEADLINE, async { tokio::join!(waiting, crash) })
        .await
        .unwrap();
    assert!(matches!(result, Err(LspError::ProcessExited { .. })));
    assert_killed_and_reaped(client).await;
}

#[tokio::test]
async fn lsp_rpc_missing_server_is_structured() {
    LocalSet::new()
        .run_until(async {
            let mut fake = Fake::new("handshake");
            fake.config.command = fake
                .root
                .path()
                .join("absent-server")
                .to_str()
                .unwrap()
                .to_owned();
            let manager = fake.manager();
            let result = manager
                .request(&fake.path, HOVER, fake.hover(0), &CancellationToken::new())
                .await;
            assert!(matches!(
                result,
                Err(LspError::ServerNotFound { command }) if command == fake.config.command
            ));
            let failure = manager.status("fake").await.unwrap().unwrap();
            assert_eq!(failure.state, ServerState::Failed);
            assert_eq!(failure.restart_count, 0);
            assert_eq!(
                failure.last_error,
                Some(LspError::ServerNotFound {
                    command: fake.config.command.clone()
                })
            );
            assert!(failure.progress.is_empty());
            assert!(failure.retry_at.is_some());
        })
        .await;
}
