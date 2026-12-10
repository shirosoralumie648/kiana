//! Deadline wrapper for the MCP OAuth HTTP stack.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use kiana_mcp::auth_provider::{FetchInit, FetchResponse, McpFetch, McpTransportError};
use url::Url;

use super::OAUTH_REQUEST_TIMEOUT_MS;

/// `fetch` 加上每次请求 [`OAUTH_REQUEST_TIMEOUT_MS`] 的上限（叠加调用方自己的 signal）。
///
/// 超时取 `init.timeout` 与 15 s 的较小值：调用方更紧的预算不被放宽，缺失时补上 15 s。
/// `init` 里的 `signal` 原样透传，两者在传输层叠加生效。
struct TimedFetch {
    inner: Arc<dyn McpFetch>,
    timeout: Duration,
}

impl TimedFetch {
    fn limit(&self, mut init: FetchInit) -> (FetchInit, Duration) {
        let timeout = init
            .timeout
            .map_or(self.timeout, |existing| existing.min(self.timeout));
        init.timeout = Some(timeout);
        (init, timeout)
    }

    async fn within<T>(
        timeout: Duration,
        request: impl Future<Output = Result<T, McpTransportError>>,
    ) -> Result<T, McpTransportError> {
        tokio::time::timeout(timeout, request)
            .await
            .map_err(|_| McpTransportError::timed_out())?
    }
}

#[async_trait]
impl McpFetch for TimedFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let (init, timeout) = self.limit(init);
        Self::within(timeout, self.inner.fetch(url, init)).await
    }

    async fn validate_target(&self, source: &Url, target: &Url) -> Result<(), McpTransportError> {
        Self::within(self.timeout, self.inner.validate_target(source, target)).await
    }

    async fn fetch_with_source(
        &self,
        source: &Url,
        url: &Url,
        init: FetchInit,
    ) -> Result<FetchResponse, McpTransportError> {
        let (init, timeout) = self.limit(init);
        Self::within(timeout, self.inner.fetch_with_source(source, url, init)).await
    }
}

/// `timedFetch(fetch = globalThis.fetch)`。
pub(super) fn timed_fetch(inner: Arc<dyn McpFetch>) -> Arc<dyn McpFetch> {
    Arc::new(TimedFetch {
        inner,
        timeout: Duration::from_millis(OAUTH_REQUEST_TIMEOUT_MS),
    })
}
