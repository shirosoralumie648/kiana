//! Loopback HTTP listener for browser-based MCP OAuth authorization.
//!
//! Each browser request runs in its own connection task. The listener binds a
//! loopback address before publishing its redirect URL, so the selected port is
//! never released between selection and use. The browser receives a local HTML
//! result with no-store, no-cache and no-referrer response headers.
//!
//! The listener checks the path against its allowlist before looking up OAuth
//! state. A matching state is consumed once, whether its response succeeds or
//! contains a provider error, a missing code or an unexpected redirect path.
//! Unknown paths leave pending states intact. The pending map is shared with
//! timeout and shutdown tasks, and only the task that removes an entry can
//! resolve its waiting future.
//!
//! `close` rejects pending callbacks and stops listening. It closes idle
//! connections and waits for connections already handling a request. Dropping
//! the server instead aborts its tasks. Custom page renderers run synchronously
//! in the connection tasks.
//!
//! The HTTP parser preserves the request forms accepted by existing callers,
//! including HEAD with no body, and processes one request per connection.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::oauth::discovery::js_url;
use crate::oauth::errors::OAuthFailure;

mod binding;
mod manual;
mod page;

pub use manual::parse_pasted_callback_url;

const CACHE_AND_REFERRER_HEADERS: &str =
    "cache-control: no-store\r\npragma: no-cache\r\nreferrer-policy: no-referrer\r\n";

const LISTENER_STOPPED: &str = "The OAuth callback listener has already stopped. This sign-in attempt is no longer waiting for a browser response. Start MCP sign-in again to open a new listener.";
const PROVIDER_FAILURE: &str =
    "The OAuth provider returned an error while processing your sign-in.";

/// `OAuthCallback`：授权响应里的 `code`/`state`/`iss`。
///
/// 由 [`OAuthCallbackServer::wait_for_callback`] 在回调成功时返回；字段全部来自回调 URL 的
/// query（`state` 与注册时使用的键相同）。
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCallback {
    /// `code`：授权码。
    pub code: String,
    /// `state`：`waitForCallback` 注册的 state。
    pub state: String,
    /// `iss`：RFC 9207 的签发者（回调没带或为空串时 `None`）。
    pub iss: Option<String>,
}

impl std::fmt::Debug for OAuthCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCallback").finish_non_exhaustive()
    }
}

/// `OAuthCallbackPage`：重定向之后展示在浏览器页上的结果。
///
/// TS 是 `{ok: true} | {ok: false; message; details?}`。
///
/// 只用于渲染页面：由 `handle` 构造后交给自定义或默认的 HTML 渲染器，不参与授权逻辑
/// （等待方拿到的是 [`OAuthCallback`] 或错误）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthCallbackPage {
    /// `{ ok: true }`。
    Success,
    /// `{ ok: false, message, details? }`。
    Failure {
        /// `message`：页面主文案（逐字）。
        message: String,
        /// `details`：附加说明（例如 `error_description`）。
        ///
        /// 该值为空串时 [`OAuthCallbackPage::details`] 仍返回 `Some("")`，默认页面省略空详情。
        details: Option<String>,
    },
}

impl OAuthCallbackPage {
    /// `page.ok`。
    pub fn is_ok(&self) -> bool {
        matches!(self, OAuthCallbackPage::Success)
    }

    /// `page.ok ? undefined : page.message`。
    pub fn message(&self) -> Option<&str> {
        match self {
            OAuthCallbackPage::Success => None,
            OAuthCallbackPage::Failure { message, .. } => Some(message),
        }
    }

    /// `page.ok ? undefined : page.details`。
    ///
    /// 空串仍返回 `Some("")`，自定义渲染器可以识别提供方明确返回的空详情。
    pub fn details(&self) -> Option<&str> {
        match self {
            OAuthCallbackPage::Success => None,
            OAuthCallbackPage::Failure { details, .. } => details.as_deref(),
        }
    }
}

/// `renderPage(page)`：把结果渲染成 HTML。
///
/// 成功页、400 失败页和 404 页面都会经过它，返回值原样作为 body。服务器决定状态码、
/// HTML 内容类型、防缓存与 referrer 响应头。请求行解析失败直接返回空 body 的 400 响应。
///
/// 回调在连接任务里同步执行，不能 `.await`，也不应长时间阻塞：`close()` 要等连接任务结束。
/// 需要 `Send + Sync` 是因为它放在 `Arc<CallbackInner>` 里被多个任务共享。
pub type RenderPageFn = Arc<dyn Fn(&OAuthCallbackPage) -> String + Send + Sync>;

