//! 访问共享状态中的连接、资源、凭据与日志。
//! 维护本地监听器、后台任务和连接就绪信号。

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::FutureExt;
use kiana_core::config::get_agent_dir;
use kiana_ext_api::LocalBoxFuture;
use tokio::sync::watch;

use crate::builtins::mcp::config::McpExposure;
use crate::builtins::mcp::oauth::McpOAuthCredentialStore;
use crate::builtins::mcp::resources::McpResourceServer;
use crate::builtins::mcp::runtime::{McpServerConnection, McpServerLog};
#[cfg(feature = "tui")]
use crate::builtins::mcp::ui::McpMenuSubscribeFn;

#[cfg(feature = "tui")]
use super::Listener;
use super::server_section::exposure_of;
use super::{LocalOnly, McpServer, SharedLocal, SharedState, State, lock};

/// 下一个 ready 标识（用于检测等待期间 ready 被替换）。
static NEXT_READY_ID: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// 状态访问小工具
// ---------------------------------------------------------------------------

/// 找服务器（克隆，避免持锁）。
pub(super) fn find_server(state: &SharedState, name: &str) -> Option<McpServer> {
    lock(state)
        .servers
        .iter()
        .find(|server| server.entry.name == name)
        .cloned()
}

/// Cancel the current MCP session and take ownership of its connections for closing.
pub(super) fn take_session_connections(state: &SharedState) -> Vec<Arc<McpServerConnection>> {
    let mut guard = lock(state);
    guard.session.cancel();
    guard.tokens_at_sign_in.clear();
    std::mem::take(&mut guard.servers)
        .into_iter()
        .filter_map(|server| server.connection)
        .collect()
}

/// 启用、带资源且 exposure 不是 hidden 的服务器：(来自**实时** `server.entry` 的 exposure, 连接)。
///
/// TS 的 `serversWithResources().map(s => exposureOf(s.entry))` 读的是服务器记录的 entry，
/// 它会被 `saveConfig` 更新；`McpServerConnection.entry` 只是建连接时的快照，不能用来算 exposure。
pub(super) fn servers_with_resources(
    state: &SharedState,
) -> Vec<(McpExposure, Arc<McpServerConnection>)> {
    lock(state)
        .servers
        .iter()
        .filter(|server| {
            server
                .connection
                .as_ref()
                .is_some_and(|connection| connection.has_resources())
                && server.is_available()
                && exposure_of(&server.entry) != McpExposure::Hidden
        })
        .filter_map(|server| {
            server
                .connection
                .clone()
                .map(|connection| (exposure_of(&server.entry), connection))
        })
        .collect()
}

/// 资源工具能触达的服务器（调用时求值）。
pub(super) fn resource_servers(state: &SharedState) -> Vec<Arc<dyn McpResourceServer>> {
    servers_with_resources(state)
        .into_iter()
        .map(|(_, connection)| connection as Arc<dyn McpResourceServer>)
        .collect()
}

/// 惰性创建凭据存储。
pub(super) fn credentials_for(state: &SharedState) -> Arc<McpOAuthCredentialStore> {
    lock(state)
        .credentials
        .get_or_insert_with(|| Arc::new(McpOAuthCredentialStore::new(None, None)))
        .clone()
}

/// 服务器日志文件路径（`options.logPath ?? join(getAgentDir(), "mcp.log")`）。
pub(super) fn server_log_path(state: &State) -> PathBuf {
    state
        .log_path
        .clone()
        .unwrap_or_else(|| get_agent_dir().join("mcp.log"))
}

/// 惰性创建本扩展唯一的日志实例（TS 的 `getServerLog`：`serverLog ??= new McpServerLog(...)`）。
///
/// `McpServerLog` 按实例缓存文件大小；每个连接各自 `new` 会让轮转阈值失准，所以这里缓存，
/// 连接拿到的是共享同一大小缓存的克隆。
pub(super) fn server_log_for(state: &SharedState) -> Arc<McpServerLog> {
    let mut guard = lock(state);
    if let Some(log) = &guard.server_log {
        return Arc::clone(log);
    }
    let log = Arc::new(McpServerLog::new(server_log_path(&guard)));
    guard.server_log = Some(Arc::clone(&log));
    log
}

