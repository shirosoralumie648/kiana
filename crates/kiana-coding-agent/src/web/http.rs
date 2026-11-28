//! `WebTransport`：一次 HTTP 请求的最小契约。
//!
//! 为什么要有这一层：搜索与抓取的策略（引擎链、SSRF、截断）必须可测试，而真实网络
//! 既慢又不可控。生产实现 [`ReqwestWebTransport`] 使用专用的受保护 client；测试注入
//! 脚本化替身（见 `search` / `fetch` 的单元测试），因此默认测试不访问网络。
//!
//! 响应体是 `Vec<u8>` 而不是流：WebFetch 的语义是“取回整页文本再截断”。硬上限由
//! [`WebHttpRequest::max_response_bytes`] 控制，生产路径默认
//! [`crate::web::fetch::MAX_FETCH_BYTES`]；读取时逐块累计，超过上限立即失败，不会先把
//! 整个 body 读进内存。
//!
//! 安全约束（与 `resolve_public_host` 的预检配合）：
//! - client 使用 [`GuardedWebDnsResolver`]，在**连接时**重新解析并拒绝私网/元数据地址，
//!   关闭“预检拿到公网 IP、连接时 rebinding 到内网”的窗口；
//! - client 关闭环境变量代理（[`reqwest::ClientBuilder::no_proxy`]），否则代理会在代理端
//!   解析目标域名，绕过本进程的 DNS 校验。

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use url::Url;

use super::ssrf::{is_blocked_ip, is_metadata_ip, resolve_public_host, validate_url};

/// 一次 Web HTTP 请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebHttpRequest {
    /// HTTP 方法（只支持 GET/POST/HEAD）。
    pub method: String,
    /// 绝对 URL（已通过 SSRF 校验的形态）。
    pub url: String,
    /// 附加请求头，按顺序发送。
    pub headers: Vec<(String, String)>,
    /// 请求体；`None` 表示没有 body。
    pub body: Option<Vec<u8>>,
    /// 整条请求的超时（毫秒）。
    pub timeout_ms: Option<u64>,
    /// 响应体硬上限；超出时返回 [`WebTransportError::TooLarge`]。
    pub max_response_bytes: usize,
}

impl Default for WebHttpRequest {
    fn default() -> Self {
        Self {
            method: "GET".to_string(),
            url: String::new(),
            headers: Vec::new(),
            body: None,
            timeout_ms: Some(30_000),
            max_response_bytes: MAX_CONTENT_BYTES,
        }
    }
}

/// 响应快照；body 已经完整读取（受上限约束）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebHttpResponse {
    /// HTTP 状态码。
    pub status: u16,
    /// 响应头（名字小写化由传输实现决定，查找时按大小写不敏感处理）。
    pub headers: Vec<(String, String)>,
    /// 响应体。
    pub body: Vec<u8>,
    /// 跟随重定向后的最终 URL。
    pub final_url: String,
}

impl WebHttpResponse {
    /// 按大小写不敏感查响应头。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `content-type` 的小写主类型（去掉参数），如 `text/html`。
    pub fn content_type(&self) -> Option<String> {
        self.header("content-type").map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
    }

    /// 按 Content-Type 声明解码，缺失或未知编码时使用 UTF-8，并识别 BOM。
    pub(crate) fn decoded_body(&self) -> std::borrow::Cow<'_, str> {
        let charset = self.header("content-type").and_then(|value| {
            value.split(';').skip(1).find_map(|param| {
                let (name, label) = param.split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| label.trim().trim_matches(['\'', '"']))
            })
        });
        let encoding = charset
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        encoding.decode(&self.body).0
    }
}

/// 传输错误。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WebTransportError {
    /// 请求构造/连接/读取失败；文本是可读原因。
    #[error("request failed: {0}")]
    Request(String),
    /// 请求超时。
    #[error("request timed out after {timeout_ms} ms")]
    Timeout {
        /// 超时预算。
        timeout_ms: u64,
    },
    /// 响应体超过上限。
    #[error("response body exceeds {limit} bytes")]
    TooLarge {
        /// 字节上限。
        limit: usize,
    },
    /// 不支持的方法。
    #[error("unsupported HTTP method {0:?}")]
    UnsupportedMethod(String),
}

