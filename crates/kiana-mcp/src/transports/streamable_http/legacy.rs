use std::sync::{Arc, Mutex, PoisonError};

use http::Method;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{McpTransportError, validate_remote_target};
use crate::protocol_types::SupportedProtocolVersion;

use super::http::{HttpRoute, aborted, content_type, response_has_body};
use super::streams::parse_sse_message;
use super::{ConsumeSseOptions, HttpSession, SseEvent, TransportInner, consume_sse_stream, error};

impl TransportInner {
    pub(super) async fn open_legacy_endpoint(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
        signal: Option<&CancellationToken>,
    ) -> Result<(), McpTransportError> {
        let open = session
            .legacy_endpoint
            .get_or_try_init(|| self.read_legacy_endpoint(session));
        let result = if let Some(signal) = signal {
            tokio::select! {
                biased;
                _ = signal.cancelled() => return Err(aborted()),
                result = open => result,
            }
        } else {
            open.await
        };
        result.map(|_| ())
    }

    async fn read_legacy_endpoint(
        self: &Arc<Self>,
        session: &HttpSession,
    ) -> Result<Url, McpTransportError> {
        let (mut response, _) = self
            .authorized_fetch(
                session,
                HttpRoute::LegacyGet,
                Method::GET,
                vec![("accept".to_owned(), "text/event-stream".to_owned())],
                None,
                None,
            )
            .await?;
        Self::check_response(&mut response, false).await?;
        let mime = content_type(&response);
        if mime.as_deref() != Some("text/event-stream") || !response_has_body(&response) {
            return Err(McpTransportError::http(
                response.status(),
                format!(
                    "Expected a legacy MCP SSE stream, got {}",
                    mime.as_deref().unwrap_or("no content type")
                ),
                "",
            ));
        }
        let base = response.effective_url().unwrap_or(&self.url).clone();
        let stream = response
            .take_stream()
            .ok_or_else(|| error("Legacy MCP SSE response is missing its stream"))?;
        let cancel = session.cancel.child_token();
        let startup_guard = cancel.clone().drop_guard();
        let (endpoint_tx, endpoint_rx) = oneshot::channel();
        let pending_endpoint = Arc::new(Mutex::new(Some(endpoint_tx)));
        let endpoint_for_event = Arc::clone(&pending_endpoint);
        let inner = Arc::clone(self);
        let event_cancel = cancel.clone();
        let options = ConsumeSseOptions {
            max_event_bytes: self.options.max_message_bytes,
            cancel: Some(cancel.clone()),
            on_event: Some(Arc::new(move |event: SseEvent| {
                if event_cancel.is_cancelled() {
                    return Ok(());
                }
                let mut pending = endpoint_for_event
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if pending.is_some() {
                    if event.event.as_deref() == Some("endpoint") {
                        let target = resolve_endpoint(&inner.url, &base, &event.data)?;
                        if let Some(sender) = pending.take() {
                            let _ = sender.send(Ok(target));
                        }
                    }
                    return Ok(());
                }
                drop(pending);
                if let Some(message) = parse_sse_message(&inner.events, event)? {
                    inner.events.emit_message(&message)?;
                }
                Ok(())
            })),
            ..ConsumeSseOptions::default()
        };
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            let result = consume_sse_stream(stream, options).await;
            if cancel.is_cancelled() {
                return;
            }
            let sender = pending_endpoint
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(sender) = sender {
                let error = result.err().unwrap_or_else(|| {
                    error("Legacy MCP SSE stream ended before an endpoint event arrived")
                });
                let _ = sender.send(Err(error));
            } else {
                let error = result
                    .err()
                    .unwrap_or_else(|| error("Legacy MCP SSE stream closed"));
                let _ = inner.events.emit_error(&error);
                let _ = inner.close().await;
            }
        });
        let endpoint = tokio::select! {
            biased;
            _ = session.cancel.cancelled() => return Err(session.cancellation_error()),
            endpoint = endpoint_rx => endpoint.map_err(|_| error("Legacy MCP SSE endpoint negotiation was interrupted"))??,
        };
        let _ = startup_guard.disarm();
        Ok(endpoint)
    }

    pub(super) async fn send_legacy(
        &self,
        session: &HttpSession,
        mut message: Value,
        signal: Option<&CancellationToken>,
    ) -> Result<(), McpTransportError> {
        let endpoint = session
            .legacy_endpoint
            .get()
            .ok_or_else(|| error("Legacy MCP SSE has not received its POST endpoint"))?;
        if message.get("method").and_then(Value::as_str) == Some("initialize")
            && let Some(params) = message.get_mut("params").and_then(Value::as_object_mut)
        {
            params.insert(
                "protocolVersion".to_owned(),
                Value::from(SupportedProtocolVersion::V2024_11_05.as_str()),
            );
        }
        let (mut response, _) = self
            .authorized_fetch(
                session,
                HttpRoute::LegacyPost(endpoint),
                Method::POST,
                vec![("content-type".to_owned(), "application/json".to_owned())],
                Some(kiana_json::js_object::stringify(&message)),
                signal,
            )
            .await?;
        Self::check_response(&mut response, false).await?;
        // The POST only acknowledges delivery. Responses arrive on the established SSE stream.
        response.discard().await;
        Ok(())
    }
}

fn resolve_endpoint(source: &Url, base: &Url, data: &str) -> Result<Url, McpTransportError> {
    let data = data.trim();
    if data.is_empty() || data.contains('\\') || data.chars().any(char::is_control) {
        return Err(error("Invalid POST endpoint URI in legacy MCP SSE event"));
    }
    let target = base
        .join(data)
        .map_err(|_| error("Invalid POST endpoint URI in legacy MCP SSE event"))?;
    if target.origin() != source.origin() {
        return Err(error("Legacy MCP SSE refused a cross-origin POST endpoint"));
    }
    if !target.username().is_empty() || target.password().is_some() || target.fragment().is_some() {
        return Err(error(
            "Legacy MCP SSE POST endpoint cannot include credentials or a fragment",
        ));
    }
    validate_remote_target(source, &target).map_err(McpTransportError::network)?;
    Ok(target)
}