/// 监听参数。默认优先监听 `127.0.0.1:0`，路径为 `/callback`，使用 5 分钟超时和默认 HTML 页面。
#[derive(Clone, Default)]
pub struct OAuthCallbackServerOptions {
    /// `host`：首选监听地址，默认 `127.0.0.1`。
    pub host: Option<String>,
    /// `redirectHost`：`redirectUrl` 里的主机名（例如监听 `127.0.0.1` 但注册的是 `localhost`）。
    /// 默认使用实际绑定的回环地址。显式指定 `localhost` 时，监听器会保留可用的 IPv4 与 IPv6 端口。
    pub redirect_host: Option<String>,
    /// `port`：首选端口。未设候选端口时，`None` 与 `Some(0)` 都使用系统分配的端口。
    pub port: Option<u16>,
    /// `path`：默认 `/callback`。原样拼进 `redirectUrl`，并作为白名单的第一项与
    /// `url.path()` 精确比较（不做前缀或大小写匹配）。
    pub path: Option<String>,
    /// `extraPaths`：额外接收回调的路径（例如服务器专属的 redirect URI）。
    ///
    /// 白名单 = `path` + `extra_paths`，逐项与 `url.path()` 精确比较。
    pub extra_paths: Vec<String>,
    /// `timeoutMs`：`waitForCallback` 的超时，默认 5 分钟，限制在 1 至 2,147,483,647 毫秒。
    pub timeout_ms: Option<u64>,
    /// `renderPage`：可选的自定义 HTML 渲染器。缺省使用内置的成功和失败页面。
    pub render_page: Option<RenderPageFn>,
}

impl std::fmt::Debug for OAuthCallbackServerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCallbackServerOptions")
            .field("host", &self.host)
            .field("redirect_host", &self.redirect_host)
            .field("port", &self.port)
            .field("path", &self.path)
            .field("extra_paths", &self.extra_paths)
            .field("timeout_ms", &self.timeout_ms)
            .field("render_page", &self.render_page.is_some())
            .finish()
    }
}

/// 一个等待中的回调。
///
/// 条目被 `handle`（回调到达）、定时器任务（超时）或 `close()` 移除；**谁移除谁负责发送**
/// 结果，因此 `sender` 至多成功发送一次。
struct PendingCallback {
    /// 把结果交给 `wait_for_callback` 返回的 future（接收端可能已被丢弃，发送失败被忽略）。
    sender: oneshot::Sender<Result<OAuthCallback, OAuthFailure>>,
    /// `waitForCallback` 的期望路径；`None` 表示回调到达时不校验路径。
    path: Option<String>,
    /// 取消后对应的定时器任务立即结束；回调/`close` 移除条目时调用。
    timer: Arc<CancellationToken>,
}

/// 请求处理需要的共享状态（HTTP 服务器任务与 [`OAuthCallbackServer`] 共用）。
struct CallbackInner {
    /// `redirectUrl` 的原始字符串，供 [`OAuthCallbackServer::redirect_url`] 返回。
    redirect_url: String,
    /// `new URL(rawUrl, redirectUrl)` 的 base。
    base: Url,
    /// 路径白名单：`path` 选项 + `extra_paths`，与 `Url::path()` 精确比较。
    paths: Vec<String>,
    /// 自定义页面渲染；`None` 时用内置的 HTML 页面。
    render_page: Option<RenderPageFn>,
    /// state → 等待中的回调；加锁方式见模块文档的「等待状态机」。
    pending: Mutex<HashMap<String, PendingCallback>>,
}

impl CallbackInner {
    /// 取 pending 表的锁；忽略锁中毒（某个任务 panic 后其他任务仍能继续服务）。
    fn lock_pending(&self) -> MutexGuard<'_, HashMap<String, PendingCallback>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn take_pending_attempt(
        &self,
        state: &str,
        timer: &Arc<CancellationToken>,
    ) -> Option<PendingCallback> {
        let mut pending = self.lock_pending();
        let entry = pending.get(state)?;
        if Arc::ptr_eq(&entry.timer, timer) {
            pending.remove(state)
        } else {
            None
        }
    }
}

