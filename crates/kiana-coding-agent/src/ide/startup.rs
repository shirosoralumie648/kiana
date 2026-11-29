//! IDE 启动接线：发现 lockfile → 建立 MCP Streamable HTTP 连接 → initialize。
//!
//! [`crate::ide::lockfile`] 只做发现/清理，[`crate::ide::protocol`] 只做协议；
//! 本模块把两者接成应用启动时可以调用的一次动作：
//!
//! ```no_run
//! # async fn run(cwd: &std::path::Path) -> Result<(), kiana_coding_agent::ide::IdeError> {
//! # let context = kiana_coding_agent::ide::IdeContext::default();
//! if let Some(connection) = kiana_coding_agent::ide::connect_for_workspace(cwd).await? {
//!     connection.client.send_context_update(&context).await?;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! 失败语义：没有 IDE 是 `Ok(None)`；找到但连不上/initialize 失败是 `Err`，调用方
//! 应记录后继续（IDE 是增强能力，不是会话启动依赖）。`transport: "ws"` 目前未实现，
//! 明确返回 `Err` 而不是静默连 HTTP。

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kiana_config::settings::IdeSettings;
use serde_json::Value;

use super::lockfile::{cleanup_stale_locks, discover_ides};
use super::protocol::{DiffBroker, IdeError};
pub use super::runtime::IdeConnection;
use super::runtime::{HttpIdeConnector, IdeRuntime, establish_connection};

static DIFF_BROKER: OnceLock<Arc<DiffBroker>> = OnceLock::new();
static RUNTIME: OnceLock<Arc<IdeRuntime>> = OnceLock::new();

fn diff_broker() -> &'static Arc<DiffBroker> {
    DIFF_BROKER.get_or_init(Arc::default)
}

/// 旧启动接线与差异通知处理器共用的 broker。
pub fn global_diff_broker() -> &'static DiffBroker {
    diff_broker()
}

/// 进程级运行时；会话可以在启动连接之前获取句柄。
pub fn global_ide_runtime(cwd: &Path) -> Arc<IdeRuntime> {
    RUNTIME
        .get_or_init(|| {
            Arc::new(
                IdeRuntime::new(agent_ide_dir(), cwd, IdeSettings::default())
                    .with_legacy_broker(diff_broker().clone()),
            )
        })
        .clone()
}

/// 兼容旧启动入口，将初始连接交给可变运行时。
pub fn install_connection(connection: Option<IdeConnection>) {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let runtime = global_ide_runtime(&cwd);
    if let Err(connection) = runtime.try_install(connection) {
        // 启动时通常没有其他调用；竞争时在生命周期锁下安装。
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move { runtime.install(connection).await });
        } else {
            let executor = tokio::runtime::Builder::new_current_thread().build();
            if let Ok(executor) = executor {
                executor.block_on(runtime.install(connection));
            }
        }
    }
}

/// 兼容旧的同步查询入口，返回当前连接的共享句柄。
pub fn global_connection() -> Option<IdeConnection> {
    RUNTIME.get()?.try_connection()
}

/// 将旧入口收到的通知交给当前连接。
pub fn route_ide_notification(method: &str, params: &Value) -> bool {
    match method {
        "selection_changed" | "ide/selection_changed" => global_connection()
            .is_some_and(|connection| connection.route_notification(method, params)),
        _ => global_diff_broker().route_notification(method, params),
    }
}

/// `~/.kiana/ide`（`KIANA_IDE_DIR` 可覆盖）。
pub fn agent_ide_dir() -> PathBuf {
    if let Ok(directory) = std::env::var("KIANA_IDE_DIR")
        && !directory.is_empty()
    {
        return PathBuf::from(directory);
    }
    kiana_core::config::get_agent_dir()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("ide")
}

/// 使用默认 agent 目录发现并连接 IDE。
pub async fn connect_for_workspace(
    cwd: impl AsRef<Path>,
) -> Result<Option<IdeConnection>, IdeError> {
    let cwd = cwd.as_ref();
    let _ = global_ide_runtime(cwd);
    connect_in(&agent_ide_dir(), cwd).await
}

/// 指定 lockfile 目录，建立供旧启动入口安装的连接。
pub async fn connect_in(ide_dir: &Path, cwd: &Path) -> Result<Option<IdeConnection>, IdeError> {
    cleanup_stale_locks(ide_dir, cwd);
    let Some(ide) = discover_ides(ide_dir, cwd).into_iter().next() else {
        return Ok(None);
    };
    establish_connection(
        &HttpIdeConnector,
        ide,
        cwd,
        Duration::from_secs(30),
        diff_broker().clone(),
    )
    .await
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide::protocol::DiffOutcome;

    #[tokio::test]
    async fn ide_diff_notifications_resolve_the_global_broker() {
        let accepted_id = "test-diff-accepted";
        let receiver = global_diff_broker().register(accepted_id);
        assert!(route_ide_notification(
            "ide/diffAccepted",
            &serde_json::json!({"id": accepted_id, "content": "final content"})
        ));
        assert_eq!(
            receiver.await.expect("outcome"),
            DiffOutcome::Accepted {
                content: "final content".to_string()
            }
        );

        let rejected_id = "test-diff-rejected";
        let receiver = global_diff_broker().register(rejected_id);
        assert!(route_ide_notification(
            "ide/diffRejected",
            &serde_json::json!({"id": rejected_id})
        ));
        assert_eq!(receiver.await.expect("outcome"), DiffOutcome::Rejected);

        // 未知 id / 无关通知不 panic、不消费任何等待者。
        assert!(!route_ide_notification(
            "ide/diffRejected",
            &serde_json::json!({"id": "no-such-diff"})
        ));
        assert!(!route_ide_notification(
            "other/notification",
            &serde_json::json!({})
        ));
    }

    #[tokio::test]
    async fn empty_directory_means_no_ide() {
        let temp = tempfile::tempdir().expect("tempdir");
        let connection = connect_in(temp.path(), Path::new("/repo"))
            .await
            .expect("no error");
        assert!(connection.is_none());
    }

    #[tokio::test]
    async fn dead_pid_lockfile_is_cleaned_instead_of_connected() {
        let temp = tempfile::tempdir().expect("tempdir");
        let lock = serde_json::json!({
            "workspacePath": "/repo",
            "port": 9,
            "pid": u32::MAX,
            "transport": "http",
        });
        std::fs::write(temp.path().join("9.lock"), kiana_json::stringify(&lock))
            .expect("write lock");
        let connection = connect_in(temp.path(), Path::new("/repo"))
            .await
            .expect("no error");
        assert!(connection.is_none());
        assert!(!temp.path().join("9.lock").exists());
    }
}
