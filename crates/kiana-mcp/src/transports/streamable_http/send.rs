//! JSON-RPC sends and initial HTTP transport negotiation.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use http::Method;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::auth_provider::{FetchResponse, McpTransportError};
use crate::jsonrpc::{is_json_rpc_request, value_to_json_rpc_id};
use crate::transports::DEFAULT_MAX_MESSAGE_BYTES;

use super::http::{HttpRoute, content_type, response_has_body};
use super::{
    HttpMode, HttpSession, TransportInner, connection_closed, parse_json_rpc_message_value,
};

enum StreamableSendError {
    Unsupported(McpTransportError),
    Other(McpTransportError),
}

impl From<McpTransportError> for StreamableSendError {
    fn from(error: McpTransportError) -> Self {
        Self::Other(error)
    }
}

impl TransportInner {
    /// `send(message, { signal })`（§17.4、§30.7）。
    ///
    /// 阶段：前置检查（`started` 且未 `closed`）→ 序列化并 POST → `check_response` 分类 →
    /// `capture_session` → 按消息种类与 `Content-Type` 分派。通知/响应分支丢弃体；请求分支在
    /// SSE 时 `tokio::spawn` 后台读取并立即返回，因此**答复不会出现在本次调用的返回值里**，
    /// 而是稍后经 `emit_message` 到达监听器。
    ///
    /// 返回 `Ok(())` 只表示消息已被接受（JSON 答复已派发完，或 SSE 已交给后台任务），**不**
    /// 表示调用方已经拿到 JSON-RPC 结果；网络/协议/分类错误都以 `Err` 返回。未 `start()` 或
    /// 已 `close()` 时返回 `McpConnectionClosedError`（消息 `MCP connection closed`）。
    pub(super) async fn send(
        self: &Arc<Self>,
        message: Value,
        signal: Option<CancellationToken>,
    ) -> Result<(), McpTransportError> {
        if !self.started.load(Ordering::SeqCst) || self.is_closed() {
            return Err(connection_closed());
        }
        let session = self.session();
        if self.mode == HttpMode::Legacy || session.legacy_endpoint.get().is_some() {
            return self.send_legacy(&session, message, signal.as_ref()).await;
        }
        let can_negotiate = is_json_rpc_request(&message)
            && message.get("method").and_then(Value::as_str) == Some("initialize")
            && session.session_id().is_none();
        let error = match self
            .send_streamable(&session, &message, signal.as_ref())
            .await
        {
            Ok(()) => return Ok(()),
            Err(StreamableSendError::Unsupported(error)) if can_negotiate => error,
            Err(StreamableSendError::Other(error) | StreamableSendError::Unsupported(error)) => {
                return Err(error);
            }
        };
        match self.mode {
            HttpMode::Auto => {
                self.open_legacy_endpoint(&session, signal.as_ref())
                    .await
                    .map_err(|fallback| {
                        // Preserve authentication, cancellation, and SSE endpoint errors. A
                        // plain HTTP rejection of the probe leaves the original failure intact.
                        if fallback.is_auth_required()
                            || fallback.as_mcp().is_some()
                            || fallback.status().is_none()
                        {
                            fallback
                        } else {
                            error
                        }
                    })?;
                self.send_legacy(&session, message, signal.as_ref()).await
            }
            HttpMode::Streamable if error.status() == Some(405) => Err(McpTransportError::http(
                405,
                format!(
                    "{error}. This endpoint may use MCP HTTP+SSE (2024-11-05). Enable legacy fallback or upgrade the server."
                ),
                error.body().unwrap_or_default(),
            )),
            _ => Err(error),
        }
    }