/// 正在处理的连接（`close()` 要等它们结束，Node 19+ 的 `server.close()` 语义）。
///
/// 句柄只在 `spawn` 时顺手清理已结束的，所以表里可能留着早已完成的任务；`close()` 对它们
/// `await` 会立即返回。`Drop` 对全部句柄 `abort`（对已结束的无害）。
#[derive(Default)]
struct ConnectionTracker {
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl ConnectionTracker {
    fn lock(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 启动一个连接任务并登记；顺手清理已结束的句柄。
    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        let handle = tokio::spawn(future);
        let mut tasks = self.lock();
        tasks.retain(|task| !task.is_finished());
        tasks.push(handle);
    }
}

/// 回环 OAuth 回调服务器（`oauth/callback.ts#OAuthCallbackServer`）。
///
/// 生命周期：`listen` 绑定并启动 accept 任务 → [`OAuthCallbackServer::wait_for_callback`] 注册
/// 期待的 state → 授权完成后 [`OAuthCallbackServer::close`]（或让对象 `Drop`）。所有方法都取
/// `&self`，可变状态放在 `Mutex` 与取消令牌里，共享状态用 `Arc` 交给后台任务，因此可以从多个
/// 任务同时调用。
///
/// `close()` 归还的是“监听任务”而不是对象本身：对象仍然可用，第二次 `close()` 返回 `Err`。
pub struct OAuthCallbackServer {
    /// 与 accept / 连接 / 定时器任务共享的配置与 pending 表。
    inner: Arc<CallbackInner>,
    /// `waitForCallback` 的有界超时。
    timeout_ms: u64,
    /// 取消后 accept 循环退出、空闲连接被关闭；`close` 与 `Drop` 都会取消它。
    shutdown: CancellationToken,
    /// accept 任务句柄：`close` 取走并等待，`Drop` 取走并 `abort`。
    accept_task: Mutex<Option<JoinHandle<()>>>,
    /// 已登记连接任务的句柄，`close` 逐个等待、`Drop` 逐个 `abort`。
    connections: Arc<ConnectionTracker>,
}

impl OAuthCallbackServer {
    /// Start the listener on the specified port, or use a system-assigned port.
    /// A fixed port is honored for providers with a registered redirect URI.
    pub async fn listen(options: OAuthCallbackServerOptions) -> Result<Self, OAuthFailure> {
        Self::listen_with_candidate_ports(options, &[]).await
    }

    /// Try the preferred port in `options.port`, if any, followed by the ordered
    /// candidate ports. A candidate of `0` lets the system assign an available port.
    /// If no ports are specified, the system assigns a port.
    ///
    /// Each candidate is tried on the available loopback addresses before moving to
    /// the next port. An explicit `localhost` redirect reserves both available address
    /// families on the same port, so the browser can safely choose either. An explicit
    /// numeric redirect keeps its address family for registered redirect URIs.
    /// The returned redirect URL can be used immediately.
    pub async fn listen_with_candidate_ports(
        options: OAuthCallbackServerOptions,
        candidate_ports: &[u16],
    ) -> Result<Self, OAuthFailure> {
        let (listeners, port, redirect_host) = binding::bind(&options, candidate_ports).await?;
        let path = options.path.unwrap_or_else(|| "/callback".to_owned());
        let host_part = if redirect_host.contains(':') {
            format!("[{redirect_host}]")
        } else {
            redirect_host
        };
        let redirect_url = format!("http://{host_part}:{port}{path}");
        // Preserve path matching for callers with a custom redirect hostname.
        let base = js_url::parse(&redirect_url)
            .unwrap_or_else(|()| Url::parse("http://127.0.0.1/").expect("static base URL"));
        let mut paths = vec![path];
        paths.extend(options.extra_paths);
        let inner = Arc::new(CallbackInner {
            redirect_url,
            base,
            paths,
            render_page: options.render_page,
            pending: Mutex::new(HashMap::new()),
        });
        let shutdown = CancellationToken::new();
        let connections = Arc::new(ConnectionTracker::default());
        let accept = tokio::spawn(accept_loop(
            listeners,
            Arc::clone(&inner),
            shutdown.clone(),
            Arc::clone(&connections),
        ));
        Ok(OAuthCallbackServer {
            inner,
            timeout_ms: callback_timeout_ms(options.timeout_ms.unwrap_or(5 * 60_000)),
            shutdown,
            accept_task: Mutex::new(Some(accept)),
            connections,
        })
    }

    /// The browser redirect URI with the selected port and a single set of
    /// brackets around IPv6 literals.
    pub fn redirect_url(&self) -> &str {
        &self.inner.redirect_url
    }

    /// `waitForCallback(state, path?)`：等待带 `state` 的授权响应。
    ///
    /// 重复的 `state` 立即报 `OAuth state is already pending`（TS 同步 throw）。`path` 给定时，
    /// 落在另一个路径的响应会以 `The authorization response arrived on another redirect URI` 失败。
    /// 超时 `OAuth callback timed out`；[`Self::close`] 以 `OAuth callback server closed` 拒绝。
    ///
    /// 外层 `Result` 只反映**同步注册**是否成功；等待本身在返回的 future 上。丢弃 future 不会
    /// 注销 `state`——pending 条目与定时器任务会留到超时或 `close()`。
    ///
    /// `path` 只在回调到达时比较，不参与路径白名单（白名单是 `path` 选项 + `extra_paths`）。
    /// 注册会 `spawn` 一个定时器任务，因此必须在 Tokio 运行时内调用。
    pub fn wait_for_callback(
        &self,
        state: impl Into<String>,
        path: Option<String>,
    ) -> Result<impl Future<Output = Result<OAuthCallback, OAuthFailure>>, OAuthFailure> {
        let (_, callback) = self.register_callback(state.into(), path)?;
        Ok(callback)
    }

