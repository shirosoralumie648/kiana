use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use kiana_coding_agent::ide::protocol::NotificationSink;
use kiana_coding_agent::ide::{DiscoveredIde, IdeConnector, IdeError, IdeRuntime, IdeTransport};
use kiana_config::settings::{IdeContextSharingSettings, IdeSettings};
use kiana_session::integrations::ide::{IdeIntegration, IdeIntegrationError};
use kiana_tools::diff_presenter::{DiffPresentOutcome, DiffPresentRequest, DiffPresenter};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeIde {
    connects: AtomicUsize,
    running_initialize: AtomicUsize,
    requests: AtomicUsize,
    hang: bool,
    fail_context: AtomicBool,
    events: Mutex<Vec<(String, u16)>>,
    notifications: Mutex<Vec<NotificationSink>>,
    contexts: Mutex<Vec<Value>>,
    diffs: Mutex<Vec<Value>>,
    diff_started: tokio::sync::Notify,
}

struct Connector(Arc<FakeIde>);

#[async_trait]
impl IdeConnector for Connector {
    async fn connect(
        &self,
        ide: &DiscoveredIde,
        notifications: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError> {
        self.0.connects.fetch_add(1, SeqCst);
        self.0
            .events
            .lock()
            .unwrap()
            .push(("open".into(), ide.port));
        self.0.notifications.lock().unwrap().push(notifications);
        Ok(Arc::new(Transport {
            fake: self.0.clone(),
            port: ide.port,
        }))
    }
}

struct Transport {
    fake: Arc<FakeIde>,
    port: u16,
}

#[async_trait]
impl IdeTransport for Transport {
    async fn request(&self, method: &str, params: Value, _: Duration) -> Result<Value, IdeError> {
        self.fake.requests.fetch_add(1, SeqCst);
        match method {
            "initialize" => {
                let running = &self.fake.running_initialize;
                running.fetch_add(1, SeqCst);
                struct Running<'a>(&'a AtomicUsize);
                impl Drop for Running<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, SeqCst);
                    }
                }
                let _running = Running(running);
                if self.fake.hang {
                    std::future::pending::<()>().await;
                }
                tokio::task::yield_now().await;
                Ok(json!({"protocolVersion": "2024-11-05"}))
            }
            "ide/openDiff" => {
                self.fake.diffs.lock().unwrap().push(params);
                self.fake.diff_started.notify_one();
                Ok(json!({"pending": true}))
            }
            _ => panic!("unexpected request: {method}"),
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), IdeError> {
        if method == "ide/contextUpdate" {
            self.fake.contexts.lock().unwrap().push(params);
            if self.fake.fail_context.load(SeqCst) {
                return Err(IdeError::Transport("IDE exited".into()));
            }
        }
        Ok(())
    }

    fn close(&self) {
        self.fake
            .events
            .lock()
            .unwrap()
            .push(("close".into(), self.port));
    }
}

fn fixture(settings: IdeSettings, fake: Arc<FakeIde>) -> (TempDir, IdeRuntime) {
    let dir = tempfile::tempdir().unwrap();
    let runtime =
        IdeRuntime::with_connector(dir.path(), "/project", settings, Arc::new(Connector(fake)));
    (dir, runtime)
}

fn write_lock(dir: &Path, port: u16, pid: u32, transport: &str) {
    let lock = json!({"workspacePath": "/project", "pid": pid, "transport": transport});
    std::fs::write(
        dir.join(format!("{port}.lock")),
        kiana_json::stringify(&lock),
    )
    .unwrap();
}

fn live_lock(dir: &Path, port: u16) {
    write_lock(dir, port, std::process::id(), "http");
}

