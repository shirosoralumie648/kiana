//! 定义连接状态和客户端构造、出站请求所用的选项。
//! 提供根目录来源、进度回调以及服务端请求的取消上下文。

use std::sync::{Arc, Mutex, PoisonError};

use futures_core::future::BoxFuture;
use serde_json::Value;

use crate::auth_provider::McpTransportError;
pub(super) use crate::protocol_types::LATEST_PROTOCOL_VERSION;
use crate::protocol_types::{Root, SupportedProtocolVersion};

use super::{CancellationToken, ClientCapabilities, McpClient};

/// `DEFAULT_REQUEST_TIMEOUT_MS = 30_000`（包内常量，不从 crate 根再导出，§30.1）。
pub const DEFAULT_REQUEST_TIMEOUT_MS: f64 = 30_000.0;
pub const DEFAULT_CONNECT_TIMEOUT_MS: f64 = 60_000.0;
pub const DEFAULT_TOOL_CALL_TIMEOUT_MS: f64 = 120_000.0;

/// `ClientState`（`"idle" | "connecting" | "connected" | "closed"`）。
///
/// 状态转换与 [`McpClient::connect`]/[`McpClient::close`] 的实现一一对应：
///
/// - `Idle → Connecting`：`connect` 在锁内完成检查与切换；其他状态调用 `connect` 会直接
///   报错（`Closed` 是终态）；
/// - `Connecting → Connected`：`initialize` 握手全部完成之后；
/// - `Idle`/`Connecting`/`Connected` → `Closed`：`connect` 失败、显式 `close()`、或传输触发
///   `on_close`；`Closed` 没有出边。
///
/// `Connecting` 期间只有握手内部的请求/通知被允许（`allow_connecting`），公开的请求/通知
/// 会被 `McpConnectionClosedError` 拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionState {
    /// `idle`：尚未 `connect`。
    Idle,
    /// `connecting`：`connect()` 进行中（只有 initialize/initialized 被允许）。
    Connecting,
    /// `connected`：初始化完成。
    Connected,
    /// `closed`：`close()` 或传输关闭之后；不可重连（§30.8）。
    Closed,
}

impl ConnectionState {
    /// 线上/消息里的逐字状态名（`requireTransport` 的错误消息使用）。
    pub fn as_str(self) -> &'static str {
        match self {
            ConnectionState::Idle => "idle",
            ConnectionState::Connecting => "connecting",
            ConnectionState::Connected => "connected",
            ConnectionState::Closed => "closed",
        }
    }
}

impl std::fmt::Display for ConnectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `roots` 的取值：固定数组或异步提供者（TS：`readonly Root[] | (() => readonly Root[] | Promise<...>)`）。
#[derive(Clone)]
pub enum Roots {
    /// 固定的 root 列表；每次 `roots/list` 都返回一份新的数组（`[...roots]`）。
    List(Vec<Root>),
    /// 提供者；每次 `roots/list` 都调用并 `await` 它的返回值。
    Provider(Arc<dyn Fn() -> BoxFuture<'static, Vec<Root>> + Send + Sync>),
    /// 可能失败的提供者：`Err` 对应 TS 提供者 throw，客户端回
    /// `{code:-32603, message:<错误消息>}`（`McpError` 则原样带上 code/data）。
    FallibleProvider(
        Arc<dyn Fn() -> BoxFuture<'static, Result<Vec<Root>, McpTransportError>> + Send + Sync>,
    ),
}

impl Roots {
    /// 固定列表（`roots: [...]`）。
    pub fn list(roots: Vec<Root>) -> Self {
        Roots::List(roots)
    }

    /// 异步提供者（`roots: () => ...`）。不可能失败；会失败的场景用
    /// [`Self::fallible_provider`]。
    pub fn provider<F>(provider: F) -> Self
    where
        F: Fn() -> BoxFuture<'static, Vec<Root>> + Send + Sync + 'static,
    {
        Roots::Provider(Arc::new(provider))
    }

    /// 可能失败的异步提供者（TS 里提供者可以 throw）。
    pub fn fallible_provider<F>(provider: F) -> Self
    where
        F: Fn() -> BoxFuture<'static, Result<Vec<Root>, McpTransportError>> + Send + Sync + 'static,
    {
        Roots::FallibleProvider(Arc::new(provider))
    }
}

impl From<Vec<Root>> for Roots {
    fn from(roots: Vec<Root>) -> Self {
        Roots::List(roots)
    }
}

impl std::fmt::Debug for Roots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Roots::List(roots) => f.debug_tuple("Roots::List").field(roots).finish(),
            Roots::Provider(_) => f.write_str("Roots::Provider(..)"),
            Roots::FallibleProvider(_) => f.write_str("Roots::FallibleProvider(..)"),
        }
    }
}