    fn register_callback(
        &self,
        state: String,
        path: Option<String>,
    ) -> Result<
        (
            Arc<CancellationToken>,
            impl Future<Output = Result<OAuthCallback, OAuthFailure>> + use<>,
        ),
        OAuthFailure,
    > {
        let (sender, receiver) = oneshot::channel();
        let timer = Arc::new(CancellationToken::new());
        {
            let mut pending = self.inner.lock_pending();
            if pending.contains_key(&state) {
                return Err(OAuthFailure::error("OAuth state is already pending"));
            }
            pending.insert(
                state.clone(),
                PendingCallback {
                    sender,
                    path,
                    timer: timer.clone(),
                },
            );
        }
        // The timer removes the pending state when the callback deadline expires.
        let inner = Arc::clone(&self.inner);
        let timeout_ms = self.timeout_ms;
        let pending_timer = Arc::clone(&timer);
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
                    let entry = inner.take_pending_attempt(&state, &pending_timer);
                    if let Some(entry) = entry {
                        let _ = entry
                            .sender
                            .send(Err(OAuthFailure::error("OAuth callback timed out")));
                    }
                }
                () = pending_timer.cancelled() => {}
            }
        });
        Ok((timer, async move {
            match receiver.await {
                Ok(result) => result,
                // 服务器对象被丢弃时 sender 消失：按 TS 的关闭文案处理。
                Err(_) => Err(OAuthFailure::error("OAuth callback server closed")),
            }
        }))
    }

    /// `close()`：以 `OAuth callback server closed` 拒绝所有 pending，然后停止服务器并等待
    /// 所有在途连接结束（Node 的 `server.close(cb)` 在全部连接结束后才回调）。
    ///
    /// 第二次调用返回错误，告知调用方监听器已关闭。
    ///
    /// 步骤：① 清空 pending，逐个取消定时器并以该文案拒绝等待方；② 取消 `shutdown`，让 accept
    /// 循环退出并等待它；③ 等待所有已登记的连接任务结束（写完响应，或因连接已关闭直接退出）。
    ///
    /// ① 先于 ②：drain 之后原先已注册的登录不会再被回调命中；之后进入 `handle` 的已知路径
    /// 请求因 state 缺失得到 400，未知路径仍 404（close 期间新注册的 state 仍可能被已接受的
    /// 连接命中）。② 取消后，一个字节都没收到的空闲连接被直接关闭、不写响应；已经收到首字节
    /// 的连接会把本次请求处理完，因此 `close()` 可能被一个慢客户端拖住。第二次调用时 accept
    /// 任务已被取走，所以返回 `Err`；在此之前它仍会（幂等地）再清空一次 pending、再取消一次
    /// `shutdown`。
    pub async fn close(&self) -> Result<(), OAuthFailure> {
        let drained: Vec<PendingCallback> = {
            let mut pending = self.inner.lock_pending();
            pending.drain().map(|(_, entry)| entry).collect()
        };
        for entry in drained {
            entry.timer.cancel();
            let _ = entry
                .sender
                .send(Err(OAuthFailure::error("OAuth callback server closed")));
        }
        self.shutdown.cancel();
        let task = {
            let mut slot = self
                .accept_task
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        match task {
            Some(task) => {
                let _ = task.await;
                // 监听循环已退出，不会再登记新连接；等所有在途连接写完响应。
                let connections: Vec<JoinHandle<()>> = self.connections.lock().drain(..).collect();
                for connection in connections {
                    let _ = connection.await;
                }
                Ok(())
            }
            None => Err(OAuthFailure::error(LISTENER_STOPPED)),
        }
    }
}

/// 丢弃时的兜底清理：不写响应、不等待，直接 `abort` accept 与连接任务。
///
/// 与 [`OAuthCallbackServer::close`] 的差别：`close` 尽力让在途请求写完响应并返回结果，`Drop`
/// 只保证后台任务不泄漏。pending 条目被清空后 sender 随之丢弃，等待方在 `receiver.await` 处
/// 得到 `Err`，被映射成 `OAuth callback server closed`（见 `wait_for_callback` 返回的 future）。
impl Drop for OAuthCallbackServer {
    fn drop(&mut self) {
        // 没有显式 close 时不留下监听任务与定时器。
        self.shutdown.cancel();
        let task = {
            let mut slot = self
                .accept_task
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        if let Some(task) = task {
            task.abort();
        }
        // 没有显式 close 时也不能留下连接任务。
        for connection in self.connections.lock().drain(..) {
            connection.abort();
        }
        let drained: Vec<PendingCallback> = {
            let mut pending = self.inner.lock_pending();
            pending.drain().map(|(_, entry)| entry).collect()
        };
        for entry in drained {
            entry.timer.cancel();
        }
    }
}

/// 接受连接；`close()` 取消令牌后退出。
///
/// 每个连接 `spawn` 一个独立任务并登记到 `ConnectionTracker`；连接之间除 `pending` 表外没有
/// 共享可变状态。`accept()` 返回的错误被忽略（不记录、不退出循环）。
async fn accept_loop(
    listeners: Vec<TcpListener>,
    inner: Arc<CallbackInner>,
    shutdown: CancellationToken,
    connections: Arc<ConnectionTracker>,
) {
    futures::future::join_all(listeners.into_iter().map(|listener| {
        accept_connections(
            listener,
            Arc::clone(&inner),
            shutdown.clone(),
            Arc::clone(&connections),
        )
    }))
    .await;
}

async fn accept_connections(
    listener: TcpListener,
    inner: Arc<CallbackInner>,
    shutdown: CancellationToken,
    connections: Arc<ConnectionTracker>,
) {
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                if let Ok((socket, _peer)) = accepted {
                    let inner = Arc::clone(&inner);
                    let shutdown = shutdown.clone();
                    connections.spawn(serve_connection(socket, inner, shutdown));
                }
            }
        }
    }
}