#[tokio::test]
async fn connect_with_empty_directory() {
    let fake = Arc::new(FakeIde::default());
    let (_dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    assert_eq!(
        runtime.connect(&CancellationToken::new()).await,
        Err(IdeIntegrationError::NoLockfile),
    );
    assert!(!runtime.status().await.connected);
    assert_eq!(fake.connects.load(SeqCst), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn connect_cleans_dead_lock_before_http_and_preserves_symlinks() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    let outside = tempfile::tempdir().unwrap();
    write_lock(dir.path(), 10001, u32::MAX, "http");
    write_lock(outside.path(), 10003, u32::MAX, "http");
    let original = outside.path().join("10003.lock");
    let link = dir.path().join("10002.lock");
    std::os::unix::fs::symlink(&original, &link).unwrap();

    assert_eq!(
        runtime.connect(&CancellationToken::new()).await,
        Err(IdeIntegrationError::NoLockfile),
    );
    assert!(!dir.path().join("10001.lock").exists());
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert!(original.is_file());
    assert_eq!(fake.requests.load(SeqCst), 0);
}

#[tokio::test]
async fn connect_rejects_websocket() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    write_lock(dir.path(), 10001, std::process::id(), "ws");
    assert_eq!(
        runtime.connect(&CancellationToken::new()).await,
        Err(IdeIntegrationError::Transport(
            "WebSocket transport, which is not implemented; use HTTP transport or no IDE".into(),
        )),
    );
    assert!(!runtime.status().await.connected);
    assert_eq!(fake.connects.load(SeqCst), 0);
}

#[tokio::test]
async fn connect_initialization_timeout_drops_inflight_work() {
    let fake = Arc::new(FakeIde {
        hang: true,
        ..FakeIde::default()
    });
    let settings = IdeSettings {
        initialize_timeout_ms: 200,
        ..IdeSettings::default()
    };
    let (dir, runtime) = fixture(settings, fake.clone());
    live_lock(dir.path(), 10001);
    let start = Instant::now();

    let cancel = CancellationToken::new();
    let (first, second) = tokio::join!(runtime.connect(&cancel), runtime.connect(&cancel));
    assert_eq!(
        first,
        Err(IdeIntegrationError::TimedOut { timeout_ms: 200 })
    );
    assert_eq!(first, second);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!runtime.status().await.connected);
    assert_eq!(fake.running_initialize.load(SeqCst), 0);
    assert_eq!(
        *fake.events.lock().unwrap(),
        [("open".into(), 10001), ("close".into(), 10001)]
    );
}

#[tokio::test]
async fn disconnect_is_idempotent() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10001);
    runtime.connect(&CancellationToken::new()).await.unwrap();
    assert_eq!(runtime.disconnect().await, Ok(true));
    assert_eq!(runtime.disconnect().await, Ok(false));
    assert!(!runtime.status().await.connected);
    assert_eq!(
        *fake.events.lock().unwrap(),
        [("open".into(), 10001), ("close".into(), 10001)]
    );
}

#[tokio::test]
async fn reconnect_closes_old_transport_before_opening_new_one() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    let cancel = CancellationToken::new();
    live_lock(dir.path(), 10001);
    let first = runtime.connect(&cancel).await.unwrap();
    std::fs::remove_file(dir.path().join("10001.lock")).unwrap();
    live_lock(dir.path(), 10002);
    let second = runtime.reconnect(&cancel).await.unwrap();
    assert!(second.connected_at_ms > first.connected_at_ms);
    assert_eq!(second.port, 10002);
    assert!(runtime.disconnect().await.unwrap());
    assert_eq!(
        *fake.events.lock().unwrap(),
        [
            ("open".into(), 10001),
            ("close".into(), 10001),
            ("open".into(), 10002),
            ("close".into(), 10002)
        ],
    );
}

#[tokio::test]
async fn concurrent_connect_invokes_connector_once() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10001);
    let cancel = CancellationToken::new();
    let (first, second) = tokio::join!(runtime.connect(&cancel), runtime.connect(&cancel));
    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(fake.connects.load(SeqCst), 1);
}

#[tokio::test]
async fn env_disables_auto_connect_but_allows_manual_connect() {
    const CHILD: &str = "KIANA_IDE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("env_disables_auto_connect_but_allows_manual_connect"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("KIANA_IDE", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10001);
    let cancel = CancellationToken::new();
    assert_eq!(runtime.auto_connect(&cancel).await, Ok(None));
    assert!(!runtime.status().await.auto_connect);
    assert_eq!(fake.connects.load(SeqCst), 0);
    assert!(runtime.connect(&cancel).await.is_ok());
    assert_eq!(fake.connects.load(SeqCst), 1);
}

