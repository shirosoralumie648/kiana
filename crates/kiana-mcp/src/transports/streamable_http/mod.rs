//! `transports/streamable-http.ts`：SSE 解析器 + `StreamableHttpTransport`。
//!
//! 源：`packages/mcp/src/transports/streamable-http.ts`（`docs/wiki/reference/spec/telemetry-mcp.md` §17、§20.2、
//! §25 第 8–11 条、§27.3、§30.7/13/14/19/28/29）。
//!
//! # 结构
//!
//! - [`consume_sse_stream`]：WHATWG SSE 子集解析器，**手写**（不能用 `eventsource-stream` 之类）：
//!   按字节限制事件大小、记录完整事件块的恢复点，并丢弃 EOF 前未结束的事件块。
//! - [`StreamableHttpTransport`]：MCP Streamable HTTP 传输。POST 一个 JSON-RPC 消息，在
//!   `application/json` / `text/event-stream` / 202/204 / 其他之间分类；打开服务端→客户端的
//!   GET SSE 流并按指数退避重连（§17.4–§17.12）。默认在初始化发现服务不支持 Streamable HTTP
//!   时，退回 `2024-11-05` HTTP+SSE，通过同一配置 URL 建立 GET 流并接收 POST 端点。
//!
//! # 与 TS 的映射（被迫偏差与已记录偏差）
//!
//! - TS 的三个错误类 `McpHttpError` / `McpAuthRequiredError` / `McpSessionExpiredError` 由统一
//!   错误信封 [`McpTransportError`] 表达（`name()` 逐字返回三个类名，`status()`/`body()`/
//!   `www_authenticate()` 返回对应字段；见 `auth_provider` 模块文档）。这里把它们定义成类型
//!   别名，保住 §19.2 的包根导出名；构造走 `McpTransportError::{http, auth_required,
//!   session_expired}`。
//! - `ReadableStream<Uint8Array>` → [`crate::auth_provider::FetchByteStream`]；`TextDecoder` 的流式 UTF-8 解码在这里
//!   手写（`Utf8Decoder`：复刻 Node 的 UTF-8 fast path，包括它那条"补齐跨 chunk 多字节序列
//!   的调用里连带丢掉紧随其后的 BOM"的规则——朴素实现会保留那个 BOM，进而改变
//!   `Buffer.byteLength(buffered)` 的超限判定；见 `Utf8Decoder` 的文档与
//!   `tests/fixtures/decoder_vectors.json`）。
//! - `contentType()` 的 `trim()`/`toLowerCase()` 用 **JS 的**集合（`content_type`）：JS 的
//!   `trim` 含 U+FEFF、不含 U+0085，而 `str::trim()` 相反；头值落在 latin1 域，`toLowerCase`
//!   会把 `À`–`Þ` 也小写。裸 0x85 字节（undici 按 latin1 解码）因此有一条可观测的分支。
//! - 无体状态的 JSON 答复返回 `SyntaxError`，附带 HTTP 状态和请求方法。205 是唯一走得到
//!   的无体状态（202/204 先被自己的分支拦截），见 `response_has_body`。
//! - `buildHeaders` 的 `if (this.protocolVersion)`：空串在 JS 里是假值，`MCP-Protocol-Version`
//!   **不**发。
//! - `needsAuthorization` 的正则用 **JS 的 `\s`**（`insufficient_scope_challenge`）：JS 含
//!   U+FEFF、不含 U+0085；Rust `regex` 的 `\s` 正好相反，裸 0x85 字节会让后者多匹配一次。
//! - TS 的 `finally { reader.releaseLock() }` 在 Rust 里没有等价物：消费失败时**丢弃**流即取消
//!   底层交换（§30.29 已要求文档化）。TS 不 cancel 底层流，因此服务器可能看到连接提前断开。
//! - `AbortSignal` → [`CancellationToken`]（§4.2）：`send` 的调用方 signal 只决定「是否还派发」，
//!   出站 `fetch` 用 transport 自己的令牌（只有 `close()` 中止）。Node 里 abort 会取消响应体读取，
//!   因此 [`ConsumeSseOptions::cancel`] 把 transport 令牌交给解析器，`close()` 时读循环立即结束。
//! - `fetch` **不带接收者**：`Arc<dyn McpFetch>` 天然没有 `this`（§30.19 / 测试
//!   `calls fetch without a receiver`）。
//! - `options.authProvider?.onUnauthorized?.`：TS 的 `onUnauthorized` 是可选成员，缺省时 401 直接
//!   返回、**不**重试。Rust 的 `on_unauthorized` 有 no-op 缺省实现，光看行为分不出「没实现」与
//!   「实现了但什么都不做」，因此 [`AuthProvider`] 增加判别方法 `has_on_unauthorized()`（缺省
//!   `false`）：传输只在它为 `true` 时才把 401/403 交给 provider 并重试一次，与 TS 的
//!   `!onUnauthorized` 分支行为一致（`tests/streamable_http.rs` 的
//!   `does_not_retry_a_401_when_the_provider_has_no_on_unauthorized_handler` 覆盖）。
//!   实现 `on_unauthorized` 的类型必须同时覆盖 `has_on_unauthorized` 返回 `true`。
//! - **401/403 响应体的读取失败被吞掉**：TS 把活的 `Response` 交给 `onUnauthorized`
//!   （provider 读体时才会看到流错误；`discard` 只 `cancel()` 体，不读）。Rust 的
//!   [`UnauthorizedContext::body`](crate::auth_provider::UnauthorizedContext::body) 是 §12 冻结的 `Vec<u8>`（已 drain），没有错误通道，因此
//!   传输在调用 provider **之前**读取体；读取失败（连接中断、超时、`close()` 取消）退化成空
//!   `Vec<u8>`，provider 看到的是空体而不是流错误。本仓库的 `onUnauthorized` 实现只读头，
//!   该差异不可观察（`tests/streamable_http.rs` 的
//!   `a_failed_401_body_read_becomes_an_empty_unauthorized_context_body` 钉住行为）。
//! - 两个 `setTimeout` 语义点：退避等待用 `tokio::select!` 与 transport 令牌（没有 `unref`）；
//!   `close()` 的 DELETE 用 `FetchInit::timeout`（`AbortSignal.timeout(1000)`）。
//!
//! # 公开面
//!
//! 包根导出（§19.2、`index.rs`）：[`StreamableHttpTransport`]、[`StreamableHttpTransportOptions`]、
//! [`McpHttpError`]、[`McpAuthRequiredError`]、[`McpSessionExpiredError`]。
//! 模块内 `pub` 但**不**进包根（§30.1）：[`consume_sse_stream`]、[`SseEvent`]、
//! [`ConsumeSseOptions`]、[`StreamableHttpReconnectOptions`] 与五个常量。
//!
//! # 使用位置
//!
//! 本类型主要通过 [`McpTransport`] trait 被上层使用：[`crate::client::McpClient`] 持有的是
//! `Arc<dyn McpTransport>`，因此 `StreamableHttpTransport` 与 stdio/in-memory 传输可以互换。
//! crate 外可以直接 `new` 后包成 `Arc<dyn McpTransport>`（`kiana-extensions::builtins` 的 MCP
//! runtime 就是这样按配置构造它的）。单元测试在 `tests/streamable_http.rs`，它用测试内的最小
//! 握手辅助替代 `McpClient` 的那一层。
//!
//! # 一次调用的生命周期
//!
//! 1. [`StreamableHttpTransport::new`]：只解析 URL 并选定 `fetch`（缺省是全局共享的
//!    [`crate::auth_provider::ReqwestFetch`]）；不做任何网络 IO。
//! 2. `start()`：置位 `started`。显式使用遗留 HTTP+SSE 时也会打开 GET 流获取 POST 端点。重复调用报
//!    `MCP Streamable HTTP transport already started`；**已经 start 过、随后 close** 的实例
//!    再调用也报这一条（实现先查 `started` 再查 `closed`）。从未 start 过就先 `close()` 的
//!    实例则返回 `McpConnectionClosedError`（消息 `MCP connection closed`），因为此时
//!    `started` 仍为 `false`（`tests/streamable_http.rs` 的
//!    `start_and_send_failures_use_the_typescript_messages` 只覆盖了前一种顺序）。
//! 3. `send()`：POST 一条消息。`authorized_fetch` 负责取 token、加 `Authorization`，并在
//!    401 / `insufficient_scope` 403 时交给提供方后重试一次；返回后由 `check_response`
//!    把非 2xx 分类成三种 HTTP 错误，再由 `capture_session` 记录 `Mcp-Session-Id`。
//! 4. 非请求消息（通知/响应）只等确认并丢弃体。`notifications/initialized` 之后打开
//!    服务端→客户端的 GET 流（每个会话至多一次）。由客户端管理的会话在发布其状态后打开 GET 流。
//! 5. 请求消息按 `Content-Type` 分派：`application/json` 解析后逐条派发；
//!    `text/event-stream` 交给后台任务读取（`send` 立即返回）；其余类型报
//!    `Unsupported MCP response content type`。
//! 6. `close()`：置 `closed`、取消 transport 令牌（中止在途 `fetch` 与 SSE 读循环）；已建立
//!    会话时用**最近一次请求记录的 token** 发一个 1 秒超时的 DELETE，最后 `emit_close`
//!    （每个实例至多一次）。DELETE 的失败被忽略——服务器上的会话本来也会过期。
//!
//! # 状态与并发
//!
//! - 全部运行期状态在 `Arc<TransportInner>` 里；GET 流与每个请求的响应流读取任务各自克隆
//!   这个 `Arc`。关闭或丢弃 [`StreamableHttpTransport`] 时取消后台任务。GET 收到 405 即停止
//!   此流的重连；已建立会话收到 GET 404 时，通知客户端关闭过期连接。
//! - `started`/`closed`/`get_stream_started` 是 `AtomicBool`，本文件统一用 `SeqCst` 读写；
//!   `session_id`/`protocol_version`/`last_token` 是 `Mutex<Option<String>>`。所有取锁点都
//!   对中毒做了降级（读成 `None`、跳过更新或退出重连循环）：锁中毒不会在这里 panic。
//! - `authorized_fetch` 的每次尝试都用 transport 令牌作为 `FetchInit` 的取消信号；
//!   `send` 调用方传的 `signal` 只在每次派发**之前**检查，不会中止已经发出的交换。
//! - 并发 `send` 会各自读 token 并写 `last_token`（后写者生效）；`close()` 读到的就是最后
//!   写入的那个值，因此 DELETE 携带的未必是每个请求自己的 token。
//!
//! # 错误传播
//!
//! `start`/`send`/`close` 把错误返回给调用方；后台任务（GET 流、响应流）没有调用方，走两条
//! 路：可报告的错误（连接失败、SSE 解析失败等）经 `TransportEvents::emit_error` 交给监听器，
//! 请求级失败则合成一个 `-32603` 的 JSON-RPC 错误响应经 `emit_message` 发出（见
//! `consume_response_stream`）。是否重连由
//! [`McpTransportError::is_retryable`] 判定：瞬时 HTTP 状态（408/429/5xx）、`TypeError`
//! （网络失败）与 `E*`/`UND_ERR_*` 码可重试。GET 流发生终结错误时发出错误并关闭传输；
//! 响应流无法续传时合成错误响应，结束请求方的等待。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{AuthProvider, McpFetch, McpTransportError};
use crate::jsonrpc::parse_json_rpc_message;
use crate::transports::{
    McpTransport, McpTransportCloseListener, McpTransportErrorListener,
    McpTransportMessageListener, McpTransportSendOptions, Subscription, TransportEvents,
};