/// 一个请求的解析结果（只保留处理需要的部分）。
struct HttpRequestHead {
    method: String,
    target: String,
}

/// Node（llhttp）接受的 HTTP 方法 token，大小写敏感。
///
/// 列表由 Node 26 实测得出：其余 token（小写 `get`、`FOO`、`PRI`、RTSP 的 `DESCRIBE` 等）都会
/// 让 llhttp 报解析错误，Node 回 `400 Bad Request` + 空 body 且**不**调用 request handler。
/// `CONNECT` 在列表里，但 Node 的 server 没有 `connect` 监听器时直接关闭连接，也不调用 handler。
const NODE_METHODS: [&str; 35] = [
    "GET",
    "HEAD",
    "POST",
    "PUT",
    "DELETE",
    "CONNECT",
    "OPTIONS",
    "TRACE",
    "COPY",
    "LOCK",
    "MKCOL",
    "MOVE",
    "PROPFIND",
    "PROPPATCH",
    "SEARCH",
    "UNLOCK",
    "BIND",
    "REBIND",
    "UNBIND",
    "ACL",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "M-SEARCH",
    "NOTIFY",
    "SUBSCRIBE",
    "UNSUBSCRIBE",
    "PATCH",
    "PURGE",
    "MKCALENDAR",
    "LINK",
    "UNLINK",
    "SOURCE",
    "QUERY",
];

/// llhttp 接受的 HTTP 版本 token（大小写敏感）：只有这四个，`HTTP/2`、`HTTP/3.0`、
/// `HTTP/1.11`、`http/1.1` 都是解析错误。
const NODE_HTTP_VERSIONS: [&str; 4] = ["HTTP/0.9", "HTTP/1.0", "HTTP/1.1", "HTTP/2.0"];

/// 请求行的解析结果。
enum RequestLine {
    /// 交给 handler（方法与目标）。
    Request { method: String, target: String },
    /// `CONNECT`：Node 不调用 handler，直接关闭连接。
    Connect,
    /// llhttp 会拒绝：`400 Bad Request` + 空 body。
    Malformed,
}

/// 按 llhttp 的宽容度解析请求行。
///
/// 实测的 Node 26 行为：方法后允许多个空格；版本 token 可省略（HTTP/0.9 的简单请求），否则
/// 必须是 [`NODE_HTTP_VERSIONS`] 之一；目标必须是 `/`、`*` 开头的 origin-form 或
/// `字母 scheme://…` 的 absolute-form；行首空格、tab 分隔、版本后再跟一个 token 都是 400。
fn parse_request_line(line: &str) -> RequestLine {
    let Some((method, rest)) = line.split_once(' ') else {
        return RequestLine::Malformed;
    };
    // 空方法（行首空格）与 tab 分隔都会落成不匹配的 token。
    if !NODE_METHODS.contains(&method) {
        return RequestLine::Malformed;
    }
    let rest = rest.trim_start_matches(' ');
    let (target, version) = match rest.split_once(' ') {
        Some((target, version)) => (target, Some(version)),
        None => (rest, None),
    };
    if target.is_empty() {
        return RequestLine::Malformed;
    }
    // llhttp 的 `normal_url_char`：URL 只接受可打印 ASCII（0x21–0x7E）。实测 Node 26 对 URL 里
    // 的 0x01/0x7F/0x80 都回 400（`<`、`"`、`{}`、`|`、`^`、反引号、反斜杠则是合法字符）。
    if !target.chars().all(|ch| ('!'..='~').contains(&ch)) {
        return RequestLine::Malformed;
    }
    if let Some(version) = version {
        let version = version.trim_start_matches(' ');
        if !NODE_HTTP_VERSIONS.contains(&version) {
            return RequestLine::Malformed;
        }
    }
    if method == "CONNECT" {
        return RequestLine::Connect;
    }
    // llhttp 的 `s_req_spaces_before_url`：非 CONNECT 的目标只能以 `/`、`*` 或字母开头；
    // 字母开头时必须是 absolute-form，scheme 只接受字母且后面必须紧跟 `://`。Node 26 实测：
    // `hello`、`1abc`、`?x`、`%2f`、`a:b`、`http:/x`、`a+b://x`、`a1://x` 都是 400 解析错误，
    // 而 `/x`、`*`、`http://x/y`、`httpx://x/y`、`//x/y` 都能走到 handler。
    match target.as_bytes().first() {
        Some(b'/' | b'*') => {}
        Some(first) if first.is_ascii_alphabetic() => {
            let scheme_len = target.bytes().take_while(u8::is_ascii_alphabetic).count();
            if !target[scheme_len..].starts_with("://") {
                return RequestLine::Malformed;
            }
        }
        _ => return RequestLine::Malformed,
    }
    RequestLine::Request {
        method: method.to_owned(),
        target: target.to_owned(),
    }
}