/// `McpClientOptions`（`extends Implementation`：`name`、`version` 必需，`title` 可选）。
///
/// TS 的构造函数做 `Object.freeze({ ...options })`；这里在 [`McpClient::new`] 里保存一份克隆。
///
/// `default()` 使用 `kiana-mcp` 与当前 crate 版本。显式提供的 `name`/`version` 原样写入
/// `clientInfo`。`request_timeout_ms` 为 `None` 时回落到 [`DEFAULT_REQUEST_TIMEOUT_MS`]。
#[derive(Debug, Clone)]
pub struct McpClientOptions {
    /// `clientInfo.name`。
    pub name: String,
    /// `clientInfo.version`。
    pub version: String,
    /// `clientInfo.title`（缺省不写该键）。
    pub title: Option<String>,
    /// `capabilities`（被浅拷贝；`roots` 在配置了 [`roots`](Self::roots) 且未显式给出时补 `{}`）。
    pub capabilities: Option<ClientCapabilities>,
    /// `protocolVersion`（缺省 [`LATEST_PROTOCOL_VERSION`]）。
    pub protocol_version: Option<SupportedProtocolVersion>,
    /// 请求的默认超时毫秒（缺省 [`DEFAULT_REQUEST_TIMEOUT_MS`]）。
    pub request_timeout_ms: Option<f64>,
    /// 启动传输并完成握手的总预算。兼容只配置 `request_timeout_ms` 的调用方。
    pub connect_timeout_ms: Option<f64>,
    /// 工具调用及等待任务结果的独立预算。可用单次请求选项覆盖，进度通知仍会续期。
    pub tool_call_timeout_ms: Option<f64>,
    /// 客户端提供的 roots（同时启用 `roots/list` handler 与 `capabilities.roots`）。
    pub roots: Option<Roots>,
    /// 遇到支持会话恢复的 HTTP 传输返回 404 会话过期时，是否自动重建会话并重试幂等请求（默认 `true`）。
    pub auto_recover_session: bool,
}

impl Default for McpClientOptions {
    fn default() -> Self {
        Self::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
    }
}

impl McpClientOptions {
    /// `{ name, version }`。
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        McpClientOptions {
            name: name.into(),
            version: version.into(),
            title: None,
            capabilities: None,
            protocol_version: None,
            request_timeout_ms: None,
            connect_timeout_ms: None,
            tool_call_timeout_ms: None,
            roots: None,
            auto_recover_session: true,
        }
    }

    /// 设置 `title`。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 设置 `capabilities`。
    pub fn with_capabilities(mut self, capabilities: ClientCapabilities) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    /// 设置 `protocolVersion`。
    pub fn with_protocol_version(mut self, version: SupportedProtocolVersion) -> Self {
        self.protocol_version = Some(version);
        self
    }

    /// 设置 `requestTimeoutMs`。
    pub fn with_request_timeout_ms(mut self, timeout_ms: f64) -> Self {
        self.request_timeout_ms = Some(timeout_ms);
        self
    }

    /// 设置启动与初始化的超时（毫秒）。
    pub fn with_connect_timeout_ms(mut self, timeout_ms: f64) -> Self {
        self.connect_timeout_ms = Some(timeout_ms);
        self
    }

    /// 设置工具调用的超时（毫秒）。
    pub fn with_tool_call_timeout_ms(mut self, timeout_ms: f64) -> Self {
        self.tool_call_timeout_ms = Some(timeout_ms);
        self
    }

    pub(super) fn timeout_for(&self, method: &str) -> f64 {
        match method {
            "initialize" => self
                .connect_timeout_ms
                .or(self.request_timeout_ms)
                .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS),
            "tools/call" | "tasks/result" => self
                .tool_call_timeout_ms
                .or(self.request_timeout_ms)
                .unwrap_or(DEFAULT_TOOL_CALL_TIMEOUT_MS),
            _ => self
                .request_timeout_ms
                .unwrap_or(DEFAULT_REQUEST_TIMEOUT_MS),
        }
    }

    /// 设置 `roots`。
    pub fn with_roots(mut self, roots: Roots) -> Self {
        self.roots = Some(roots);
        self
    }

    /// 控制是否启用 404 会话过期自动重建重连（默认 `true`）。
    pub fn with_session_recovery(mut self, enabled: bool) -> Self {
        self.auto_recover_session = enabled;
        self
    }

    /// 使用 [`std::time::Duration`] 设置普通请求超时。
    pub fn with_request_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.request_timeout_ms = Some(timeout.as_secs_f64() * 1_000.0);
        self
    }

    /// 使用 [`std::time::Duration`] 设置启动与握手超时。
    pub fn with_connect_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.connect_timeout_ms = Some(timeout.as_secs_f64() * 1_000.0);
        self
    }

    /// 使用 [`std::time::Duration`] 设置 `tools/call` 和 `tasks/result` 的超时。
    pub fn with_tool_call_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.tool_call_timeout_ms = Some(timeout.as_secs_f64() * 1_000.0);
        self
    }
}

/// 进度回调（`onProgress?: (p: ProgressNotification) => void`）。
///
/// 参数是 `notifications/progress` 的**原始 `params`**（TS 的
/// `entry.onProgress?.(params as unknown as ProgressNotification)`）：TS 只做类型断言，
/// 不做任何规范化，因此未知键、非数字的 `total`/`message` 以及原始键序都会原样到达回调。
/// 需要类型化视图时用 [`crate::protocol_types::ProgressNotification::from_value`]。
///
/// TS 的异常会被 `handleProgress` 捕获后交给 `emitError`；Rust 用 `Result` 表达"抛了"。
pub type ProgressCallback = Arc<dyn Fn(&Value) -> Result<(), McpTransportError> + Send + Sync>;

