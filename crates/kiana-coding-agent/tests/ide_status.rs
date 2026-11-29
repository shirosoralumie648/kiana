use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use kiana_coding_agent::ide::protocol::NotificationSink;
use kiana_coding_agent::ide::{DiscoveredIde, IdeConnector, IdeError, IdeRuntime, IdeTransport};
use kiana_session::integrations::ide::{IdeDiscoveryStatus, IdeIntegration};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct FakeIde;

#[async_trait]
impl IdeConnector for FakeIde {
    async fn connect(
        &self,
        _ide: &DiscoveredIde,
        _notifications: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError> {
        Ok(Arc::new(Self))
    }
}

#[async_trait]
impl IdeTransport for FakeIde {
    async fn request(&self, method: &str, _params: Value, _: Duration) -> Result<Value, IdeError> {
        assert_eq!(method, "initialize");
        Ok(json!({"protocolVersion": "2025-03-26"}))
    }

    async fn notify(&self, method: &str, _params: Value) -> Result<(), IdeError> {
        assert_eq!(method, "notifications/initialized");
        Ok(())
    }
}

fn fixture() -> (TempDir, IdeRuntime) {
    let dir = tempfile::tempdir().unwrap();
    let runtime = IdeRuntime::with_connector(
        dir.path(),
        "/project",
        Default::default(),
        Arc::new(FakeIde),
    );
    (dir, runtime)
}

fn write_lock(dir: &Path, port: u16, name: &str, pid: u32, transport: &str, workspace: &str) {
    let lock = json!({
        "ideName": name, "workspacePath": workspace, "pid": pid,
        "transport": transport, "authToken": "private",
    });
    fs::write(
        dir.join(format!("{port}.lock")),
        kiana_json::stringify(&lock),
    )
    .unwrap();
}

#[tokio::test]
async fn status_without_ide() {
    let (_dir, runtime) = fixture();
    let status = runtime.status().await;
    assert!(!status.connected);
    assert!(status.ide.is_none());
    assert!(status.discovered.is_empty());
}

#[tokio::test]
async fn status_lists_lockfiles_sorted() {
    let (dir, runtime) = fixture();
    let pid = std::process::id();
    write_lock(dir.path(), 10002, "VS Code", pid, "http", "/project");
    write_lock(dir.path(), 10001, "Cursor", pid, "http", "/project");
    write_lock(dir.path(), 10003, "Other", pid, "http", "/other");
    for (index, port) in [10002, 10001, 10003].into_iter().enumerate() {
        File::options()
            .write(true)
            .open(dir.path().join(format!("{port}.lock")))
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100 + index as u64)),
            )
            .unwrap();
    }
    let status = runtime.status().await;
    let entries: Vec<_> = status
        .discovered
        .iter()
        .map(|entry| (entry.port, entry.status))
        .collect();
    assert_eq!(
        entries,
        [
            (10003, IdeDiscoveryStatus::UnmatchedWorkspace),
            (10001, IdeDiscoveryStatus::Available),
            (10002, IdeDiscoveryStatus::Available),
        ]
    );
    assert_eq!(status.discovered[1].workspace_folders, ["/project"]);
}

#[cfg(unix)]
#[tokio::test]
async fn status_marks_stale_without_deleting_it() {
    let (dir, runtime) = fixture();
    write_lock(dir.path(), 10001, "VS Code", u32::MAX, "http", "/project");
    assert_eq!(
        runtime.status().await.discovered[0].status,
        IdeDiscoveryStatus::Stale
    );
    assert!(dir.path().join("10001.lock").is_file());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn status_connected_fields() {
    let (dir, runtime) = fixture();
    write_lock(
        dir.path(),
        10001,
        "VS Code",
        std::process::id(),
        "http",
        "/project",
    );
    let info = runtime.connect(&CancellationToken::new()).await.unwrap();
    let status = runtime.status().await;
    assert!(status.connected);
    assert_eq!(status.ide.unwrap(), info);
    assert_eq!(info.ide_name, "VS Code");
    assert_eq!(info.port, 10001);
    assert_eq!(info.transport, "http");
    assert_eq!(info.protocol_version, "2025-03-26");
    assert_eq!(info.workspace, "/project");
    assert!(info.connected_at_ms > 0);
    assert_eq!(info.last_context_update_ms, None);
    assert_eq!(info.last_error, None);
}

#[tokio::test]
async fn status_json_is_stable() {
    let dir = tempfile::tempdir().unwrap();
    let settings = kiana_config::settings::IdeSettings {
        auto_connect: false,
        ..Default::default()
    };
    let runtime = IdeRuntime::new(dir.path(), "/project", settings);
    fs::write(
        dir.path().join("10001.lock"),
        r#"{"workspacePath":"/project","authToken":"private"}"#,
    )
    .unwrap();
    let status = runtime.status().await;
    let mut value = serde_json::to_value(status).unwrap();
    // 测试使用固定路径，避免临时目录名进入黄金值。
    value["discovered"][0]["lockPath"] = json!("/ide/10001.lock");
    let value = kiana_json::sort_js_keys(&value);
    let expected = concat!(
        r#"{"connected":false,"autoConnect":false,"ide":null,"discovered":["#,
        r#"{"ideName":"Unknown IDE","port":10001,"transport":"http","workspaceFolders":["/project"],"#,
        r#""lockPath":"/ide/10001.lock","status":"no_pid"}]}"#,
    );
    for _ in 0..100 {
        assert_eq!(kiana_json::stringify(&value), expected);
    }
}

#[tokio::test]
async fn status_ws_lockfile_reported() {
    let (dir, runtime) = fixture();
    write_lock(
        dir.path(),
        10001,
        "VS Code",
        std::process::id(),
        "ws",
        "/project",
    );
    let entry = runtime.status().await.discovered.pop().unwrap();
    assert_eq!(entry.status, IdeDiscoveryStatus::UnsupportedTransport);
    assert_eq!(entry.status.as_display_str(), "transport: ws (unsupported)");
}

#[tokio::test]
async fn status_legacy_lockfile_is_preserved() {
    let (dir, runtime) = fixture();
    let path = dir.path().join("10001.lock");
    fs::write(&path, "/project\n/another project\n").unwrap();
    let entry = runtime.status().await.discovered.pop().unwrap();
    assert_eq!(entry.status, IdeDiscoveryStatus::NoPid);
    assert_eq!(entry.workspace_folders, ["/project", "/another project"]);
    assert_eq!(
        runtime
            .connect(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string(),
        "No IDE lockfile found",
    );
    assert!(path.exists());
}