/// 请求头的读取结果。
enum HeadRead {
    /// 一个可交给 handler 的请求。
    Head(HttpRequestHead),
    /// llhttp 解析失败：回 `400 Bad Request` + 空 body。
    Malformed,
    /// `CONNECT`：不回复，直接关闭连接（Node 无 `connect` 监听器）。
    Connect,
    /// 连接在请求行之前关闭，或 `close()` 关闭了空闲连接。
    ///
    /// 也用于请求头读到一半 EOF、以及头块超过 `MAX_HEAD_BYTES` 的情况；这些情况都不写响应。
    Closed,
}

/// 读一行（去掉行尾 `\r\n`/`\n`）并按 **latin1** 解码。
///
/// Node 的 HTTP parser 把请求行与请求头当作 latin1 字节序列；按字节读再用 latin1 解码意味着
/// 非 UTF-8 的请求也能得到回复（`read_line(String)` 会因非法 UTF-8 直接断开）。
async fn read_line_latin1<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    let mut bytes = Vec::new();
    if reader.read_until(b'\n', &mut bytes).await? == 0 {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(Some(bytes.iter().map(|byte| char::from(*byte)).collect()))
}

/// 读请求行与头，丢弃请求体（§30.15：body 被忽略）。
///
/// 返回 `Closed` 覆盖三种情况：连接在请求头读完之前断开（请求行或任一头行读到 EOF）、头块超过
/// `MAX_HEAD_BYTES`、以及还没收到任何字节的空闲连接被 `close()` 取消。请求行与头先按 latin1
/// 解码再校验，所以任意字节的请求都能得到确定的结果（不会因非法 UTF-8 静默断开）。
///
/// 头块读完后再把 body 读掉才返回：未读数据留在 socket 里时，内核可能用 RST 吞掉响应。
async fn read_request_head(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    shutdown: &CancellationToken,
) -> HeadRead {
    // 头块上限（Node 的默认上限是 16KB，超出时回 431；这里放宽到 64KB 并直接断开，见模块文档）。
    const MAX_HEAD_BYTES: usize = 64 * 1024;
    // body 最多读这么多字节；超过后不再读，剩余数据留在 socket 里。
    const MAX_BODY_BYTES: u64 = 16 * 1024 * 1024;

    // Node 19+ 的 `server.close()` 只关闭"一个字节都没收到"的真正空闲连接；一旦收到请求的
    // 首字节，连接就算在处理请求，close() 要等它结束（Node 26 实测：只发 `G` 也会等）。
    // 因此 shutdown 只在缓冲区为空时参与竞争，已经有字节在途就继续读完请求。
    if reader.buffer().is_empty() {
        let filled = tokio::select! {
            biased;
            () = shutdown.cancelled() => return HeadRead::Closed,
            filled = reader.fill_buf() => filled,
        };
        match filled {
            Ok(bytes) if !bytes.is_empty() => {}
            _ => return HeadRead::Closed,
        }
    }
    let Ok(Some(request_line)) = read_line_latin1(reader).await else {
        return HeadRead::Closed;
    };
    let (method, target) = match parse_request_line(&request_line) {
        RequestLine::Request { method, target } => (method, target),
        RequestLine::Connect => return HeadRead::Connect,
        RequestLine::Malformed => return HeadRead::Malformed,
    };
    // 头块大小按解码后字符串的字节数估算：每行补回被 read_line_latin1 去掉的 CRLF（+2）。
    // latin1 的 0x80–0xFF 解码后会占两个 UTF-8 字节，所以对非 ASCII 头这是偏大的估计。
    let mut head_bytes = request_line.len() + 2;
    let mut content_length = 0u64;
    let mut chunked = false;
    loop {
        let Ok(Some(line)) = read_line_latin1(reader).await else {
            return HeadRead::Closed;
        };
        head_bytes += line.len() + 2;
        if head_bytes > MAX_HEAD_BYTES {
            // 超过上限直接断开：不写响应（Node 在这一步回 431，见模块文档的已知偏差）。
            return HeadRead::Closed;
        }
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            // 没有冒号的头行被忽略而不是报 400（llhttp 会拒绝；见模块文档的已知偏差）。
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            // 头名大小写不敏感；解析失败按 0 处理——这里只关心“要不要读 body”，不影响响应。
            content_length = value.trim().parse().unwrap_or(0);
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    // 把 body 读掉再回复，避免未读数据让内核发 RST 吞掉响应。
    // chunked 与 content-length 同时出现时按 chunked 读（分支顺序）；读 body 的错误一律忽略，
    // body 内容不参与处理，连接随后就会关闭。
    if chunked {
        let _ = drain_chunked_body(reader, MAX_BODY_BYTES).await;
    } else if content_length > 0 && content_length <= MAX_BODY_BYTES {
        let mut sink = Vec::new();
        let _ = reader.take(content_length).read_to_end(&mut sink).await;
    }
    HeadRead::Head(HttpRequestHead { method, target })
}

/// 读掉 chunked 请求体（`size\r\n data \r\n` … `0\r\n\r\n`）。
///
/// 纯尽力而为：格式错误、超过 `max_bytes`、读到 EOF 都以 `Ok(())` 提前返回——body 内容本来
/// 就不参与处理，剩余字节不再读取。只有底层读取的 IO 错误会向外传播（调用方仍然忽略它）。
async fn drain_chunked_body(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    max_bytes: u64,
) -> std::io::Result<()> {
    let mut total = 0u64;
    loop {
        let Some(size_line) = read_line_latin1(reader).await? else {
            return Ok(());
        };
        let size_text = size_line.trim().split(';').next().unwrap_or("").trim();
        let Ok(size) = u64::from_str_radix(size_text, 16) else {
            return Ok(());
        };
        if size == 0 {
            // 末尾的 trailers + 空行。
            loop {
                match read_line_latin1(reader).await? {
                    None => return Ok(()),
                    Some(line) if line.is_empty() => return Ok(()),
                    Some(_) => {}
                }
            }
        }
        total += size;
        if total > max_bytes {
            return Ok(());
        }
        let mut sink = Vec::new();
        reader.take(size).read_to_end(&mut sink).await?;
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf).await;
    }
}

