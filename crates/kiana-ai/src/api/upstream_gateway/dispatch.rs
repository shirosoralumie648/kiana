//! 统一派发上游请求，复用客户端并统计网关调用。提供商负责构造各自协议的载荷。

use std::sync::{Arc, Mutex, MutexGuard};
use web_time::Instant;

use tokio_util::sync::CancellationToken;

use super::{
    UpstreamFailoverDecision, UpstreamGatewayError, UpstreamGatewayHeaders, UpstreamGatewayPool,
    UpstreamGatewaySecret, classify_upstream_status,
};
use crate::http::TransportErrorKind;
use crate::http::reqwest_client::{ABORTED_MESSAGE, ReqwestHttpClient};
use crate::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient};
use crate::types::StreamOptions;

/// Attempt counts for an endpoint, indexed in configuration order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpstreamGatewayMetrics {
    /// Attempts that established an HTTP 2xx response.
    pub successes: u64,
    /// Attempts that returned an error response or failed before the stream was established.
    pub failures: u64,
}

/// Shares a configured pool, its endpoint credentials and its health across streamed requests.
pub struct UpstreamGateway {
    state: Mutex<GatewayState>,
    credentials: Vec<UpstreamGatewayHeaders>,
    client: ReqwestHttpClient,
    started_at: Instant,
}

struct GatewayState {
    pool: UpstreamGatewayPool,
    metrics: Vec<UpstreamGatewayMetrics>,
}

impl UpstreamGateway {
    /// Bind one credential per endpoint in configuration order and start a fresh health window.
    pub fn new(
        mut pool: UpstreamGatewayPool,
        credentials: Vec<UpstreamGatewaySecret>,
    ) -> Result<Self, UpstreamGatewayError> {
        if pool.endpoints.len() != credentials.len() {
            return Err(UpstreamGatewayError::CredentialCountMismatch);
        }
        let client = ReqwestHttpClient::with_read_timeout_no_redirects(
            ReqwestHttpClient::default_read_timeout(),
        )
        .map_err(|_| UpstreamGatewayError::TransportUnavailable)?;
        for endpoint in &mut pool.endpoints {
            endpoint.last_failure_ms = None;
        }
        let metrics = vec![UpstreamGatewayMetrics::default(); credentials.len()];
        Ok(Self {
            state: Mutex::new(GatewayState { pool, metrics }),
            credentials: credentials
                .iter()
                .map(UpstreamGatewayHeaders::new)
                .collect(),
            client,
            started_at: Instant::now(),
        })
    }

    pub fn metrics(&self) -> Vec<UpstreamGatewayMetrics> {
        self.state().metrics.clone()
    }

    pub(crate) fn client(
        self: &Arc<Self>,
        route: impl Into<String>,
        timeout_ms: Option<u64>,
    ) -> SharedHttpClient {
        Arc::new(GatewayClient {
            gateway: Arc::clone(self),
            route: route.into(),
            timeout_ms,
        })
    }

    fn state(&self) -> MutexGuard<'_, GatewayState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn now_ms(&self) -> u64 {
        self.started_at
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    async fn dispatch(
        &self,
        request: HttpRequest,
        route: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<HttpResponse, HttpError> {
        let mut tried = Vec::new();
        let mut result = Err(HttpError::new("No healthy upstream gateway endpoint"));
        loop {
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(HttpError::new(ABORTED_MESSAGE));
            }
            let (index, previous_failure, url, timeout) = {
                let state = self.state();
                let Some((index, endpoint)) = state.pool.select_untried(self.now_ms(), &tried)
                else {
                    return result;
                };
                (
                    index,
                    endpoint.last_failure_ms,
                    endpoint.request_url(route),
                    endpoint.config.timeout_ms,
                )
            };
            drop(result);
            let mut attempt = request.clone();
            attempt.url = url.into();
            attempt.timeout_ms = Some(request.timeout_ms.map_or(timeout, |ms| ms.min(timeout)));
            set_gateway_headers(&mut attempt, &self.credentials[index]);
            result = self.client.execute_model(attempt, signal).await;
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(HttpError::new(ABORTED_MESSAGE));
            }
            if result
                .as_ref()
                .is_err_and(|error| error.kind() == Some(TransportErrorKind::ModelDispatchBlocked))
            {
                return result;
            }
            let decision = dispatch_result(&result);
            self.record_attempt(index, previous_failure, decision);
            if decision != UpstreamFailoverDecision::RetryNextEndpoint {
                return result;
            }
            tried.push(index);
        }
    }

    fn record_attempt(
        &self,
        index: usize,
        previous_failure: Option<u64>,
        decision: UpstreamFailoverDecision,
    ) {
        use UpstreamFailoverDecision::*;
        let mut state = self.state();
        let metrics = &mut state.metrics[index];
        if decision == Succeed {
            metrics.successes = metrics.successes.saturating_add(1);
        } else {
            metrics.failures = metrics.failures.saturating_add(1);
        }
        let endpoint = &mut state.pool.endpoints[index];
        match decision {
            RetryNextEndpoint => endpoint.open_cooldown(self.now_ms()),
            // A concurrent failure may have opened a newer cooldown while this request ran.
            Succeed if endpoint.last_failure_ms == previous_failure => {
                endpoint.last_failure_ms = None
            }
            _ => {}
        }
    }
}

struct GatewayClient {
    gateway: Arc<UpstreamGateway>,
    route: String,
    timeout_ms: Option<u64>,
}

impl HttpClient for GatewayClient {
    fn execute_model<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.execute(request, signal)
    }

    fn execute<'a>(
        &'a self,
        mut request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        request.timeout_ms = request.timeout_ms.or(self.timeout_ms);
        Box::pin(self.gateway.dispatch(request, &self.route, signal))
    }
}

fn dispatch_result(result: &Result<HttpResponse, HttpError>) -> UpstreamFailoverDecision {
    use UpstreamFailoverDecision::*;
    match result {
        Ok(response) => classify_upstream_status(response.response.status),
        Err(error) => match error.status.map(classify_upstream_status) {
            Some(decision) if decision != Succeed => decision,
            _ if matches!(
                error.kind(),
                Some(TransportErrorKind::InvalidRequest | TransportErrorKind::Redirect)
            ) =>
            {
                AbortClientError
            }
            _ => RetryNextEndpoint,
        },
    }
}

fn set_gateway_headers(request: &mut HttpRequest, gateway_headers: &UpstreamGatewayHeaders) {
    const REPLACED: &[&str] = &[
        "api-key",
        "authorization",
        "cf-aig-authorization",
        "content-type",
        "cookie",
        "host",
        "proxy-authorization",
        "x-api-key",
        "x-goog-api-key",
    ];
    request.headers.retain(|(key, _)| {
        !REPLACED
            .iter()
            .any(|header| key.eq_ignore_ascii_case(header))
    });
    request.headers.extend(
        gateway_headers
            .as_pairs()
            .map(|(key, value)| (key.into(), value.into())),
    );
}

pub(crate) fn provider_retry_limit(options: &StreamOptions) -> Option<u32> {
    // Dispatch handles failover before returning the final HTTP result to the provider.
    options
        .upstream_gateway
        .as_ref()
        .map(|_| 0)
        .or(options.max_retries)
}