mod http;
mod legacy;
mod send;
mod sse;
mod streams;
mod utf8;

pub use sse::{
    ConsumeSseOptions, SseEvent, SseEventHandler, SseIdHandler, SseRetryHandler, consume_sse_stream,
};

/// `MAX_ERROR_BODY_BYTES = 8 * 1024`：`checkResponse` 保留的错误体上限（UTF-16 代码单元）。
///
/// 截断发生在构造 [`McpTransportError`] **之前**，因此错误对象的 [`McpTransportError::body`]
/// 已经是至多 8192 个单元的文本（构造器本身不截断，见该方法的文档）。它只约束错误对象；
/// `describe_http_failure` 的消息摘要另有一个更短的上限 [`ERROR_MESSAGE_BODY_CHARS`]。
pub const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

/// `ERROR_MESSAGE_BODY_CHARS = 500`：`describeHttpFailure` 摘要的字符数上限。
///
/// 超限时保留前 497 个 UTF-16 代码单元再拼 `...`（`500 - 3`，按 JS `slice` 的语义；截断点
/// 落在代理对中间时补一个 U+FFFD，见 `utf16_prefix`）。它只影响错误消息里 `: ` 之后的
/// 摘要，不影响 [`McpTransportError::body`]（后者由 [`MAX_ERROR_BODY_BYTES`] 限制）。
pub const ERROR_MESSAGE_BODY_CHARS: usize = 500;

