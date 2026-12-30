//! 把 HTTP 状态与底层连接错误分开表示，供多个提供商共用重试判断和诊断提示。

use url::{Host, Url};

use super::reqwest_client::{ABORTED_MESSAGE, TIMEOUT_MESSAGE};

/// Why the HTTP transport could not complete a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportErrorKind {
    DnsFailed,
    TlsCertificate,
    TlsHandshake,
    ProxyAuthentication,
    ProxyFailed,
    ConnectionRefused,
    ConnectionReset,
    Network,
    Timeout,
    InvalidRequest,
    ModelDispatchBlocked,
    Redirect,
}

impl TransportErrorKind {
    /// Whether another attempt can succeed without a configuration change.
    pub const fn is_retryable(self) -> bool {
        matches!(self, Self::ConnectionReset | Self::Network | Self::Timeout)
    }

    fn guidance(self, local: bool) -> (&'static str, &'static str) {
        match self {
            Self::DnsFailed => (
                "Network error during DNS lookup",
                "Check the hostname in `baseUrl`, your DNS or VPN connection, and `HTTP_PROXY` / `HTTPS_PROXY` settings",
            ),
            Self::TlsCertificate => (
                "TLS certificate validation failed",
                "Check the server certificate and system clock. For an enterprise HTTPS proxy, use `SSL_CERT_FILE=/path/to/company-ca.pem` on Linux or install its trusted CA in the system trust store on Windows or macOS, then retry",
            ),
            Self::TlsHandshake => (
                "TLS negotiation failed",
                "Verify the server accepts HTTPS on that port, and check your TLS or enterprise proxy settings",
            ),
            Self::ProxyAuthentication => (
                "The network proxy requires authentication (HTTP 407)",
                "Check the credentials and URL configured in `HTTP_PROXY` / `HTTPS_PROXY`, then retry",
            ),
            Self::ProxyFailed => (
                "The network proxy connection failed",
                "Check the proxy address and connectivity in `HTTP_PROXY` / `HTTPS_PROXY`, or the bypass list in `NO_PROXY`",
            ),
            Self::ConnectionRefused if local => (
                "Network error from a refused connection to the local service",
                "Start the local model service (for Ollama, run `ollama serve`) and verify its listening port matches the endpoint",
            ),
            Self::ConnectionRefused => (
                "Network error from a refused connection",
                "Check that the server is running and listening on this port, then check your firewall or proxy settings",
            ),
            Self::ConnectionReset => (
                "Network error from a connection reset before the request completed",
                "Retry once and check the server or proxy logs if the connection keeps dropping",
            ),
            Self::Network => (
                "Network error prevented the request from completing",
                "Verify the endpoint is reachable and check the server, firewall, and proxy settings",
            ),
            Self::Timeout => (
                "The network request timed out",
                "Check whether the server is reachable and responding, then increase the request timeout if the server needs longer",
            ),
            Self::InvalidRequest => (
                "The HTTP request configuration is invalid",
                "Check that `baseUrl` is an absolute HTTP(S) URL and review the configured request method and headers",
            ),
            Self::ModelDispatchBlocked => (
                "Background model request blocked",
                "Check the background task closeout permission",
            ),
            Self::Redirect => (
                "The server returned an invalid or excessive series of redirects",
                "Check `baseUrl` and configure the final HTTPS endpoint directly",
            ),
        }
    }
}

/// HTTP failure with an optional structured transport diagnosis.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct HttpError {
    pub message: String,
    /// The HTTP status when response headers have already arrived.
    pub status: Option<u16>,
    kind: Option<TransportErrorKind>,
    endpoint: Option<String>,
}

