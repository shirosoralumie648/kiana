//! 进程内共享的 IDE 连接生命周期和选区缓存。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use kiana_config::settings::IdeSettings;
use kiana_session::integrations::ide::{
    IdeConnectionInfo, IdeDiffOutcome, IdeDiffRequest, IdeIntegration, IdeIntegrationError,
    IdeSelection, IdeSelectionState, IdeStatus,
};
use kiana_tools::diff_presenter::{DiffPresentOutcome, DiffPresentRequest, DiffPresenter};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, RwLock};
use tokio_util::sync::CancellationToken;

use super::lockfile::{DiscoveredIde, cleanup_stale_locks, discover_ides, scan_lockfiles};
use super::protocol::{
    DiffBroker, DiffOutcome, DiffRequest, HttpIdeTransport, IdeContext, IdeError, IdeTransport,
    LoopbackIdeHttp, MAX_CONTEXT_FILES, McpIdeClient, NotificationSink, OpenFile, Position,
    Selection, build_context_update, notify_context_update, timeout_ms,
};

const UNSUPPORTED_WS: &str =
    "WebSocket transport, which is not implemented; use HTTP transport or no IDE";
static NEXT_DIFF_ID: AtomicU64 = AtomicU64::new(1);

/// 创建 IDE 传输，并绑定该连接专用的通知接收端。握手由运行时负责。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait IdeConnector: Send + Sync {
    async fn connect(
        &self,
        ide: &DiscoveredIde,
        notifications: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError>;
}

pub(super) struct HttpIdeConnector;

#[async_trait]
impl IdeConnector for HttpIdeConnector {
    async fn connect(
        &self,
        ide: &DiscoveredIde,
        notifications: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError> {
        Ok(Arc::new(
            HttpIdeTransport::new(
                Arc::new(LoopbackIdeHttp::new()?),
                ide.port,
                ide.lock.auth_token.clone(),
            )
            .with_notification_sink(notifications),
        ))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectionChanged {
    file_path: Option<String>,
    selection: Option<IdeSelection>,
}

struct ConnectionEvents {
    closed: CancellationToken,
    selection: Mutex<IdeSelectionState>,
    broker: Arc<DiffBroker>,
}

impl ConnectionEvents {
    fn route(&self, method: &str, params: &Value) -> bool {
        if self.closed.is_cancelled() {
            return false;
        }
        match method {
            "selection_changed" | "ide/selection_changed" => {
                let Ok(update) = SelectionChanged::deserialize(params) else {
                    return false;
                };
                let mut state = self.selection.lock().expect("IDE selection state");
                if let Some(path) = update.file_path.filter(|path| !path.is_empty()) {
                    state.open_files.retain(|file| file != &path);
                    state.open_files.insert(0, path.clone());
                    if state.open_files.len() > MAX_CONTEXT_FILES {
                        state.truncated = true;
                        state.open_files.truncate(MAX_CONTEXT_FILES);
                    }
                    state.current_file = Some(path);
                }
                state.selection = update.selection;
                true
            }
            _ => self.broker.route_notification(method, params),
        }
    }
}

struct ConnectionTransport {
    transport: Arc<dyn IdeTransport>,
    events: Arc<ConnectionEvents>,
}

impl Drop for ConnectionTransport {
    fn drop(&mut self) {
        self.close();
    }
}

impl ConnectionTransport {
    fn close(&self) {
        if !self.events.closed.is_cancelled() {
            self.events.closed.cancel();
            self.transport.close();
        }
    }
}

/// 已初始化的 IDE 连接。克隆句柄不会重复初始化或打开传输。
#[derive(Clone)]
pub struct IdeConnection {
    pub ide: DiscoveredIde,
    pub client: Arc<McpIdeClient>,
    pub transport: Arc<dyn IdeTransport>,
    transport_owner: Arc<ConnectionTransport>,
    info: Arc<RwLock<IdeConnectionInfo>>,
}

impl IdeConnection {
    /// 在 IDE 中打开差异并等待用户选择。
    pub async fn open_diff(&self, request: DiffRequest) -> Result<DiffOutcome, IdeError> {
        self.open_diff_with_cancel(request, &CancellationToken::new())
            .await
    }

    async fn open_diff_with_cancel(
        &self,
        request: DiffRequest,
        cancel: &CancellationToken,
    ) -> Result<DiffOutcome, IdeError> {
        self.run(
            self.transport_owner
                .events
                .broker
                .open_diff(self.transport.as_ref(), request),
            cancel,
        )
        .await
    }

    pub(super) fn route_notification(&self, method: &str, params: &Value) -> bool {
        self.transport_owner.events.route(method, params)
    }

    async fn run<T>(
        &self,
        operation: impl Future<Output = Result<T, IdeError>>,
        cancel: &CancellationToken,
    ) -> Result<T, IdeError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(IdeError::Cancelled),
            () = self.transport_owner.events.closed.cancelled() => {
                Err(IdeError::Transport("IDE connection closed".to_string()))
            }
            result = operation => result,
        }
    }

    fn selection_state(&self) -> IdeSelectionState {
        self.transport_owner
            .events
            .selection
            .lock()
            .expect("IDE selection state")
            .clone()
    }

    fn close(&self) {
        self.transport_owner.close();
    }
}

type ConnectResult = Result<IdeConnectionInfo, IdeIntegrationError>;

/// 会话可在建立连接前持有此运行时，连接生命周期由所有调用方共享。
pub struct IdeRuntime {
    ide_dir: PathBuf,
    cwd: PathBuf,
    settings: IdeSettings,
    connector: Arc<dyn IdeConnector>,
    legacy_broker: Option<Arc<DiffBroker>>,
    active: RwLock<Option<IdeConnection>>,
    lifecycle: AsyncMutex<Option<ConnectResult>>,
    completed_connects: AtomicU64,
    last_connected_at_ms: AtomicU64,
}

impl IdeRuntime {
    /// 使用本地 HTTP 连接器。
    pub fn new(
        ide_dir: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
        settings: IdeSettings,
    ) -> Self {
        Self::with_connector(ide_dir, cwd, settings, Arc::new(HttpIdeConnector))
    }