/// `DEFAULT_RECONNECT_INITIAL_DELAY_MS = 1_000`。
pub const DEFAULT_RECONNECT_INITIAL_DELAY_MS: u64 = 1_000;

/// `DEFAULT_RECONNECT_MAX_DELAY_MS = 30_000`。
pub const DEFAULT_RECONNECT_MAX_DELAY_MS: u64 = 30_000;

/// `DEFAULT_RECONNECT_MAX_RETRIES = 5`。
pub const DEFAULT_RECONNECT_MAX_RETRIES: u32 = 5;

/// `McpHttpError`：带 HTTP 状态与响应体摘录的错误（信封 [`McpTransportError`] 的别名）。
///
/// TS 的类在骨架里统一成 [`McpTransportError`]（`name() == "McpHttpError"`、`status()`/`body()`
/// 返回字段）。保留别名是为了让 `index.rs` 的再导出名与 §19.2 保持一致。
///
/// 三个别名指向同一个 Rust 类型，类型系统不区分它们；判别靠 `name()` 或
/// [`McpTransportError::is_auth_required`] / [`McpTransportError::is_session_expired`]。
pub type McpHttpError = McpTransportError;

/// `McpAuthRequiredError`：401（`name() == "McpAuthRequiredError"`、`status()` 为 401、
/// `www_authenticate()` 来自响应头）。
pub type McpAuthRequiredError = McpTransportError;

