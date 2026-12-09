use std::sync::Arc;

use async_trait::async_trait;
use http::Method;
use url::Url;

use super::address_policy::{
    AddressClass, ScopedClients, classify_target, validate_metadata_origin, validate_remote_target,
};
use super::{FETCH_SOURCE, FetchByteStream, FetchInit, FetchResponse, McpFetch, McpTransportError};

/// `reqwest` 的字节流 → [`FetchByteStream`]。
struct ReqwestByteStreamAdapter<S> {
    inner: S,
}

impl<S, B> futures_core::Stream for ReqwestByteStreamAdapter<S>
where
    S: futures_core::Stream<Item = Result<B, reqwest::Error>> + Send + Unpin,
    B: AsRef<[u8]>,
{
    type Item = Result<Vec<u8>, McpTransportError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        match std::pin::Pin::new(&mut self.inner).poll_next(cx) {
            std::task::Poll::Ready(Some(Ok(bytes))) => {
                std::task::Poll::Ready(Some(Ok(bytes.as_ref().to_vec())))
            }
            std::task::Poll::Ready(Some(Err(error))) => {
                std::task::Poll::Ready(Some(Err(McpTransportError::from(error))))
            }
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

/// 默认 `McpFetch`：`reqwest` + rustls。
///
/// 支持同源重定向和环境代理，自动解压（gzip/deflate/brotli），无整体超时
/// （除非 [`FetchInit::timeout`]）。网络失败报成 `TypeError` 等价物。
#[derive(Debug, Clone)]
pub struct ReqwestFetch {
    pub(super) client: reqwest::Client,
    pub(super) scoped: Option<ScopedClients>,
}

/// 默认最多跟随的重定向次数（与 reqwest/Node `fetch` 的 10 次一致）。
pub const DEFAULT_MAX_REDIRECTS: usize = 10;

impl Default for ReqwestFetch {
    fn default() -> Self {
        let (client, scoped) = ScopedClients::build(Vec::new());
        ReqwestFetch {
            client,
            scoped: Some(scoped),
        }
    }
}

impl ReqwestFetch {
    /// 用默认配置构造。
    pub fn new() -> Self {
        ReqwestFetch::default()
    }

    /// Allows credential-free OAuth metadata GETs to follow cross-origin
    /// redirects to these exact HTTPS origins. Addresses are still checked
    /// by the HTTP resolver. Other requests keep the same-origin policy.
    pub fn with_oauth_metadata_redirects(
        origins: impl IntoIterator<Item = Url>,
    ) -> Result<Self, McpTransportError> {
        let mut allowlist = Vec::new();
        for url in origins {
            if url.scheme() != "https"
                || url.path() != "/"
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err(McpTransportError::network(
                    "OAuth metadata redirect allowlist entries must be HTTPS origins without a path, query, or fragment",
                ));
            }
            validate_metadata_origin(&url).map_err(McpTransportError::network)?;
            allowlist.push(url.origin());
        }
        let (client, scoped) = ScopedClients::build(allowlist);
        Ok(Self {
            client,
            scoped: Some(scoped),
        })
    }

    /// 复用已构造的 `reqwest::Client`。
    ///
    /// 嵌入方负责客户端的 DNS、代理和重定向策略。为保护请求头和请求体，应禁用重定向，
    /// 或配置同源重定向校验。这里校验初始 URL 的地址级别和协议。
    pub fn from_client(client: reqwest::Client) -> Self {
        ReqwestFetch {
            client,
            scoped: None,
        }
    }

    /// 共享句柄，可直接塞进 [`super::UnauthorizedContext::fetch`]。
    pub fn shared(self) -> Arc<dyn McpFetch> {
        Arc::new(self)
    }

    /// 底层 client 的只读访问（测试断言代理配置时用）。
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    async fn client_for(
        &self,
        source: Option<&Url>,
        url: &Url,
        oauth_metadata: bool,
    ) -> Result<&reqwest::Client, McpTransportError> {
        if let Some(scoped) = &self.scoped {
            return match classify_target(source, url).await? {
                AddressClass::Public if oauth_metadata => {
                    Ok(scoped.oauth_metadata.as_ref().unwrap_or(&self.client))
                }
                AddressClass::Public => Ok(&self.client),
                AddressClass::Private => Ok(&scoped.private),
                AddressClass::Loopback => Ok(&scoped.loopback),
                AddressClass::Blocked => Err(McpTransportError::network("restricted address")),
            };
        }
        validate_remote_target(source.unwrap_or(url), url).map_err(McpTransportError::network)?;
        Ok(&self.client)
    }
}

#[async_trait]
impl McpFetch for ReqwestFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let source = FETCH_SOURCE.try_with(Clone::clone).ok();
        self.fetch_from(source.as_ref(), url, init).await
    }

    async fn validate_target(&self, source: &Url, target: &Url) -> Result<(), McpTransportError> {
        self.client_for(Some(source), target, false)
            .await
            .map(|_| ())
    }

    async fn fetch_with_source(
        &self,
        source: &Url,
        url: &Url,
        init: FetchInit,
    ) -> Result<FetchResponse, McpTransportError> {
        self.fetch_from(Some(source), url, init).await
    }
}

