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
        config.args = ["--exact", "fake_lsp_server_entry"]
            .map(str::to_owned)
            .to_vec();
        config
            .env
            .insert("KIANA_FAKE_LSP_SCENARIO".to_owned(), scenario.to_owned());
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
            assert_eq!(
                client
                    .request_for_file(&fake.path, HOVER, fake.hover(2), &cancellation)
                    .await
                    .unwrap()["contents"]["value"],
                "hover 2"
            );
            shutdown(&client).await;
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
                assert!(matches!(
                    result,
                    Err(LspError::ProcessExited { command, .. }) if command == fake.config.command
                ));
            }
            assert_killed_and_reaped(&client).await;
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_timeout() {
    LocalSet::new().run_until(async {
        let mut fake = Fake::new("silent");
        let timeout = Duration::from_millis(100);
        fake.config.request_timeout = timeout;
        let client = fake.start().await;
        let mut events = client.subscribe_notifications();
        client.open_document(&fake.path, &CancellationToken::new()).await.unwrap();
        let start = Instant::now();
        let result = tokio::time::timeout(
            TEST_DEADLINE,
            client.request_for_file(&fake.path, HOVER, fake.hover(0), &CancellationToken::new()),
        ).await.unwrap();
        assert!(matches!(
            result,
            Err(LspError::Timeout { method, timeout: actual }) if method == HOVER && actual == timeout
        ));
        assert!(start.elapsed() >= timeout);
        let requested = notification(&mut events, "fake/requestReceived").await;
        let cancelled = notification(&mut events, "fake/cancelReceived").await;
        assert_eq!(requested["id"], cancelled["id"]);
        shutdown(&client).await;
    }).await;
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
    LocalSet::new()
        .run_until(async {
            let mut fake = Fake::new("hold_initialize");
            let timeout = Duration::from_millis(100);
            fake.config.startup_timeout = timeout;
            let result = tokio::time::timeout(
                TEST_DEADLINE,
                LspClient::start(fake.config.clone(), fake.root.path()),
            )
            .await
            .unwrap();
            assert!(matches!(
                result,
                Err(LspError::Timeout { method, timeout: actual })
                    if method == "initialize" && actual == timeout
            ));
        })
        .await;
}

#[tokio::test]
async fn lsp_rpc_shutdown_timeout_reaps_child() {
    LocalSet::new().run_until(async {
        let mut fake = Fake::new("hold_shutdown");
        let timeout = Duration::from_millis(100);
        fake.config.shutdown_timeout = timeout;
        let client = fake.start().await;
        let result = tokio::time::timeout(TEST_DEADLINE, client.shutdown()).await.unwrap();
        assert!(matches!(
            result,
            Err(LspError::Timeout { method, timeout: actual }) if method == "shutdown" && actual == timeout
        ));
        assert!(client.try_wait().unwrap().is_some());
    }).await;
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
            let log = fake.root.path().join("starts");
            fake.config.env.insert(
                "KIANA_FAKE_LSP_STARTS".to_owned(),
                log.to_str().unwrap().to_owned(),
            );
            let manager = fake.manager();
            let token = CancellationToken::new();
            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Stopped,
                    restart_count: 0,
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
                })
            );
            let second = manager.client_for_file(&fake.path, &token).await.unwrap();
            let second_pid = second.pid().unwrap();
            assert_ne!(first_pid, second_pid);
            crash_request(&manager, &fake, &second, &token).await;

            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Failed,
                    restart_count: 1,
                })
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
            assert_eq!(
                manager.status("fake").await.unwrap(),
                Some(ServerStatus {
                    state: ServerState::Failed,
                    restart_count: 0,
                })
            );
        })
        .await;
}