/// `McpSessionExpiredError`：已建立会话的 404（`name() == "McpSessionExpiredError"`、`status()` 为 404）。
pub type McpSessionExpiredError = McpTransportError;

/// `StreamableHttpReconnectOptions`。
///
/// 只影响**断流之后**的重连，首个 POST/GET 请求不受影响。GET 流与带事件 id 的响应流共用
/// 这组参数；`max_retries` 限制连续无进展的重连次数。服务器给出的 `retry:` 优先于
/// 指数退避，实际等待时间限制在 100 毫秒至 60 秒。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamableHttpReconnectOptions {
    /// 首次重连前的延迟（服务器给过 `retry` 时用它）。默认 1000。
    pub initial_delay_ms: Option<u64>,
    /// 指数退避的上界。默认 30000。
    pub max_delay_ms: Option<u64>,
    /// 一条流在放弃前的连续失败次数。默认 5。
    pub max_retries: Option<u32>,
}

/// `StreamableHttpTransportOptions`。
///
/// 构造时整体移入 transport，之后可经 [`StreamableHttpTransport::options`] 读回。只有 `url`
/// 必填，并在构造传输时校验为含主机的绝对 HTTP(S) URL。缺省语义：
/// `fetch` → 全局共享的 [`crate::auth_provider::ReqwestFetch`]；`open_get_stream` 只有显式
/// `Some(false)` 才关闭（`None` 等同开启）；`max_message_bytes` → 16 MiB；
/// `auth_provider` → 不发 `Authorization`、401 不重试；`reconnect`
/// → 三个 `DEFAULT_RECONNECT_*` 常量。
#[derive(Clone, Default)]
pub struct StreamableHttpTransportOptions {
    /// MCP 服务的绝对 HTTP 或 HTTPS 地址。
    pub url: String,
    /// 每个请求都带的头（按 WHATWG `Headers` 语义规范化）。
    pub headers: Option<Vec<(String, String)>>,
    /// `fetch?: McpFetch`；`None` → [`crate::auth_provider::ReqwestFetch`]。
    pub fetch: Option<Arc<dyn McpFetch>>,
    /// 初始化后打开服务端→客户端的 GET 流。默认 `true`。
    pub open_get_stream: Option<bool>,
    /// SSE 事件和 JSON 响应体的字节上限（默认 16 MiB）。
    pub max_message_bytes: Option<usize>,
    /// 提供 bearer token 并在 401 后刷新。
    pub auth_provider: Option<Arc<dyn AuthProvider>>,
    /// 断掉的 SSE 流（GET 流与带事件 id 的响应流）的重连参数。
    pub reconnect: Option<StreamableHttpReconnectOptions>,
}

