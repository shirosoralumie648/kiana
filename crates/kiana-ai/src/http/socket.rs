//! Socket establishment is separate from the provider-specific pool, deadlines,
//! and cancellation. Platforms can supply a socket without linking a TCP stack.
use super::BoxFuture;
use crate::error::AiError;

pub trait WebSocketTransport: Send + Sync {
    type Socket;

    fn connect<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<Self::Socket, AiError>>;
}

#[cfg(not(target_arch = "wasm32"))]
pub struct NativeWebSocket;

#[cfg(not(target_arch = "wasm32"))]
impl WebSocketTransport for NativeWebSocket {
    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    fn connect<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<Self::Socket, AiError>> {
        use crate::error::AiErrorKind;
        Box::pin(async move {
            use tokio_tungstenite::tungstenite::client::IntoClientRequest;
            let mut request = url
                .into_client_request()
                .map_err(|error| AiError::new(AiErrorKind::Transport, error.to_string()))?;
            for (name, value) in headers {
                if let (Ok(name), Ok(value)) = (
                    tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes()),
                    tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value),
                ) {
                    request.headers_mut().insert(name, value);
                }
            }

            tokio_tungstenite::connect_async(request)
                .await
                .map(|(socket, _)| socket)
                .map_err(|error| AiError::new(AiErrorKind::Transport, error.to_string()))
        })
    }
}