/// `McpRequestOptions`。
///
/// 每次请求的可选参数。未给出 `timeout_ms` 时，根据方法使用普通或工具请求的超时预算。
/// `signal`/`signal_reason`/`on_progress` 没有客户端级
/// 默认值，未给出时保持 `None`。
///
/// - `signal`：取消令牌；已取消的令牌会让请求在**分配 id 之前**失败（不消耗 id）。
/// - `signal_reason`：参与 `notifications/cancelled` 的 `reason` 字符串（`None` 与
///   `Some(null)` 含义不同，见字段文档）。
/// - `timeout_ms`：单次请求的等待时长；进度通知按同一等待时长重置截止时间。正值截断到整毫秒，
///   范围限制在 1 至 2,147,483,647 ms。非有限值或非正值禁用请求定时器。
/// - `on_progress`：进度回调，`Arc` 共享；分页请求的每一页复用同一份选项。
///
/// `Clone` 是浅拷贝：`CancellationToken` 与回调 `Arc` 都与原值共享同一个底层对象。
#[derive(Clone, Default)]
pub struct McpRequestOptions {
    /// `signal`：请求取消令牌。
    pub signal: Option<CancellationToken>,
    /// `signal.reason`（TS 的 `AbortSignal.reason`）。
    ///
    /// `None` 表示"没有 reason"——对应用户代码里的裸 `abort()`：V8 会填入一个 `DOMException`，
    /// 取消通知里的字符串是 `"AbortError: This operation was aborted"`（§13.5）。
    /// `Some(Value::Null)` → `"Aborted"`；其余值按 `String(value)` 书写（`""` 会让通知省略
    /// `reason` 键，但保留 `requestId`）。
    pub signal_reason: Option<Value>,
    /// `timeoutMs`（缺省使用对应方法的超时预算）。
    pub timeout_ms: Option<f64>,
    /// `onProgress`。
    pub on_progress: Option<ProgressCallback>,
}

impl McpRequestOptions {
    /// 空选项（`{}`）。
    pub fn new() -> Self {
        McpRequestOptions::default()
    }

    /// 设置 `signal`（附 `reason` 时用 [`Self::with_signal_reason`]）。
    pub fn with_signal(mut self, signal: CancellationToken) -> Self {
        self.signal = Some(signal);
        self
    }

    /// 设置 `signal` 与 `signal.reason`。
    pub fn with_signal_reason(mut self, signal: CancellationToken, reason: Value) -> Self {
        self.signal = Some(signal);
        self.signal_reason = Some(reason);
        self
    }

    /// 设置 `timeoutMs`。
    pub fn with_timeout_ms(mut self, timeout_ms: f64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    /// 设置 `onProgress`。
    pub fn with_on_progress(mut self, on_progress: ProgressCallback) -> Self {
        self.on_progress = Some(on_progress);
        self
    }
}

impl std::fmt::Debug for McpRequestOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpRequestOptions")
            .field("signal", &self.signal)
            .field("signal_reason", &self.signal_reason)
            .field("timeout_ms", &self.timeout_ms)
            .field("on_progress", &self.on_progress.as_ref().map(|_| ".."))
            .finish()
    }
}

/// 服务端 → 客户端的请求处理上下文（TS：`{ signal: AbortSignal }`）。
///
/// handler 用它感知取消：`signal` 在服务端发来 `notifications/cancelled` 或客户端关闭时被
/// 取消，`reason` 是那次取消的原因（JSON 值）。客户端只翻转令牌，不会强制中止 handler；
/// 长任务需要自己监听 [`RequestContext::signal`] 退出。
#[derive(Clone)]
pub struct RequestContext {
    pub(super) signal: CancellationToken,
    pub(super) reason: Arc<Mutex<Option<Value>>>,
}

impl RequestContext {
    /// `context.signal`。
    pub fn signal(&self) -> &CancellationToken {
        &self.signal
    }

    /// `context.signal.reason`（`notifications/cancelled` 携带的值；未取消为 `None`）。
    ///
    /// 客户端关闭导致的取消用 `{"name": <错误名>, "message": <错误消息>}` 表示。
    /// 服务端发来的 `notifications/cancelled` 没带 `reason` 时，值是
    /// `{"name":"AbortError","message":"This operation was aborted"}`；显式 `reason: null`
    /// 则原样是 `null`。只有第一次取消会写入，后续取消不改变它。
    pub fn reason(&self) -> Option<Value> {
        self.reason
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl std::fmt::Debug for RequestContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestContext")
            .field("cancelled", &self.signal.is_cancelled())
            .field("reason", &self.reason())
            .finish()
    }
}

impl McpClient {
    /// `options`（冻结的浅拷贝；Rust 侧是不可变字段，等价）。
    pub fn options(&self) -> &McpClientOptions {
        &self.inner.options
    }
}