impl std::fmt::Debug for StreamableHttpTransportOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamableHttpTransportOptions")
            .field("url", &self.url)
            .field("header_count", &self.headers.as_ref().map(Vec::len))
            .field("fetch", &self.fetch.is_some())
            .field("open_get_stream", &self.open_get_stream)
            .field("max_message_bytes", &self.max_message_bytes)
            .field("auth_provider", &self.auth_provider.is_some())
            .field("reconnect", &self.reconnect)
            .finish()
    }
}

// ---------------------------------------------------------------------------
// 传输
// ---------------------------------------------------------------------------

/// `StreamableHttpTransport`：MCP Streamable HTTP 传输（§17.3–§17.12）。
///
/// 内部状态放在 [`Arc`] 里：SSE 消费与 GET 流重连要在后台任务里继续运行（TS 的
/// `void this.consumeResponseStream(...)` / `void this.runGetStream()`），因此后台任务持有
/// 同一个 `Arc`，`close()` 通过 transport 令牌让它们退出。
pub struct StreamableHttpTransport {
    inner: Arc<TransportInner>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpMode {
    Auto,
    Streamable,
    Legacy,
}

impl Drop for StreamableHttpTransport {
    fn drop(&mut self) {
        self.inner.begin_close();
    }
}

impl std::fmt::Debug for StreamableHttpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamableHttpTransport")
            .field("url", &self.inner.url.as_str())
            .field("session_id", &self.session_id())
            .field("started", &self.inner.started.load(Ordering::SeqCst))
            .field("closed", &self.inner.is_closed())
            .finish()
    }
}

struct TransportInner {
    /// 监听器表：`McpTransport` 的 `on_*` 委托给它，后台任务也通过它派发消息/错误。
    events: TransportEvents,
    /// `new()` 解析后的 URL；所有请求（含 `close()` 的 DELETE）都发往这里。
    url: Url,
    /// 构造时传入的选项。`options.url` 保留原字符串，运行期只用上面解析后的 `url`。
    options: StreamableHttpTransportOptions,
    /// 解析后的 `fetch`：注入的实现，或全局共享的缺省实现。
    fetch: Arc<dyn McpFetch>,
    /// `controller`：`close()` 时中止 `authorized_fetch` 在途的请求（TS 的 `AbortController`）。
    /// `close()` 自己的 DELETE 不用它——那个请求只带 1 秒超时。
    controller: CancellationToken,
    /// `start()` 是否已调用；`send()` 要求它为 `true` 且 `closed` 为 `false`。
    started: AtomicBool,
    /// `close()` 是否已调用：`send()` 拒绝、后台循环退出、`close()` 幂等。
    closed: AtomicBool,
    mode: HttpMode,
    recover_sessions: AtomicBool,
    session: Mutex<Arc<HttpSession>>,
    /// 最近一次请求的 token：`close()` 复用它，而不是再问认证提供方（§17.5 / #10565）。
    last_token: Mutex<Option<String>>,
}

/// Old exchanges retain their original session slot and cannot write to a replacement session.
struct HttpSession {
    cancel: CancellationToken,
    expired: Mutex<Option<McpTransportError>>,
    session_id: Mutex<Option<String>>,
    protocol_version: Mutex<Option<String>>,
    get_stream_started: AtomicBool,
    legacy_endpoint: OnceCell<Url>,
}

impl HttpSession {
    fn new(controller: &CancellationToken) -> Self {
        Self {
            cancel: controller.child_token(),
            expired: Mutex::new(None),
            session_id: Mutex::new(None),
            protocol_version: Mutex::new(None),
            get_stream_started: AtomicBool::new(false),
            legacy_endpoint: OnceCell::new(),
        }
    }

    fn session_id(&self) -> Option<String> {
        self.session_id.lock().ok().and_then(|id| id.clone())
    }

    fn cancellation_error(&self) -> McpTransportError {
        self.expired
            .lock()
            .ok()
            .and_then(|reason| reason.clone())
            .unwrap_or_else(connection_closed)
    }
}

