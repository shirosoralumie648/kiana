//! Validates relay WebSocket endpoints and supplies reconnect timing.

use std::{fmt, net::Ipv6Addr, time::Duration};

use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, client_async_with_config, connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderValue, Uri, header::AUTHORIZATION},
        protocol::WebSocketConfig,
    },
};

use kiana_protocol::mesh_sync::MAX_MESH_FRAME_BYTES;

use super::MeshClientError;

/// WebSocket stream over a direct or TLS-protected TCP connection to the relay.
pub type MeshRelaySocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// An outbound WebSocket URL validated before constructing a device-authenticated request.
#[derive(Clone, PartialEq, Eq)]
pub struct MeshRelayEndpoint(String);

impl MeshRelayEndpoint {
    /// Validates a WebSocket URL, allowing unencrypted loopback only when explicitly requested.
    pub fn parse(url: &str, allow_insecure_loopback: bool) -> Result<Self, MeshClientError> {
        use MeshClientError::{InsecureEndpoint, InvalidEndpoint};

        let (scheme, rest) = url.split_once("://").ok_or(InvalidEndpoint)?;
        if !matches!(scheme, "ws" | "wss")
            || rest.contains(['\\', '#'])
            || rest.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(InvalidEndpoint);
        }
        let authority = rest.split(['/', '?']).next().ok_or(InvalidEndpoint)?;
        if authority.contains('@') || authority.ends_with(':') {
            return Err(InvalidEndpoint);
        }
        let uri: Uri = url.parse().map_err(|_| InvalidEndpoint)?;
        let host = uri
            .host()
            .filter(|host| valid_host(host))
            .ok_or(InvalidEndpoint)?;
        if (uri
            .authority()
            .is_some_and(|part| part.as_str().len() != host.len())
            && uri.port_u16().is_none())
            || uri.port_u16() == Some(0)
        {
            return Err(InvalidEndpoint);
        }
        if scheme == "ws"
            && !(allow_insecure_loopback
                && (matches!(host, "127.0.0.1" | "[::1]")
                    || host.eq_ignore_ascii_case("localhost")))
        {
            return Err(InsecureEndpoint);
        }
        Ok(Self(url.to_owned()))
    }

    /// Returns the validated relay URL.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Open the Worker device WebSocket with an in-memory enrollment token.
    pub async fn connect(&self, bearer_token: &str) -> Result<MeshRelaySocket, MeshClientError> {
        if bearer_token.is_empty() || bearer_token.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(MeshClientError::InvalidCredential);
        }
        let mut request = self
            .as_str()
            .into_client_request()
            .map_err(|_| MeshClientError::InvalidEndpoint)?;
        let mut authorization = HeaderValue::from_str(&format!("Bearer {bearer_token}"))
            .map_err(|_| MeshClientError::InvalidCredential)?;
        authorization.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, authorization);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESH_FRAME_BYTES))
            .max_frame_size(Some(MAX_MESH_FRAME_BYTES));
        let result = if request.uri().scheme_str() == Some("ws") {
            // Pin the test exception to an IP literal, even if local DNS is overridden.
            let port = request.uri().port_u16().unwrap_or(80);
            let address = if request.uri().host() == Some("[::1]") {
                std::net::SocketAddr::from((Ipv6Addr::LOCALHOST, port))
            } else {
                std::net::SocketAddr::from(([127, 0, 0, 1], port))
            };
            let tcp = TcpStream::connect(address)
                .await
                .map_err(|_| MeshClientError::Transport)?;
            client_async_with_config(request, MaybeTlsStream::Plain(tcp), Some(config)).await
        } else {
            connect_async_with_config(request, Some(config), false).await
        };
        result
            .map(|(socket, _)| socket)
            .map_err(|_| MeshClientError::Transport)
    }
}

impl fmt::Debug for MeshRelayEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("MeshRelayEndpoint")
            .field(&self.0.split('?').next().unwrap_or_default())
            .finish()
    }
}

fn valid_host(host: &str) -> bool {
    if let Some(address) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        return address.parse::<Ipv6Addr>().is_ok();
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Timing for relay reconnect attempts and heartbeat expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshReconnectPolicy {
    pub initial_delay: Duration,
    pub max_delay: Duration,
    pub max_jitter: Duration,
    pub heartbeat_timeout: Duration,
}

impl Default for MeshReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            max_jitter: Duration::from_millis(250),
            heartbeat_timeout: Duration::from_secs(60),
        }
    }
}

impl MeshReconnectPolicy {
    /// Calculate a zero-based retry delay with deterministic positive jitter.
    pub fn reconnect_delay(&self, attempt: u32, jitter_seed: u64) -> Duration {
        let mut delay = self.initial_delay.min(self.max_delay);
        for _ in 0..attempt.min(128) {
            if delay.is_zero() || delay == self.max_delay {
                break;
            }
            delay = delay.saturating_mul(2).min(self.max_delay);
        }
        let mixed = jitter_seed
            .wrapping_add(u64::from(attempt))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let jitter_bound = self.max_jitter.as_nanos().min(u128::from(u64::MAX));
        let jitter = u128::from(mixed ^ (mixed >> 32)) % (jitter_bound + 1);
        delay
            .saturating_add(Duration::from_nanos(jitter as u64))
            .min(self.max_delay)
    }

    /// Reports whether the elapsed time has reached the heartbeat deadline.
    pub fn heartbeat_timed_out(&self, elapsed: Duration) -> bool {
        elapsed >= self.heartbeat_timeout
    }
}