/// 一个连接任务：读请求头 → 调 `handle` → 写响应 → 关闭写半端。
///
/// IO 错误一律忽略：对端可能已经断开，没有可通知的对象。请求体只被读掉
/// （`read_request_head`），内容不参与处理；写完响应就关闭连接，不支持 keep-alive。
/// `CONNECT` 与 `Closed` 不写任何字节，`Malformed` 返回空 body 和防缓存响应头。
async fn serve_connection(
    socket: TcpStream,
    inner: Arc<CallbackInner>,
    shutdown: CancellationToken,
) {
    let (read_half, mut write_half) = socket.into_split();
    let mut reader = BufReader::new(read_half);
    let request = match read_request_head(&mut reader, &shutdown).await {
        HeadRead::Head(request) => request,
        // Node 的 server 没有 `connect` 监听器时直接关闭 socket，不写任何字节。
        HeadRead::Connect | HeadRead::Closed => return,
        HeadRead::Malformed => {
            let mut head = String::from("HTTP/1.1 400 Bad Request\r\n");
            head.push_str(CACHE_AND_REFERRER_HEADERS);
            head.push_str("Connection: close\r\n\r\n");
            let _ = write_half.write_all(head.as_bytes()).await;
            let _ = write_half.flush().await;
            let _ = write_half.shutdown().await;
            return;
        }
    };
    let reply = inner.handle(&request.target);
    let _ = write_reply(&mut write_half, &reply, request.method == "HEAD").await;
    let _ = write_half.shutdown().await;
}

fn callback_timeout_ms(timeout_ms: u64) -> u64 {
    timeout_ms.clamp(1, crate::MAX_TIMER_DELAY_MS)
}

/// 写响应；HEAD 只写头（HTTP/1.1 规则）。
///
/// Node 对 HEAD 既不写 `content-length` 也不写 `transfer-encoding`（`response.end(body)` 的
/// body 被丢弃，且没有显式设置 `content-length`），这里同样省略 `content-length`。非 HEAD 的
/// `content-length` + `connection: close` 是本实现的分帧选择（§21 不要求 keep-alive/chunked）。
async fn write_reply(
    write: &mut OwnedWriteHalf,
    reply: &Reply,
    head_only: bool,
) -> std::io::Result<()> {
    write
        .write_all(reply.response_head(head_only).as_bytes())
        .await?;
    if !head_only {
        write.write_all(reply.body.as_bytes()).await?;
    }
    write.flush().await
}

/// 状态行里的原因短语：本模块只产生 200/400/404，其他值回退成 `Status`。
fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Status",
    }
}

/// A browser callback response, with cache protection shared by both renderers.
struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn response_head(&self, head_only: bool) -> String {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\ncontent-type: text/html; charset=utf-8\r\n",
            self.status,
            reason_phrase(self.status)
        );
        head.push_str(CACHE_AND_REFERRER_HEADERS);
        if !head_only {
            let _ = write!(head, "content-length: {}\r\n", self.body.len());
        }
        head.push_str("connection: close\r\n\r\n");
        head
    }
}