impl StreamableHttpTransport {
    /// Validate the URL and try Streamable HTTP first, with legacy HTTP+SSE fallback on initialize.
    pub fn new(options: StreamableHttpTransportOptions) -> Result<Self, McpTransportError> {
        Self::new_with_mode(options, HttpMode::Auto)
    }

    /// Connect using Streamable HTTP only.
    pub fn new_streamable_only(
        options: StreamableHttpTransportOptions,
    ) -> Result<Self, McpTransportError> {
        Self::new_with_mode(options, HttpMode::Streamable)
    }

    /// Connect directly to a 2024-11-05 HTTP+SSE GET endpoint.
    pub fn new_legacy_sse(
        options: StreamableHttpTransportOptions,
    ) -> Result<Self, McpTransportError> {
        Self::new_with_mode(options, HttpMode::Legacy)
    }

    fn new_with_mode(
        options: StreamableHttpTransportOptions,
        mode: HttpMode,
    ) -> Result<Self, McpTransportError> {
        let url = parse_server_url(&options.url)?;
        let fetch = match &options.fetch {
            Some(fetch) => Arc::clone(fetch),
            None => default_fetch(),
        };
        let controller = CancellationToken::new();
        let session = Mutex::new(Arc::new(HttpSession::new(&controller)));
        Ok(StreamableHttpTransport {
            inner: Arc::new(TransportInner {
                events: TransportEvents::new(),
                url,
                options,
                fetch,
                controller,
                started: AtomicBool::new(false),
                closed: AtomicBool::new(false),
                mode,
                recover_sessions: AtomicBool::new(false),
                session,
                last_token: Mutex::new(None),
            }),
        })
    }

    /// `get sessionId()`：最近一次响应捕获的 `Mcp-Session-Id`。
    pub fn session_id(&self) -> Option<String> {
        self.inner.session().session_id()
    }

    /// `this.url`。
    pub fn url(&self) -> &Url {
        &self.inner.url
    }

    /// `this.options`（冻结的浅拷贝的等价物）。
    pub fn options(&self) -> &StreamableHttpTransportOptions {
        &self.inner.options
    }

    /// 共享的 `TransportEvents`（注册监听器的入口；[`McpTransport`] 的同名方法委托给它）。
    pub fn events(&self) -> &TransportEvents {
        &self.inner.events
    }
}

fn parse_server_url(input: &str) -> Result<Url, McpTransportError> {
    let input = input.trim();
    let (scheme, rest) = input.split_once("://").unwrap_or_default();
    let is_http = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    if !is_http {
        // Only show bare hostname-like values. An invalid endpoint can contain credentials,
        // query tokens, or other secrets that we cannot reliably parse out of the raw text.
        let host_hint = if input.len() <= 253
            && input.contains('.')
            && input
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            format!(" for MCP host {input:?}")
        } else {
            " for the MCP server".to_owned()
        };
        return Err(McpTransportError::network(format!(
            "Invalid URL{host_hint}. Streamable HTTP requires an absolute HTTP(S) address. \
             Enter the full endpoint starting with https:// or http://."
        )));
    }
    // `Url::parse` also accepts forms such as `https:///example.com` and can silently strip tabs.
    if rest.is_empty()
        || rest.starts_with(['/', '?', '#'])
        || input.contains(['\\', '\r', '\n', '\t'])
    {
        return Err(invalid_server_host());
    }
    Url::parse(input).map_err(|_| invalid_server_host())
}

fn invalid_server_host() -> McpTransportError {
    McpTransportError::network(
        "Invalid URL for the MCP server. Check the host, port, and syntax of the configured HTTP(S) address. \
         Enter the complete endpoint, for example https://mcp.example.com/mcp.",
    )
}

/// 缺省 `fetch`：与 TS 的 `globalThis.fetch` 一样由所有 transport 共享。
fn default_fetch() -> Arc<dyn McpFetch> {
    static DEFAULT: std::sync::OnceLock<Arc<dyn McpFetch>> = std::sync::OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| Arc::new(crate::auth_provider::ReqwestFetch::new())))
}

/// `new Error("MCP Streamable HTTP transport already started")` 等的共用构造。
fn error(message: impl Into<String>) -> McpTransportError {
    McpTransportError::new(message)
}

/// `new McpConnectionClosedError()`。
fn connection_closed() -> McpTransportError {
    McpTransportError::from(crate::jsonrpc::McpError::connection_closed())
}