/// 在重定向通过 SSRF 校验后，检查下一跳是否符合调用方的权限策略。
pub type RedirectUrlCheck = Arc<dyn Fn(&Url) -> Result<(), String> + Send + Sync>;

/// 抓取结果及发送过的重定向目标，供缓存命中时重新检查权限。
#[derive(Debug, PartialEq, Eq)]
pub struct WebFetchResponse {
    /// 内容响应，或带绝对 Location 的跨主机重定向响应。
    pub response: WebHttpResponse,
    /// 按发送顺序记录的同主机重定向目标。
    pub redirect_targets: Vec<Url>,
}

/// HTTP 传输契约。实现必须 `Send + Sync`，因为引擎链与并行 fetch 会共享句柄。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait WebTransport: Send + Sync {
    /// 执行一次请求；`Ok` 只表示响应头与 body 都成功取回（非 2xx 也是 `Ok`）。
    async fn execute(&self, request: WebHttpRequest) -> Result<WebHttpResponse, WebTransportError>;

    /// 执行请求并在发送每次重定向前检查目标。传输实现需要显式支持此检查。
    async fn execute_with_redirect_url_check(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebHttpResponse, WebTransportError> {
        if redirect_url_check.is_some() {
            return Err(WebTransportError::Request(
                "HTTP transport does not support redirect URL checks".to_string(),
            ));
        }
        self.execute(request).await
    }

    /// 抓取时逐跳检查，跨主机时直接返回重定向响应。
    /// 默认实现以 `execute` 为单跳传输，安装权限检查时要求传输显式支持。
    async fn execute_for_fetch(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebFetchResponse, WebTransportError> {
        if redirect_url_check.is_some() {
            return Err(WebTransportError::Request(
                "HTTP transport does not support redirect URL checks".to_string(),
            ));
        }
        follow_fetch_redirects(request, None, |hop| self.execute(hop)).await
    }
}

/// 生产实现：逐跳跟随重定向，并在每次连接时重新做 DNS 校验。
///
/// 每次收到 3xx 都先用 [`validate_url`] + [`resolve_public_host`] 校验下一跳，再进行
/// 下一跳请求；被禁地址（metadata/loopback/私网）在**发送前**就被拒绝，请求字节不会
/// 发出。相对 `Location` 按当前 URL 解析，最多 [`MAX_REDIRECTS`] 跳。
///
/// 实际发送使用进程级共享的**受保护 client**：[`guarded_web_client`]。它的 DNS resolver
/// 在 connect 时再次校验解析结果（防 rebinding），并显式禁用环境变量代理（防代理端解析
/// 绕过校验）。
#[derive(Debug, Clone)]
pub struct ReqwestWebTransport {
    /// 发送的 `user-agent`。
    pub user_agent: String,
}

impl Default for ReqwestWebTransport {
    fn default() -> Self {
        Self {
            user_agent: "kiana/0.1 (+https://github.com/earendil-works/kiana)".to_string(),
        }
    }
}

impl ReqwestWebTransport {
    /// 用默认 user-agent 构造。
    pub fn new() -> Self {
        Self::default()
    }
}

/// 手动重定向的最大跳数（与 `http_dispatcher::MAX_REDIRECTS` 一致）。
pub const MAX_REDIRECTS: usize = 20;
/// 默认响应体字节上限（10 MiB）。
pub const MAX_CONTENT_BYTES: usize = 10_485_760;

/// 逐跳跟随重定向，发送前依次执行 SSRF 校验和可选的权限检查。
///
/// `send` 是实际发送一跳的闭包；测试注入记录型替身即可断言“被禁的下一跳从未发出”。
pub async fn follow_redirects<F, Fut>(
    request: WebHttpRequest,
    redirect_url_check: Option<&RedirectUrlCheck>,
    send: F,
) -> Result<WebHttpResponse, WebTransportError>
where
    F: FnMut(WebHttpRequest) -> Fut,
    Fut: std::future::Future<Output = Result<WebHttpResponse, WebTransportError>>,
{
    Ok(
        follow_redirects_with_policy(request, redirect_url_check, false, send)
            .await?
            .response,
    )
}

pub(crate) fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(super) async fn follow_fetch_redirects<F, Fut>(
    request: WebHttpRequest,
    redirect_url_check: Option<&RedirectUrlCheck>,
    send: F,
) -> Result<WebFetchResponse, WebTransportError>
where
    F: FnMut(WebHttpRequest) -> Fut,
    Fut: std::future::Future<Output = Result<WebHttpResponse, WebTransportError>>,
{
    with_timeout(
        request.timeout_ms,
        follow_redirects_with_policy(request, redirect_url_check, true, send),
    )
    .await
}

async fn follow_redirects_with_policy<F, Fut>(
    mut request: WebHttpRequest,
    redirect_url_check: Option<&RedirectUrlCheck>,
    stop_at_cross_host: bool,
    mut send: F,
) -> Result<WebFetchResponse, WebTransportError>
where
    F: FnMut(WebHttpRequest) -> Fut,
    Fut: std::future::Future<Output = Result<WebHttpResponse, WebTransportError>>,
{
    let mut redirect_targets = Vec::new();
    loop {
        let mut response = send(request.clone()).await?;
        if !is_redirect(response.status) {
            if !stop_at_cross_host || response.final_url.is_empty() {
                response.final_url = request.url;
            }
            return Ok(WebFetchResponse {
                response,
                redirect_targets,
            });
        }
        let Some(location) = response.header("location").map(str::to_string) else {
            return Err(WebTransportError::Request(format!(
                "HTTP {} redirect without a Location header",
                response.status
            )));
        };
        let current = Url::parse(&request.url).map_err(|error| {
            WebTransportError::Request(format!("invalid request URL {:?}: {error}", request.url))
        })?;
        let next = current.join(&location).map_err(|error| {
            WebTransportError::Request(format!("invalid redirect target {location:?}: {error}"))
        })?;
        let next_url = next.to_string();
        let parsed = validate_url(&next_url).map_err(|error| {
            WebTransportError::Request(format!("redirect to blocked URL {next_url:?}: {error}"))
        })?;
        let cross_host = stop_at_cross_host && next.host() != current.host();
        if !cross_host {
            if redirect_targets.len() == MAX_REDIRECTS {
                return Err(WebTransportError::Request(format!(
                    "too many redirects (limit {MAX_REDIRECTS})"
                )));
            }
            resolve_public_host(&parsed, false).await.map_err(|error| {
                WebTransportError::Request(format!("redirect to blocked URL {next_url:?}: {error}"))
            })?;
        }
        if let Some(check) = redirect_url_check {
            check(&next).map_err(|error| {
                WebTransportError::Request(format!("redirect to blocked URL {next_url:?}: {error}"))
            })?;
        }
        if cross_host {
            response.final_url = request.url;
            response.headers = vec![("location".to_string(), next_url)];
            response.body.clear();
            return Ok(WebFetchResponse {
                response,
                redirect_targets,
            });
        }
        // 浏览器语义：303 一律改 GET；301/302 上的 POST 也改 GET；307/308 保留方法与 body。
        let mut method = request.method.clone();
        let mut body = request.body.clone();
        if response.status == 303
            || ((response.status == 301 || response.status == 302)
                && method.eq_ignore_ascii_case("POST"))
        {
            method = "GET".to_string();
            body = None;
        }
        // 跨源（含 https → http 降级）不转发任何调用方 header，也不重放 body：
        // 搜索/抓取 API 的凭据（X-Subscription-Token、X-Goog-Api-Key 等）不能跟着
        // Location 泄露给第三方。user-agent 由传输层按自身配置重新添加。
        if next.origin() != current.origin() {
            request.headers.clear();
            method = "GET".to_string();
            body = None;
        }
        redirect_targets.push(next);
        request.url = next_url;
        request.method = method;
        request.body = body;
    }
}

#[async_trait]
impl WebTransport for ReqwestWebTransport {
    async fn execute(&self, request: WebHttpRequest) -> Result<WebHttpResponse, WebTransportError> {
        self.execute_with_redirect_url_check(request, None).await
    }

    async fn execute_with_redirect_url_check(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebHttpResponse, WebTransportError> {
        Ok(self
            .execute_with_policy(request, redirect_url_check, false)
            .await?
            .response)
    }

    async fn execute_for_fetch(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebFetchResponse, WebTransportError> {
        self.execute_with_policy(request, redirect_url_check, true)
            .await
    }
}

impl ReqwestWebTransport {
    async fn execute_with_policy(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
        stop_at_cross_host: bool,
    ) -> Result<WebFetchResponse, WebTransportError> {
        let client = guarded_web_client()?;
        let user_agent = self.user_agent.clone();
        let overall_timeout_ms = request.timeout_ms;
        let fetch = follow_redirects_with_policy(
            request,
            redirect_url_check,
            stop_at_cross_host,
            move |hop| {
                let client = client.clone();
                let user_agent = user_agent.clone();
                async move {
                    let method = hop.method.to_ascii_uppercase();
                    let timeout_ms = hop.timeout_ms;
                    let mut builder = match method.as_str() {
                        "GET" => client.get(hop.url.as_str()),
                        "POST" => client.post(hop.url.as_str()),
                        "HEAD" => client.head(hop.url.as_str()),
                        other => {
                            return Err(WebTransportError::UnsupportedMethod(other.to_string()));
                        }
                    };
                    builder = builder.header("user-agent", user_agent.as_str());
                    for (name, value) in &hop.headers {
                        builder = builder.header(name.as_str(), value.as_str());
                    }
                    if let Some(timeout) = timeout_ms {
                        builder = builder.timeout(Duration::from_millis(timeout));
                    }
                    if let Some(body) = &hop.body {
                        builder = builder.body(body.clone());
                    }
                    let mut response = builder
                        .send()
                        .await
                        .map_err(|error| map_error(error, timeout_ms))?;
                    let status = response.status().as_u16();
                    let headers: Vec<(String, String)> = response
                        .headers()
                        .iter()
                        .map(|(name, value)| {
                            (
                                name.as_str().to_string(),
                                value.to_str().unwrap_or_default().to_string(),
                            )
                        })
                        .collect();
                    // 重定向只需要响应头，其他响应逐块读取并执行字节上限。
                    let mut body: Vec<u8> = Vec::new();
                    while !is_redirect(status)
                        && let Some(chunk) = response
                            .chunk()
                            .await
                            .map_err(|error| map_error(error, timeout_ms))?
                    {
                        if body.len().saturating_add(chunk.len()) > hop.max_response_bytes {
                            return Err(WebTransportError::TooLarge {
                                limit: hop.max_response_bytes,
                            });
                        }
                        body.extend_from_slice(&chunk);
                    }
                    Ok(WebHttpResponse {
                        status,
                        headers,
                        body,
                        final_url: hop.url,
                    })
                }
            },
        );
        // `timeout_ms` 是整条请求（含全部重定向跳数）的预算；每一跳的 reqwest
        // `timeout` 只防止单跳挂死，不能把总时长放大到 N 倍。
        with_timeout(overall_timeout_ms, fetch).await
    }
}

pub(crate) async fn with_timeout<T, E: From<WebTransportError>>(
    timeout_ms: Option<u64>,
    work: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E> {
    match timeout_ms {
        Some(limit) => tokio::time::timeout(Duration::from_millis(limit), work)
            .await
            .map_err(|_| WebTransportError::Timeout { timeout_ms: limit })?,
        None => work.await,
    }
}

fn map_error(error: reqwest::Error, timeout_ms: Option<u64>) -> WebTransportError {
    if error.is_timeout()
        && let Some(timeout_ms) = timeout_ms
    {
        return WebTransportError::Timeout { timeout_ms };
    }
    WebTransportError::Request(error.to_string())
}

/// 进程级受保护 client：手动重定向、禁用代理、连接时校验 DNS。
///
/// 构造失败（TLS 后端初始化等）会被缓存成错误文本，后续调用直接返回
/// [`WebTransportError::Request`]，不会退回不设防的 `Client::new()`。
fn guarded_web_client() -> Result<&'static reqwest::Client, WebTransportError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                // 代理会在代理端解析域名，绕过 Guarded resolver 的检查。
                .no_proxy()
                .dns_resolver(GuardedWebDnsResolver)
                .connect_timeout(Duration::from_secs(10))
                .build()
                .map_err(|error| format!("failed to build the WebFetch HTTP client: {error}"))
        })
        .as_ref()
        .map_err(|error| WebTransportError::Request(error.clone()))
}

/// 在 connect 时校验 DNS 结果的 resolver。
///
/// `resolve_public_host` 的预检与真正连接之间存在时间差，攻击者可在窗口内把域名改指向
/// 内网（DNS rebinding）。这里在每次连接解析后、返回地址前再做一次同样的拒绝，使预检
/// 只承担“快速失败 + 更清晰错误”的职责。
#[derive(Debug, Clone, Copy)]
struct GuardedWebDnsResolver;

impl reqwest::dns::Resolve for GuardedWebDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            if addrs.is_empty() {
                return Err(format!("DNS returned no addresses for {host:?}").into());
            }
            if let Some(blocked) = addrs
                .iter()
                .find(|addr| is_metadata_ip(addr.ip()) || is_blocked_ip(addr.ip(), false))
            {
                return Err(format!(
                    "WebFetch host {host:?} resolved to blocked address {}",
                    blocked.ip()
                )
                .into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{ScriptedTransport, redirect as scripted_redirect, response};
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn guarded_client_builds() {
        // 编译期/构造期回归：resolver 与 no_proxy 的装配必须能成功构建 client，
        // 否则所有 WebFetch 都会退化成 “failed to build the WebFetch HTTP client”。
        assert!(guarded_web_client().is_ok());
    }

    fn request(url: &str) -> WebHttpRequest {
        WebHttpRequest {
            url: url.to_string(),
            ..Default::default()
        }
    }

    fn redirect(status: u16, location: &str) -> WebHttpResponse {
        WebHttpResponse {
            status,
            headers: vec![("location".to_string(), location.to_string())],
            body: Vec::new(),
            final_url: String::new(),
        }
    }

    #[tokio::test]
    async fn redirect_to_metadata_is_rejected_before_the_next_hop_is_sent() {
        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&sent);
        let check: RedirectUrlCheck = Arc::new(|_| panic!("SSRF checks must run first"));
        let error = follow_redirects(
            request("https://93.184.216.34/redirect"),
            Some(&check),
            move |hop: WebHttpRequest| {
                let recorded = Arc::clone(&recorded);
                async move {
                    recorded.lock().expect("sent").push(hop.url.clone());
                    if hop.url.contains("redirect") {
                        Ok(redirect(302, "http://169.254.169.254/latest/meta-data"))
                    } else {
                        panic!("blocked redirect hop must never be sent: {}", hop.url);
                    }
                }
            },
        )
        .await
        .expect_err("metadata redirect is rejected");
        assert!(error.to_string().contains("blocked URL"), "{error}");
        assert_eq!(
            sent.lock().expect("sent").as_slice(),
            ["https://93.184.216.34/redirect"],
            "the transport must not issue the second-hop request"
        );
    }

    #[tokio::test]
    async fn relative_redirects_are_resolved_and_followed() {
        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&sent);
        let response = follow_redirects(
            request("https://93.184.216.34/start"),
            None,
            move |hop: WebHttpRequest| {
                let recorded = Arc::clone(&recorded);
                async move {
                    recorded.lock().expect("sent").push(hop.url.clone());
                    if hop.url.ends_with("/start") {
                        Ok(redirect(302, "/final"))
                    } else {
                        Ok(WebHttpResponse {
                            status: 200,
                            headers: vec![("content-type".to_string(), "text/plain".to_string())],
                            body: b"ok".to_vec(),
                            final_url: hop.url,
                        })
                    }
                }
            },
        )
        .await
        .expect("follow");
        assert_eq!(response.status, 200);
        assert_eq!(response.final_url, "https://93.184.216.34/final");
        assert_eq!(
            sent.lock().expect("sent").as_slice(),
            [
                "https://93.184.216.34/start".to_string(),
                "https://93.184.216.34/final".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn cross_origin_redirect_strips_headers_and_body() {
        let seen: Arc<Mutex<Vec<WebHttpRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let mut initial = request("https://93.184.216.34/start");
        initial.method = "POST".to_string();
        initial.headers = vec![("authorization".to_string(), "Bearer secret".to_string())];
        initial.body = Some(b"payload".to_vec());
        follow_redirects(initial, None, move |hop: WebHttpRequest| {
            let recorded = Arc::clone(&recorded);
            async move {
                recorded.lock().expect("seen").push(hop.clone());
                if hop.url.ends_with("/start") {
                    // 307 默认保留方法与 body，但跨源时必须按安全语义降级。
                    Ok(redirect(307, "https://93.184.216.35/final"))
                } else {
                    Ok(WebHttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body: Vec::new(),
                        final_url: hop.url,
                    })
                }
            }
        })
        .await
        .expect("follow");
        let seen = seen.lock().expect("seen");
        let second = seen.last().expect("second hop");
        assert_eq!(second.url, "https://93.184.216.35/final");
        assert_eq!(
            second.method, "GET",
            "cross-origin redirect must not replay the method"
        );
        assert!(
            second.headers.is_empty(),
            "credentials must not cross origins"
        );
        assert!(
            second.body.is_none(),
            "body must not be replayed cross-origin"
        );
    }

    #[tokio::test]
    async fn redirect_loop_is_bounded() {
        let error = follow_redirects(
            request("https://93.184.216.34/loop"),
            None,
            |hop: WebHttpRequest| async move { Ok(redirect(302, &hop.url)) },
        )
        .await
        .expect_err("must stop after MAX_REDIRECTS");
        assert!(error.to_string().contains("too many redirects"), "{error}");
    }

    #[tokio::test]
    async fn web_redirects_follows_same_host_with_the_permission_hook() {
        let start = "https://93.184.216.34/start";
        let target = "https://93.184.216.34/final";
        let transport = ScriptedTransport::new(vec![
            Ok(scripted_redirect(start, 301, "/final")),
            Ok(response(target, "text/plain", "ok")),
        ]);
        let checked = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&checked);
        let check: RedirectUrlCheck = Arc::new(move |url| {
            recorded.lock().unwrap().push(url.to_string());
            Ok(())
        });
        let result = transport
            .execute_for_fetch(request(start), Some(&check))
            .await
            .unwrap();
        assert_eq!(result.response.final_url, target);
        assert_eq!(result.redirect_targets, [Url::parse(target).unwrap()]);
        assert_eq!(*checked.lock().unwrap(), [target]);
        assert_eq!(
            transport
                .requests()
                .iter()
                .map(|request| request.url.as_str())
                .collect::<Vec<_>>(),
            [start, target]
        );
    }

    #[tokio::test]
    async fn web_redirects_rejects_non_http_targets() {
        let start = "https://93.184.216.34/start";
        let transport =
            ScriptedTransport::new(vec![Ok(scripted_redirect(start, 301, "file:///tmp/page"))]);
        let error = transport
            .execute_for_fetch(request(start), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("only http/https"));
        assert_eq!(transport.requests().len(), 1);
    }

    #[tokio::test]
    async fn web_redirects_enforces_the_same_host_hop_limit() {
        let url = "https://93.184.216.34/loop";
        let transport = ScriptedTransport::new(vec![
            Ok(scripted_redirect(url, 301, "/loop"));
            MAX_REDIRECTS + 1
        ]);
        let error = transport
            .execute_for_fetch(request(url), None)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("too many redirects (limit {MAX_REDIRECTS})"))
        );
        assert_eq!(transport.requests().len(), MAX_REDIRECTS + 1);
    }

    #[tokio::test]
    async fn web_timeout_surfaces_the_budget_without_retry() {
        let transport = ScriptedTransport::delayed(Duration::from_secs(5));
        let request = WebHttpRequest {
            timeout_ms: Some(50),
            ..request("https://93.184.216.34/slow")
        };
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            transport.execute_for_fetch(request, None),
        )
        .await
        .expect("timeout must arrive within one second");
        assert_eq!(result, Err(WebTransportError::Timeout { timeout_ms: 50 }));
        assert_eq!(transport.requests().len(), 1);
    }
}