/// `emitChange()`：按插入顺序调用监听器。
///
/// 先克隆监听器列表再遍历：监听器可以在回调里退订（`subscribe` 的返回值会 `borrow_mut`
/// 同一个 `RefCell`），直接借用着遍历会 panic。
pub(super) fn emit_change(local: &Rc<LocalOnly>) {
    let listeners = local.listeners.borrow().clone();
    for listener in listeners {
        listener();
    }
}

/// `subscribe(listener)`：加入并返回退订闭包。
#[cfg(feature = "tui")]
fn subscribe(local: &Rc<LocalOnly>, listener: Listener) -> Rc<dyn Fn()> {
    local.listeners.borrow_mut().push(Rc::clone(&listener));
    let weak_local = Rc::downgrade(local);
    Rc::new(move || {
        if let Some(local) = weak_local.upgrade() {
            local
                .listeners
                .borrow_mut()
                .retain(|candidate| !Rc::ptr_eq(candidate, &listener));
        }
    })
}

/// 菜单的 `subscribe` 参数。
#[cfg(feature = "tui")]
pub(super) fn menu_subscribe(local: Rc<LocalOnly>) -> McpMenuSubscribeFn {
    Rc::new(move |listener| subscribe(&local, listener))
}

/// `track(work)`：登记后台动作，并驱动它的 future（TS 的 promise 创建即执行）。
///
/// `LocalBoxFuture` 是惰性的，没有 `spawn_local` 就永远不会前进；返回的 `Shared` 可以被多次
/// `await`（`/mcp` 的等待与 `session_shutdown` 的等待都要），完成后再次 `await` 立即返回。
///
/// 与 TS 的差异：完成的任务不会从 `background_actions` 里移除（TS 在 settle 后 `delete`），
/// 列表只在 `session_shutdown` 里清空；因此那里的 `clear()` 不是可选的清理，而是这个实现
/// 里唯一回收登记项的地方。
pub(super) fn track<T: Clone + 'static>(
    local: &Rc<LocalOnly>,
    work: LocalBoxFuture<'static, T>,
) -> SharedLocal<T> {
    let shared = work.shared();
    let void: LocalBoxFuture<'static, ()> = {
        let inner = shared.clone();
        Box::pin(async move {
            let _ = inner.await;
        })
    };
    local.background_actions.borrow_mut().push(void.shared());
    let driver = shared.clone();
    tokio::task::spawn_local(async move {
        let _ = driver.await;
    });
    shared
}

/// 等待一次连接尝试结束（`ready`/`closing` 信号）。
///
/// 当前值已经是 `true` 时立即返回；发送端被丢弃时 `wait_for` 会返回 `Err`，这里忽略它——
/// 等待者不能因为信号源消失而永久挂起。
pub(super) async fn wait_ready(receiver: &watch::Receiver<bool>) {
    let mut receiver = receiver.clone();
    if *receiver.borrow() {
        return;
    }
    let _ = receiver.wait_for(|done| *done).await;
}

/// 新建 ready/closing 信号：`(id, sender, receiver)`。
///
/// id 用来在等待结束后判断这个信号是否仍是被服务器记录的那一个；`wait_for_servers` 在等待
/// 期间被重连替换了信号时会看到 id 不同，从而再等一轮。
pub(super) fn new_ready() -> (u64, watch::Sender<bool>, watch::Receiver<bool>) {
    let (sender, receiver) = watch::channel(false);
    (
        NEXT_READY_ID.fetch_add(1, Ordering::SeqCst),
        sender,
        receiver,
    )
}

/// 当前 attempt 是否仍然有效（TS 的 `isCurrent()`）。
///
/// 三项同时成立才算当前：会话未取消、服务器仍存在且 `attempt` 等于传入值、服务器仍启用。
/// 连接创建、工具注册与 `on_change` 的登录快照都用它丢弃迟到的结果。
pub(super) fn start_is_current(state: &SharedState, name: &str, attempt: u64) -> bool {
    let guard = lock(state);
    !guard.session.is_cancelled()
        && guard.servers.iter().any(|server| {
            server.entry.name == name && server.attempt == Some(attempt) && server.is_available()
        })
}