#[async_trait::async_trait]
impl McpTransport for StreamableHttpTransport {
    /// `start()`：置位 `started`，并在显式遗留模式中打开 GET 流。重复调用，以及**已经 start 过、随后
    /// close** 的实例上的调用，都返回 `MCP Streamable HTTP transport already started`
    /// （先查 `started` 再查 `closed`）。从未 start 过就先 `close()` 的实例则返回
    /// `McpConnectionClosedError`（消息 `MCP connection closed`），因为此时 `started`
    /// 仍为 `false`。
    async fn start(&self) -> Result<(), McpTransportError> {
        let inner = &self.inner;
        if inner.started.load(Ordering::SeqCst) {
            return Err(error("MCP Streamable HTTP transport already started"));
        }
        if inner.closed.load(Ordering::SeqCst) {
            return Err(connection_closed());
        }
        if inner.started.swap(true, Ordering::SeqCst) {
            return Err(error("MCP Streamable HTTP transport already started"));
        }
        if inner.mode == HttpMode::Legacy {
            inner.open_legacy_endpoint(&inner.session(), None).await?;
        }
        Ok(())
    }

    async fn send(
        &self,
        message: Value,
        options: McpTransportSendOptions,
    ) -> Result<(), McpTransportError> {
        self.inner.send(message, options.signal).await
    }

    async fn close(&self) -> Result<(), McpTransportError> {
        self.inner.close().await
    }

    fn on_message(&self, listener: McpTransportMessageListener) -> Subscription {
        self.inner
            .events
            .on_message(move |message| listener(message))
    }

    fn on_error(&self, listener: McpTransportErrorListener) -> Subscription {
        self.inner.events.on_error(move |error| listener(error))
    }

    fn on_close(&self, listener: McpTransportCloseListener) -> Subscription {
        self.inner.events.on_close(move || listener())
    }

    /// `setProtocolVersion(version)`：记录版本，后续请求带 `MCP-Protocol-Version`；空串等价于
    /// 未设置（`build_headers` 按 JS 的假值规则跳过）。
    fn set_protocol_version(&self, version: &str) {
        if let Ok(mut slot) = self.inner.session().protocol_version.lock() {
            *slot = Some(version.to_owned());
        }
    }

    fn transport_mode(&self) -> &'static str {
        if self.inner.mode == HttpMode::Legacy {
            "legacy-sse"
        } else if self.inner.session().legacy_endpoint.get().is_some() {
            "legacy-sse (fallback)"
        } else {
            "streamable-http"
        }
    }

    fn session_id(&self) -> Option<String> {
        self.session_id()
    }

    fn enable_session_recovery(&self) -> bool {
        if self.inner.mode == HttpMode::Legacy {
            return false;
        }
        self.inner.recover_sessions.store(true, Ordering::SeqCst);
        true
    }

    fn session_initialized(&self) {
        let inner = &self.inner;
        let session = inner.session();
        if inner.manages_sessions() && session.legacy_endpoint.get().is_none() {
            inner.start_get_stream(&session);
        }
    }

    async fn reset_expired_session(&self) -> Result<(), McpTransportError> {
        if self.inner.is_closed() {
            return Err(connection_closed());
        }
        let mut session = self
            .inner
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session.cancel.cancel();
        *session = Arc::new(HttpSession::new(&self.inner.controller));
        Ok(())
    }
}

impl TransportInner {
    fn begin_close(&self) -> bool {
        if self.closed.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.controller.cancel();
        true
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn session(&self) -> Arc<HttpSession> {
        Arc::clone(
            &self
                .session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn manages_sessions(&self) -> bool {
        self.recover_sessions.load(Ordering::SeqCst)
    }
}

/// `parseJsonRpcMessage(value)` 的判定（失败即 `McpError(invalidRequest)`）。
///
/// 调用点决定错误如何传播：`send` 的 JSON 分支用 `?` 中止整个响应（后面的数组项不再派发）；
/// `consume_sse` 则 `emit_error` 后丢弃这一条并继续读流。
fn parse_json_rpc_message_value(value: &Value) -> Result<(), crate::jsonrpc::McpError> {
    parse_json_rpc_message(value).map(|_| ())
}

#[cfg(test)]
mod tests;
