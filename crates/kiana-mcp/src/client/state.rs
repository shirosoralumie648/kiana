//! 定义客户端共享状态、请求记录和用于更新截止时间的定时器槽。
//! 提供客户端构造、状态读取与互斥锁访问。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};
use tokio::sync::{oneshot, watch};

use crate::auth_provider::McpTransportError;
use crate::protocol_types::{Implementation, ServerCapabilities};
use crate::transports::{McpTransport, Subscription};

use super::incoming::IncomingEntry;
use super::subscriptions::{CloseListenerList, ErrorListenerList, ListenerSet, NotificationGroup};
use super::{
    CancellationToken, ConnectionState, JsonRpcId, McpClient, McpClientOptions, ProgressCallback,
    RequestHandler, Roots,
};

/// 定时器：唯一的共享状态是"下一次截止时刻"（`None` = 没有定时器）。
pub(super) struct TimerSlot {
    deadline: watch::Sender<Option<tokio::time::Instant>>,
}

impl TimerSlot {
    pub(super) fn new() -> Self {
        let (deadline, _receiver) = watch::channel(None);
        TimerSlot { deadline }
    }

    /// 写入下一次截止时刻（`None` = 没有定时器）。
    ///
    /// 用 `send_replace` 而不是 `send`：`send` 在没有接收者时**不写入**（返回 `Err`），而这里
    /// 首次写入发生在 `subscribe()` 之前。
    pub(super) fn set(&self, at: Option<tokio::time::Instant>) {
        self.deadline.send_replace(at);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Option<tokio::time::Instant>> {
        self.deadline.subscribe()
    }
}

/// `PendingRequest`。
pub(super) struct PendingEntry {
    pub(super) sender: Option<oneshot::Sender<Result<Value, McpTransportError>>>,
    pub(super) timeout_ms: Option<u64>,
    pub(super) method: String,
    pub(super) started_at: tokio::time::Instant,
    pub(super) timer: Arc<TimerSlot>,
    /// `cancellable`：`initialize` 不可取消（不发 `notifications/cancelled`）。
    pub(super) cancellable: bool,
    pub(super) on_progress: Option<ProgressCallback>,
    pub(super) progress_token: Option<JsonRpcId>,
    /// `entry.sendController`：结算后取消，让传输不再派发/重试该消息。
    pub(super) send_signal: CancellationToken,
}

pub(super) struct HandlerEntry {
    pub(super) method: String,
    pub(super) handler: RequestHandler,
    pub(super) capability: Option<(&'static str, Value)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionRecoveryState {
    Ready,
    Expired,
    Exhausted,
}

/// 客户端可变状态。
///
/// 所有字段只在 `ClientInner::lock()` 的临界区内读写。`pending`（本客户端发出的请求）与
/// `incoming`（服务端发来的请求）都以 [`JsonRpcId`] 为键；`progress_requests` 把进度令牌
/// 映射回请求 id，只在该请求带 `on_progress` 时登记。`request_handlers` 与
/// `notification_listeners` 用 `Vec` 保持注册顺序（对应 TS 的 `Map`/`Set` 迭代序）。
///
/// `disposers` 只在连接建立时填入、`close()` 时取走并退订；`status` 的状态转换见
/// [`ConnectionState`]。
pub(super) struct ClientState {
    pub(super) status: ConnectionState,
    pub(super) transport: Option<Arc<dyn McpTransport>>,
    pub(super) next_request_id: u64,
    pub(super) server_info: Option<Implementation>,
    pub(super) server_capabilities: Option<ServerCapabilities>,
    pub(super) instructions: Option<String>,
    pub(super) protocol_version: Option<String>,
    pub(super) manages_sessions: bool,
    pub(super) session_generation: u64,
    pub(super) session_recovery: SessionRecoveryState,
    pub(super) consecutive_session_expiries: u32,
    pub(super) last_recovery_at: Option<tokio::time::Instant>,
    pub(super) last_error: Option<McpTransportError>,
    pub(super) last_transport: Option<crate::transports::TransportDiagnostics>,
    pub(super) pending: HashMap<JsonRpcId, PendingEntry>,
    pub(super) progress_requests: HashMap<JsonRpcId, JsonRpcId>,
    pub(super) incoming: HashMap<JsonRpcId, IncomingEntry>,
    pub(super) request_handlers: Vec<HandlerEntry>,
    pub(super) notification_listeners: Vec<NotificationGroup>,
    pub(super) error_listeners: ErrorListenerList,
    pub(super) close_listeners: CloseListenerList,
    pub(super) disposers: Vec<Subscription>,
}

/// 共享内部状态（`McpClient` 的所有克隆指向同一份）。
pub(super) struct ClientInner {
    pub(super) options: McpClientOptions,
    pub(super) recovery: tokio::sync::Mutex<()>,
    state: Mutex<ClientState>,
}

impl ClientInner {
    pub(super) fn lock(&self) -> MutexGuard<'_, ClientState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// ---------------------------------------------------------------------------
// 构造与 getter（§13.1 / §13.2）
// ---------------------------------------------------------------------------

impl McpClient {
    /// `new McpClient(options)`。
    ///
    /// 预置两个请求 handler：`ping`（恒答 `{}`）；配置了 `roots` 时还有 `roots/list`
    /// （每次返回一份新数组）。
    pub fn new(options: McpClientOptions) -> Self {
        let roots = options.roots.clone();
        let inner = Arc::new(ClientInner {
            options,
            recovery: tokio::sync::Mutex::new(()),
            state: Mutex::new(ClientState {
                status: ConnectionState::Idle,
                transport: None,
                next_request_id: 1,
                server_info: None,
                server_capabilities: None,
                instructions: None,
                protocol_version: None,
                manages_sessions: false,
                session_generation: 0,
                session_recovery: SessionRecoveryState::Ready,
                consecutive_session_expiries: 0,
                last_recovery_at: None,
                last_error: None,
                last_transport: None,
                pending: HashMap::new(),
                progress_requests: HashMap::new(),
                incoming: HashMap::new(),
                request_handlers: vec![HandlerEntry {
                    method: "ping".to_owned(),
                    handler: Arc::new(|_params, _context| {
                        Box::pin(async { Ok(Value::Object(Map::new())) })
                    }),
                    capability: None,
                }],
                notification_listeners: Vec::new(),
                error_listeners: ListenerSet::new(),
                close_listeners: Vec::new(),
                disposers: Vec::new(),
            }),
        });
        if let Some(roots) = roots {
            let handler: RequestHandler = Arc::new(move |_params, _context| {
                let roots = roots.clone();
                Box::pin(async move {
                    // `[...(typeof roots === "function" ? await roots() : roots)]`：每次返回
                    // 一份新数组；提供者可以 throw（→ `-32603` 错误响应）。
                    let list = match roots {
                        Roots::List(list) => list,
                        Roots::Provider(provider) => provider().await,
                        Roots::FallibleProvider(provider) => provider().await?,
                    };
                    let mut result = Map::new();
                    result.insert(
                        "roots".to_owned(),
                        Value::Array(
                            list.iter()
                                .map(|root| serde_json::to_value(root).unwrap_or(Value::Null))
                                .collect(),
                        ),
                    );
                    Ok(Value::Object(result))
                })
            });
            inner.lock().request_handlers.push(HandlerEntry {
                method: "roots/list".to_owned(),
                handler,
                capability: None,
            });
        }
        McpClient { inner }
    }

    /// `connectionState`。
    pub fn connection_state(&self) -> ConnectionState {
        self.inner.lock().status
    }

    /// `serverInfo`（连接成功后才有值）。
    pub fn server_info(&self) -> Option<Implementation> {
        self.inner.lock().server_info.clone()
    }

    /// `serverCapabilities`（连接成功后才有值；§30.5：在 `connect` 兑现前已赋值）。
    pub fn server_capabilities(&self) -> Option<ServerCapabilities> {
        self.inner.lock().server_capabilities.clone()
    }

    /// `instructions`。
    pub fn instructions(&self) -> Option<String> {
        self.inner.lock().instructions.clone()
    }

    /// `protocolVersion`（服务器选定的版本）。
    pub fn protocol_version(&self) -> Option<String> {
        self.inner.lock().protocol_version.clone()
    }
}