impl HttpError {
    /// Constructs an unclassified error, including messages from custom HTTP clients.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            kind: None,
            endpoint: None,
        }
    }

    /// The model payload was blocked before submission and should not be retried.
    pub fn model_blocked(reason: impl Into<String>) -> Self {
        Self {
            kind: Some(TransportErrorKind::ModelDispatchBlocked),
            ..Self::new(reason)
        }
    }

    /// Constructs an unclassified error after response headers have arrived.
    pub fn with_status(message: impl Into<String>, status: u16) -> Self {
        Self::new(message).with_response_status(Some(status))
    }

    /// Constructs a transport diagnosis. Only the URL's scheme, host and port are retained.
    pub fn transport(kind: TransportErrorKind, url: &str) -> Self {
        Self::at_url(kind, Url::parse(url).ok().as_ref())
    }

    pub(super) fn at_url(kind: TransportErrorKind, url: Option<&Url>) -> Self {
        let local = match url.and_then(Url::host) {
            Some(Host::Domain(host)) => {
                host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
            }
            Some(Host::Ipv4(addr)) => addr.is_loopback(),
            Some(Host::Ipv6(addr)) => addr.is_loopback(),
            None => false,
        };
        let endpoint = url
            .filter(|url| matches!(url.scheme(), "http" | "https" | "ws" | "wss"))
            .map(|url| url.origin().ascii_serialization())
            .filter(|origin| origin != "null");
        let (reason, action) = kind.guidance(local);
        let target = endpoint.as_deref().unwrap_or("unavailable");
        Self {
            message: format!("{reason}. Target endpoint {target}. {action}."),
            status: None,
            kind: Some(kind),
            endpoint,
        }
    }

    pub fn with_response_status(mut self, status: Option<u16>) -> Self {
        self.status = status;
        self
    }

    pub const fn kind(&self) -> Option<TransportErrorKind> {
        self.kind
    }

    /// Recognize local transport failures after a provider converts its
    /// structured error to the string carried by an assistant message.
    pub fn unreachable_endpoint(message: &str) -> bool {
        let Some((reason, _)) = message.split_once(". Target endpoint ") else {
            return false;
        };
        [
            TransportErrorKind::DnsFailed,
            TransportErrorKind::ConnectionRefused,
        ]
        .iter()
        .any(|kind| {
            reason.ends_with(kind.guidance(false).0) || reason.ends_with(kind.guidance(true).0)
        })
    }

    /// Returns the diagnostic origin, with all request credentials and other URL components removed.
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// Whether the classified failure is transient. Unclassified errors use the caller's policy.
    pub fn is_retryable(&self) -> bool {
        self.kind.is_some_and(TransportErrorKind::is_retryable)
    }

    /// Adapts a transport retry decision to the provider retry layer's header override.
    pub(crate) fn retry_override(&self) -> crate::utils::provider_retry::HeaderLookup {
        let retryable = self.kind()?.is_retryable();
        Some(std::sync::Arc::new(move |name| {
            (name == "x-should-retry").then(|| retryable.to_string())
        }))
    }

    pub fn is_timeout(&self) -> bool {
        self.kind == Some(TransportErrorKind::Timeout)
            || (self.kind.is_none() && self.message == TIMEOUT_MESSAGE)
    }

    pub fn is_aborted(&self) -> bool {
        self.kind.is_none() && self.message == ABORTED_MESSAGE
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpError, TransportErrorKind};

    #[test]
    fn transport_diagnostics_retain_only_origin() {
        let error = HttpError::transport(
            TransportErrorKind::ConnectionRefused,
            "http://private-user:private-pass@[::1]:11434/v1/private-key?key=private-query#private-fragment",
        );
        assert_eq!(error.kind(), Some(TransportErrorKind::ConnectionRefused));
        assert_eq!(error.endpoint(), Some("http://[::1]:11434"));
        assert!(error.message.contains("local service"));
        assert!(error.message.contains("`ollama serve`"));
        assert!(!format!("{error:?}").contains("private-"));
        assert!(!error.is_retryable());
        assert!(!TransportErrorKind::DnsFailed.is_retryable());
        assert!(TransportErrorKind::Timeout.is_retryable());
    }

    #[test]
    fn invalid_url_input_is_never_echoed() {
        let error = HttpError::transport(TransportErrorKind::InvalidRequest, "secret-value");
        assert_eq!(error.endpoint(), None);
        assert!(error.message.contains("`baseUrl`"));
        assert!(!error.message.contains("secret-value"));
        assert!(!error.is_retryable());
    }
}