    /// 注入连接器，用于独立宿主和测试。
    pub fn with_connector(
        ide_dir: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
        mut settings: IdeSettings,
        connector: Arc<dyn IdeConnector>,
    ) -> Self {
        settings.auto_connect &= std::env::var("KIANA_IDE").map_or(true, |value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        });
        Self {
            ide_dir: ide_dir.into(),
            cwd: cwd.into(),
            settings,
            connector,
            legacy_broker: None,
            active: RwLock::new(None),
            lifecycle: AsyncMutex::new(None),
            completed_connects: AtomicU64::new(0),
            last_connected_at_ms: AtomicU64::new(0),
        }
    }

    pub(super) fn with_legacy_broker(mut self, broker: Arc<DiffBroker>) -> Self {
        self.legacy_broker = Some(broker);
        self
    }

    /// 启动时按自动连接设置尝试发现一次。手动连接不受该设置影响。
    pub async fn auto_connect(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<IdeConnectionInfo>, IdeIntegrationError> {
        if !self.settings.auto_connect {
            return Ok(None);
        }
        match self.connect(cancel).await {
            Ok(info) => Ok(Some(info)),
            Err(IdeIntegrationError::NoLockfile) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) async fn connection(&self) -> Option<IdeConnection> {
        self.active.read().await.clone()
    }

    pub(super) fn try_connection(&self) -> Option<IdeConnection> {
        self.active.try_read().ok()?.clone()
    }

    pub(super) fn try_install(
        &self,
        connection: Option<IdeConnection>,
    ) -> Result<(), Option<IdeConnection>> {
        let Ok(mut lifecycle) = self.lifecycle.try_lock() else {
            return Err(connection);
        };
        let Ok(mut active) = self.active.try_write() else {
            return Err(connection);
        };
        *lifecycle = None;
        let previous = std::mem::replace(&mut *active, connection);
        let current = active.clone();
        drop(active);
        Self::close_replaced(previous, current.as_ref());
        Ok(())
    }

    pub(super) async fn install(&self, connection: Option<IdeConnection>) {
        let mut lifecycle = self.lifecycle.lock().await;
        *lifecycle = None;
        self.replace_connection(connection).await;
    }

    async fn replace_connection(&self, connection: Option<IdeConnection>) -> bool {
        let previous = std::mem::replace(&mut *self.active.write().await, connection.clone());
        Self::close_replaced(previous, connection.as_ref())
    }

    fn close_replaced(previous: Option<IdeConnection>, current: Option<&IdeConnection>) -> bool {
        if let Some(previous) = previous {
            if current.is_none_or(|current| {
                !Arc::ptr_eq(&previous.transport_owner, &current.transport_owner)
            }) {
                previous.close();
            }
            return true;
        }
        false
    }

    async fn connect_locked(
        &self,
        cancel: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        cleanup_stale_locks(&self.ide_dir, &self.cwd);
        if let Some(connection) = self.connection().await {
            // 连接失败后再次手动连接时，允许丢弃已经死亡的 IDE。
            if connection
                .ide
                .lock
                .liveness_pid()
                .is_some_and(super::lockfile::process_is_alive)
            {
                return Ok(connection.info.read().await.clone());
            }
            self.replace_connection(None).await;
        }
        let ide = discover_ides(&self.ide_dir, &self.cwd)
            .into_iter()
            .next()
            .ok_or(IdeIntegrationError::NoLockfile)?;
        let timeout = Duration::from_millis(self.settings.initialize_timeout_ms);
        let broker = self.legacy_broker.clone().unwrap_or_default();
        let connection = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(IdeIntegrationError::Cancelled),
            result = tokio::time::timeout(
                timeout,
                establish_connection(self.connector.as_ref(), ide, &self.cwd, timeout, broker),
            ) => result
                .map_err(|_| IdeIntegrationError::TimedOut { timeout_ms: timeout_ms(timeout) })??,
        };
        let mut info = connection.info.write().await;
        let previous = self.last_connected_at_ms.load(Ordering::Relaxed);
        info.connected_at_ms = info.connected_at_ms.max(previous.saturating_add(1));
        self.last_connected_at_ms
            .store(info.connected_at_ms, Ordering::Relaxed);
        let snapshot = info.clone();
        drop(info);
        self.replace_connection(Some(connection)).await;
        Ok(snapshot)
    }
}

pub(super) async fn establish_connection(
    connector: &dyn IdeConnector,
    ide: DiscoveredIde,
    cwd: &Path,
    timeout: Duration,
    broker: Arc<DiffBroker>,
) -> Result<IdeConnection, IdeError> {
    if !ide.transport().eq_ignore_ascii_case("http") {
        let message = if ide.transport().eq_ignore_ascii_case("ws") {
            UNSUPPORTED_WS.to_string()
        } else {
            format!("Unsupported IDE transport: {}", ide.transport())
        };
        return Err(IdeError::Transport(message));
    }
    let events = Arc::new(ConnectionEvents {
        broker,
        closed: CancellationToken::new(),
        selection: Mutex::default(),
    });
    let transport = connector
        .connect(
            &ide,
            Arc::new({
                let events = Arc::downgrade(&events);
                move |method, params| {
                    if let Some(events) = events.upgrade() {
                        events.route(method, params);
                    }
                }
            }),
        )
        .await?;
    let transport_owner = Arc::new(ConnectionTransport {
        transport: transport.clone(),
        events,
    });
    let client = Arc::new(McpIdeClient::new(transport.clone()));
    let initialized = client.initialize_with_timeout(timeout).await?;
    let info = IdeConnectionInfo {
        ide_name: ide.ide_name().to_string(),
        port: ide.port,
        transport: "http".to_string(),
        protocol_version: initialized["protocolVersion"]
            .as_str()
            .unwrap_or("2024-11-05")
            .to_string(),
        workspace: cwd.to_string_lossy().into_owned(),
        connected_at_ms: now_ms(),
        last_context_update_ms: None,
        last_error: None,
    };
    Ok(IdeConnection {
        ide,
        client,
        transport,
        transport_owner,
        info: Arc::new(RwLock::new(info)),
    })
}

fn now_ms() -> u64 {
    timeout_ms(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

impl From<IdeError> for IdeIntegrationError {
    fn from(error: IdeError) -> Self {
        match error {
            IdeError::NotConnected => Self::NotConnected,
            IdeError::Transport(message) => Self::Transport(message),
            IdeError::InvalidResponse(message) => Self::Protocol(message),
            IdeError::Timeout(timeout_ms) => Self::TimedOut { timeout_ms },
            IdeError::ReadOnlyDiff => Self::ReadOnlyDiff,
            IdeError::Cancelled => Self::Cancelled,
        }
    }
}

#[async_trait]
impl IdeIntegration for IdeRuntime {
    async fn status(&self) -> IdeStatus {
        let ide = match self.connection().await {
            Some(connection) => Some(connection.info.read().await.clone()),
            None => None,
        };
        IdeStatus {
            connected: ide.is_some(),
            auto_connect: self.settings.auto_connect,
            ide,
            discovered: scan_lockfiles(&self.ide_dir, &self.cwd),
        }
    }

    async fn connect(&self, cancel: &CancellationToken) -> ConnectResult {
        let observed = self.completed_connects.load(Ordering::Relaxed);
        let mut lifecycle = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(IdeIntegrationError::Cancelled),
            lock = self.lifecycle.lock() => lock,
        };
        if observed != self.completed_connects.load(Ordering::Relaxed)
            && let Some(result) = lifecycle.as_ref()
        {
            return result.clone();
        }
        let result = self.connect_locked(cancel).await;
        // 共享重叠调用的握手结果；后续独立调用仍可重试失败。取消只影响发起者。
        if !matches!(result, Err(IdeIntegrationError::Cancelled)) {
            *lifecycle = Some(result.clone());
            self.completed_connects.fetch_add(1, Ordering::Relaxed);
        }
        result
    }

    async fn disconnect(&self) -> Result<bool, IdeIntegrationError> {
        let mut lifecycle = self.lifecycle.lock().await;
        *lifecycle = None;
        Ok(self.replace_connection(None).await)
    }

    async fn reconnect(&self, cancel: &CancellationToken) -> ConnectResult {
        let mut lifecycle = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(IdeIntegrationError::Cancelled),
            lock = self.lifecycle.lock() => lock,
        };
        *lifecycle = None;
        self.replace_connection(None).await;
        self.connect_locked(cancel).await
    }

    async fn send_turn_context_update(
        &self,
        trust: bool,
        cancel: &CancellationToken,
    ) -> Result<bool, IdeIntegrationError> {
        if !self.settings.context_sharing.enabled {
            return Ok(false);
        }
        let Some(connection) = self.connection().await else {
            return Ok(false);
        };
        let state = connection.selection_state();
        let mut payload = build_context_update(&IdeContext {
            open_files: state
                .open_files
                .into_iter()
                .map(|path| OpenFile {
                    path,
                    ..OpenFile::default()
                })
                .collect(),
            current_file: state.current_file,
            selection: state.selection.map(|selection| Selection {
                start: Position {
                    line: selection.start.line,
                    character: selection.start.character,
                },
                end: Position {
                    line: selection.end.line,
                    character: selection.end.character,
                },
            }),
            trust,
            ..IdeContext::default()
        });
        payload.truncated |= state.truncated;
        let result = connection
            .run(
                notify_context_update(connection.transport.as_ref(), &payload),
                cancel,
            )
            .await;
        let mut info = connection.info.write().await;
        match result {
            Ok(()) => {
                info.last_context_update_ms = Some(now_ms().max(info.connected_at_ms));
                info.last_error = None;
                Ok(true)
            }
            Err(error) => {
                if error != IdeError::Cancelled {
                    info.last_error = Some(error.to_string());
                }
                Err(error.into())
            }
        }
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, IdeIntegrationError> {
        let connection = self
            .connection()
            .await
            .ok_or(IdeIntegrationError::NotConnected)?;
        Ok(connection
            .run(
                connection
                    .client
                    .request_with_cancel(method, params, cancel),
                cancel,
            )
            .await?)
    }

    async fn open_diff(
        &self,
        request: IdeDiffRequest,
        cancel: &CancellationToken,
    ) -> Result<IdeDiffOutcome, IdeIntegrationError> {
        if request.read_only {
            return Err(IdeIntegrationError::ReadOnlyDiff);
        }
        let connection = self
            .connection()
            .await
            .ok_or(IdeIntegrationError::NotConnected)?;
        let request = DiffRequest {
            id: format!("diff-{}", NEXT_DIFF_ID.fetch_add(1, Ordering::Relaxed)),
            path: request.path,
            old_content: request.old_content,
            new_content: request.new_content,
            read_only: request.read_only,
        };
        match connection.open_diff_with_cancel(request, cancel).await? {
            DiffOutcome::Accepted { content } => Ok(IdeDiffOutcome::Accepted { content }),
            DiffOutcome::Rejected => Ok(IdeDiffOutcome::Rejected),
        }
    }

    async fn selection_state(&self) -> IdeSelectionState {
        self.connection()
            .await
            .map(|connection| connection.selection_state())
            .unwrap_or_default()
    }
}

#[async_trait]
impl DiffPresenter for IdeRuntime {
    async fn present(
        &self,
        request: DiffPresentRequest,
        cancel: &CancellationToken,
    ) -> DiffPresentOutcome {
        use DiffPresentOutcome as Outcome;
        use IdeIntegrationError as Error;

        if cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        if self.settings.diff_tool == kiana_config::settings::IdeDiffTool::Native
            || request.read_only
        {
            return Outcome::Unavailable {
                fallback_reason: "unavailable",
            };
        }
        let result = self
            .open_diff(
                IdeDiffRequest {
                    path: request.path.to_string_lossy().into_owned(),
                    old_content: request.old_content,
                    new_content: request.new_content,
                    read_only: request.read_only,
                },
                cancel,
            )
            .await;
        let fallback_reason = match result {
            Ok(IdeDiffOutcome::Accepted { content }) => return Outcome::Accepted { content },
            Ok(IdeDiffOutcome::Rejected) => return Outcome::Rejected,
            Err(Error::Cancelled) => return Outcome::Cancelled,
            Err(Error::NotConnected | Error::ReadOnlyDiff | Error::NoLockfile) => "unavailable",
            Err(Error::TimedOut { .. }) => "timeout",
            Err(Error::Transport(_) | Error::Protocol(_)) => "transport",
        };
        Outcome::Unavailable { fallback_reason }
    }
}