impl CallbackInner {
    /// `handle(rawUrl, response)`：回调的核心状态机。
    ///
    /// 处理顺序（任一失败都直接返回页面，并可能结束等待方）：
    ///
    /// 1. 把请求目标按 `new URL(rawUrl, redirectUrl)` 解析；失败 → 404 `Not found`。
    /// 2. 路径必须在白名单里（与 `Url::path()` 精确比较）；否则 404，且**不**消耗 state。
    /// 3. `state` 非空且存在于 pending；否则 400 `Invalid or expired OAuth state`。
    ///    命中即从表中删除：后续任何失败都不会把 state 放回去。
    /// 4. 取消该条目的定时器（此后超时不会再触发）。
    /// 5. 注册时给过 `path` 且与本次路径不同 → 以 `The authorization response arrived on another
    ///    redirect URI` 结束等待方，页面回 400 `Unexpected redirect URI`。
    /// 6. `error` 非空 → 以 `error_description ?? error` 结束等待方，页面回 400（失败页）。
    /// 7. `code` 缺失或空串 → 以 `OAuth callback did not include an authorization code` 结束
    ///    等待方，页面回 400 `Missing authorization code`。
    /// 8. 成功：发送 `OAuthCallback { code, state, iss }`（`iss` 空串时为 `None`），回 200。
    ///
    /// `sender.send` 的失败一律忽略：等待方可能已被丢弃，但页面仍要正常渲染。
    fn handle(&self, target: &str) -> Reply {
        // `new URL(rawUrl, this.redirectUrl)`：相对 URL 也能解析；hash 不参与 pathname。
        let Ok(url) = js_url::parse_relative(&self.base, target) else {
            return self.reply(
                404,
                OAuthCallbackPage::Failure {
                    message: "Not found".to_owned(),
                    details: None,
                },
            );
        };
        // 白名单在 state 查找之前：未知路径的请求不会消耗 state，也不会结束等待方。
        if !self.paths.iter().any(|path| path == url.path()) {
            return self.reply(
                404,
                OAuthCallbackPage::Failure {
                    message: "Not found".to_owned(),
                    details: None,
                },
            );
        }
        // `const state = url.searchParams.get("state")`：空串是假值，等于没有 state。
        let state = query_param(&url, "state").filter(|state| !state.is_empty());
        // 命中即删除：后面 path/error/code 的校验失败也不会把 state 放回表中。
        let entry = state
            .as_ref()
            .and_then(|state| self.lock_pending().remove(state));
        let (Some(state), Some(entry)) = (state, entry) else {
            return self.reply(
                400,
                OAuthCallbackPage::Failure {
                    message: "Invalid or expired OAuth state".to_owned(),
                    details: None,
                },
            );
        };
        entry.timer.cancel();
        let wrong_path = entry
            .path
            .as_deref()
            .is_some_and(|expected| url.path() != expected);
        if wrong_path {
            let _ = entry.sender.send(Err(OAuthFailure::error(
                "The authorization response arrived on another redirect URI",
            )));
            return self.reply(
                400,
                OAuthCallbackPage::Failure {
                    message: "Unexpected redirect URI".to_owned(),
                    details: None,
                },
            );
        }
        // `if (error)`：空串按假值处理（等于没有 error）。
        if let Some(error) = query_param(&url, "error").filter(|error| !error.is_empty()) {
            // `url.searchParams.get("error_description") ?? error`：`??` 只跳过 null。
            let description =
                query_param(&url, "error_description").unwrap_or_else(|| error.clone());
            let _ = entry
                .sender
                .send(Err(OAuthFailure::error(description.clone())));
            return self.reply(
                400,
                OAuthCallbackPage::Failure {
                    message: PROVIDER_FAILURE.to_owned(),
                    details: Some(description),
                },
            );
        }
        let code = match query_param(&url, "code").filter(|code| !code.is_empty()) {
            Some(code) => code,
            None => {
                let _ = entry.sender.send(Err(OAuthFailure::error(
                    "OAuth callback did not include an authorization code",
                )));
                return self.reply(
                    400,
                    OAuthCallbackPage::Failure {
                        message: "Missing authorization code".to_owned(),
                        details: None,
                    },
                );
            }
        };
        let iss = query_param(&url, "iss").filter(|iss| !iss.is_empty());
        let _ = entry.sender.send(Ok(OAuthCallback { code, state, iss }));
        self.reply(200, OAuthCallbackPage::Success)
    }

    fn reply(&self, status: u16, page: OAuthCallbackPage) -> Reply {
        let body = match &self.render_page {
            Some(render_page) => render_page(&page),
            None => page::render(&page),
        };
        Reply { status, body }
    }
}

/// `url.searchParams.get(name)`：同名参数取第一个；`+` 按空格解码（form-urlencoded）。
fn query_param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

#[cfg(test)]
mod tests;