#[tokio::test]
async fn context_uses_path_only_lru_and_keeps_current_file_on_null_selection() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10001);
    let cancel = CancellationToken::new();
    assert_eq!(
        runtime.send_turn_context_update(true, &cancel).await,
        Ok(false)
    );
    runtime.connect(&cancel).await.unwrap();
    let notify = fake.notifications.lock().unwrap()[0].clone();
    for i in 0..15 {
        let method = if i % 2 == 0 {
            "ide/selection_changed"
        } else {
            "selection_changed"
        };
        notify(
            method,
            &json!({
                "filePath": format!("/project/f{i}.rs"),
                "selection": {"start": {"line": 2, "character": 1}, "end": {"line": 2, "character": 5}},
            }),
        );
    }
    assert_eq!(
        runtime.send_turn_context_update(true, &cancel).await,
        Ok(true)
    );
    notify("selection_changed", &json!({"selection": null}));
    assert_eq!(
        runtime.send_turn_context_update(true, &cancel).await,
        Ok(true)
    );

    {
        let contexts = fake.contexts.lock().unwrap();
        assert_eq!(contexts.len(), 2);
        assert_eq!(
            contexts[0]["openFiles"],
            Value::Array(
                (5..15)
                    .rev()
                    .map(|i| json!({"path": format!("/project/f{i}.rs")}))
                    .collect()
            ),
        );
        assert_eq!(contexts[0]["truncated"], true);
        assert_eq!(contexts[0]["selection"]["start"]["line"], 2);
        assert!(contexts[1].get("selection").is_none());
        assert_eq!(contexts[1]["currentFile"], "/project/f14.rs");
    }
    assert!(
        runtime
            .status()
            .await
            .ide
            .unwrap()
            .last_context_update_ms
            .is_some()
    );
}

#[tokio::test]
async fn context_disabled_and_transport_failure() {
    let fake = Arc::new(FakeIde::default());
    let settings = IdeSettings {
        context_sharing: IdeContextSharingSettings { enabled: false },
        ..IdeSettings::default()
    };
    let (dir, disabled) = fixture(settings, fake.clone());
    live_lock(dir.path(), 10001);
    let cancel = CancellationToken::new();
    disabled.connect(&cancel).await.unwrap();
    assert_eq!(
        disabled.send_turn_context_update(true, &cancel).await,
        Ok(false)
    );
    assert!(fake.contexts.lock().unwrap().is_empty());

    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10002);
    runtime.connect(&cancel).await.unwrap();
    fake.fail_context.store(true, SeqCst);
    assert!(matches!(
        runtime.send_turn_context_update(true, &cancel).await,
        Err(IdeIntegrationError::Transport(_))
    ));
    let info = runtime.status().await.ide.unwrap();
    assert!(info.last_context_update_ms.is_none());
    assert!(info.last_error.unwrap().contains("IDE exited"));
}

#[tokio::test]
async fn pending_diff_notifications_are_scoped_to_the_active_connection() {
    let fake = Arc::new(FakeIde::default());
    let (dir, runtime) = fixture(IdeSettings::default(), fake.clone());
    live_lock(dir.path(), 10001);
    let cancel = CancellationToken::new();
    runtime.connect(&cancel).await.unwrap();
    runtime.reconnect(&cancel).await.unwrap();
    let (old_notify, active_notify) = {
        let sinks = fake.notifications.lock().unwrap();
        (sinks[0].clone(), sinks[1].clone())
    };
    old_notify("selection_changed", &json!({"filePath": "/stale"}));
    assert!(runtime.selection_state().await.open_files.is_empty());

    let mut request = DiffPresentRequest {
        path: "/project/file".into(),
        old_content: "old".into(),
        new_content: "new".into(),
        read_only: true,
    };
    assert_eq!(
        runtime.present(request.clone(), &cancel).await,
        DiffPresentOutcome::Unavailable {
            fallback_reason: "unavailable"
        },
    );
    assert!(fake.diffs.lock().unwrap().is_empty());

    request.read_only = false;
    let (result, ()) = tokio::join!(runtime.present(request, &cancel), async {
        fake.diff_started.notified().await;
        let diff = fake.diffs.lock().unwrap()[0].clone();
        assert_eq!(diff["newContent"], "new");
        old_notify("ide/diffRejected", &json!({"id": diff["id"]}));
        active_notify(
            "ide/diffAccepted",
            &json!({"id": diff["id"], "content": "final"}),
        );
    },);
    assert_eq!(
        result,
        DiffPresentOutcome::Accepted {
            content: "final".into()
        }
    );
}