    async fn send_streamable(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
        message: &Value,
        signal: Option<&CancellationToken>,
    ) -> Result<(), StreamableSendError> {
        let body = kiana_json::js_object::stringify(message);
        let (mut response, sent_session) = self
            .authorized_fetch(
                session,
                HttpRoute::Streamable,
                Method::POST,
                vec![
                    (
                        "accept".to_owned(),
                        "application/json, text/event-stream".to_owned(),
                    ),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                Some(body),
                signal,
            )
            .await?;
        if let Err(error) = Self::check_response(&mut response, sent_session).await {
            if error.is_session_expired() {
                if self.manages_sessions() {
                    self.expire_session(session, &error)?;
                }
            } else if matches!(response.status(), 400 | 404 | 405 | 406 | 415 | 501) {
                return Err(StreamableSendError::Unsupported(error));
            }
            return Err(error.into());
        }
        if session.cancel.is_cancelled() {
            return Err(session.cancellation_error().into());
        }

        if !is_json_rpc_request(message) {
            session.capture_session(&response);
            // 通知与响应只被 202 确认，不带答复；忽略任何 body。
            response.discard().await;
            // 服务端→客户端的流只能在会话初始化之后打开。
            if !self.manages_sessions()
                && message.get("method").and_then(Value::as_str)
                    == Some("notifications/initialized")
            {
                self.start_get_stream(session);
            }
            return Ok(());
        }
        self.dispatch_streamable_response(session, message, response)
            .await
    }

    async fn dispatch_streamable_response(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
        message: &Value,
        mut response: FetchResponse,
    ) -> Result<(), StreamableSendError> {
        // 到这里响应一定是 2xx：`check_response` 已把其余状态变成错误。
        let status = response.status();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if status == 202 || status == 204 {
            // 2xx 里的 202/204 按传输契约表示服务器不会给出答复：请求方若继续等待就永远不会
            // 返回，因此在这里失败。
            return Err(McpTransportError::http(
                status,
                format!("MCP server accepted request {method} without a response"),
                "",
            )
            .into());
        }
        let content_type = content_type(&response);
        if content_type.as_deref() == Some("application/json") {
            // 205 不允许响应体，即使服务端发送了字节也不能用作 JSON-RPC 答复。
            if !response_has_body(&response) {
                return Err(McpTransportError::syntax(format!(
                    "The MCP server returned HTTP {status} without a JSON body for {method:?}. \
                     This request requires a JSON-RPC response. Check that the endpoint returns \
                     a response body for MCP requests."
                ))
                .into());
            }
            let body = response
                .read_bounded_json(
                    self.options
                        .max_message_bytes
                        .unwrap_or(DEFAULT_MAX_MESSAGE_BYTES),
                )
                .await?;
            let items = match body {
                Value::Array(items) => items,
                other => vec![other],
            };
            if session.cancel.is_cancelled() {
                return Err(session.cancellation_error().into());
            }
            session.capture_session(&response);
            for item in &items {
                // TS 的 `parseJsonRpcMessage` 校验后返回**原对象**；`emitMessage` 把它原样交给监听器。
                parse_json_rpc_message_value(item).map_err(McpTransportError::from)?;
                self.events.emit_message(item)?;
            }
            return Ok(());
        }
        // 只有类型与体同时满足才接管；任缺一项都落到函数末尾的统一错误
        // （例如 205 + text/event-stream：无体状态使 `response_has_body` 为 false）。
        if content_type.as_deref() == Some("text/event-stream")
            && response_has_body(&response)
            && let Some(stream) = response.take_stream()
        {
            // `is_json_rpc_request` 已保证 `id` 是合法 id，因此转换不会失败。
            let request_id = value_to_json_rpc_id(&message["id"])
                .expect("is_json_rpc_request guarantees a valid id");
            session.capture_session(&response);
            if self.manages_sessions() {
                return self
                    .consume_response_stream(session, stream, request_id)
                    .await
                    .map_err(Into::into);
            }
            let inner = Arc::clone(self);
            let session = Arc::clone(session);
            // `void this.consumeResponseStream(...)`：立即返回，答复经 emitMessage 异步到达。
            tokio::spawn(async move {
                // TS 是未处理的 promise rejection（同样不会回到请求方）；这里丢弃监听器错误。
                let _ = inner
                    .consume_response_stream(&session, stream, request_id)
                    .await;
            });
            return Ok(());
        }
        response.discard().await;
        Err(StreamableSendError::Unsupported(McpTransportError::http(
            status,
            format!(
                "Unsupported MCP response content type: {}",
                content_type.as_deref().unwrap_or("missing")
            ),
            "",
        )))
    }
}