impl ReqwestFetch {
    async fn fetch_from(
        &self,
        source: Option<&Url>,
        url: &Url,
        init: FetchInit,
    ) -> Result<FetchResponse, McpTransportError> {
        if init.body.is_some() && matches!(init.method, Method::GET | Method::HEAD) {
            return Err(McpTransportError::network(format!(
                "The {} HTTP request has a body. This method is sent without a body. \
                 Remove the body or use a method such as POST when the server expects one.",
                init.method
            )));
        }
        let method = reqwest::Method::from_bytes(init.method.as_str().as_bytes())
            .map_err(|error| McpTransportError::network(error.to_string()))?;
        let oauth_metadata = init.oauth_metadata
            && init.method == Method::GET
            && init.body.is_none()
            && init
                .headers
                .iter_insertion()
                .all(|(name, _)| matches!(name, "accept" | "mcp-protocol-version"));
        let headers = init.request_headers()?;

        // 截止时刻在发请求前算好；下面的 `timeout(timeout, send)` 与它同源，响应头阶段花掉的
        // 时间会从体读取的剩余预算里扣掉。
        let deadline = init
            .timeout
            .map(|timeout| tokio::time::Instant::now() + timeout);
        let send = async {
            let client = self.client_for(source, url, oauth_metadata).await?;
            let mut request = client.request(method, url.clone()).headers(headers);
            if let Some(body) = &init.body {
                request = request.body(body.to_bytes());
            }
            let response = request.send().await?;
            let status = response.status().as_u16();
            let effective_url = response.url().clone();
            // `statusText`：hyper 在状态行的短语与注册短语不同（或为空）时把它放进
            // `extensions` 的 `ReasonPhrase`；与注册短语相同则不放。
            let status_text = match response.extensions().get::<hyper::ext::ReasonPhrase>() {
                Some(reason) => String::from_utf8_lossy(reason.as_bytes()).into_owned(),
                None => response
                    .status()
                    .canonical_reason()
                    .map(str::to_owned)
                    .unwrap_or_default(),
            };
            let headers = response.headers().clone();
            let stream: FetchByteStream = Box::pin(ReqwestByteStreamAdapter {
                inner: response.bytes_stream(),
            });
            Ok::<FetchResponse, McpTransportError>(
                FetchResponse::new(status, headers, stream)
                    .with_status_text(status_text)
                    .with_effective_url(effective_url)
                    .with_abort(init.signal.clone(), deadline),
            )
        };

        // 超时同时约束 `send()`（响应头）与响应体读取：`AbortSignal.timeout` 中止整个交换，
        // 错误是 `DOMException(name = "TimeoutError")`。
        let with_timeout = async {
            match init.timeout {
                Some(timeout) => tokio::time::timeout(timeout, send)
                    .await
                    .map_err(|_| McpTransportError::timed_out())?,
                None => send.await,
            }
        };

        match &init.signal {
            Some(signal) => tokio::select! {
                biased;
                _ = signal.cancelled() => Err(McpTransportError::aborted()),
                result = with_timeout => result,
            },
            None => with_timeout.await,
        }
    }
}
