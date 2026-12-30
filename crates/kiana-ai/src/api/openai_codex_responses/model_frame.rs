//! Dispatch a model frame only once the WebSocket is ready to accept it.

use super::{AiError, AiErrorKind, WsMessage, WsSocket};
use futures::SinkExt;
use serde_json::{Map, Value};

pub(super) async fn send_websocket_model_frame(
    socket: &mut WsSocket,
    body: &Value,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> Result<Option<crate::http::DispatchReceipt>, Box<AiError>> {
    use futures::Sink;
    use std::{future::poll_fn, pin::Pin};

    // Caller-projected payload fields have precedence, matching the Codex adapter.
    let mut event = Map::new();
    event.insert("type".into(), Value::String("response.create".into()));
    if let Some(body) = body.as_object() {
        event.extend(body.clone());
    }
    let frame = kiana_json::js_object::stringify(&Value::Object(event));
    let wire_error = |error: tokio_tungstenite::tungstenite::Error| {
        AiError::new(AiErrorKind::Transport, error.to_string())
    };
    let send = async {
        poll_fn(|cx| Pin::new(&mut *socket).poll_ready(cx))
            .await
            .map_err(wire_error)?;
        let (sent, receipt) = crate::http::dispatch_model_attempt(
            async { Pin::new(&mut *socket).start_send(WsMessage::Text(frame.into())) },
            signal,
        )
        .await
        .map_err(|error| {
            AiError::new(AiErrorKind::Other, error.message).with_name("ModelDispatchBlocked")
        })?;
        sent.map_err(wire_error)?;
        socket.flush().await.map_err(wire_error)?;
        Ok(receipt)
    };
    match signal {
        Some(signal) => tokio::select! {
            biased;
            _ = signal.cancelled() => Err(Box::new(AiError::aborted("Request was aborted"))),
            sent = send => sent.map_err(Box::new),
        },
        None => send.await.map_err(Box::new),
    }
}
