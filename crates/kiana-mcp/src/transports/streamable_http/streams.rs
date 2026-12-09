use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::Method;
use serde_json::{Value, json};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{JsonRpcErrorCodes, JsonRpcId, is_json_rpc_response, value_to_json_rpc_id};
use crate::transports::TransportEvents;

use super::http::{HttpRoute, content_type, response_has_body};
use super::{
    ConsumeSseOptions, DEFAULT_RECONNECT_INITIAL_DELAY_MS, DEFAULT_RECONNECT_MAX_DELAY_MS,
    DEFAULT_RECONNECT_MAX_RETRIES, HttpSession, SseEvent, TransportInner, consume_sse_stream,
    error, parse_json_rpc_message_value,
};

/// `StreamCursor`：一条 SSE 流的恢复状态。
///
/// 响应流按请求持有一个，GET 流按 transport 持有一个；`on_event`/`on_id`/`on_retry` 回调与
/// 重连循环都要读写它，因此外面套了 `Arc<Mutex<…>>`。锁只包住单次字段读写：回调是同步
/// 函数，循环在 await（`sleep`/`open_sse_stream`）之前就释放了锁。
#[derive(Default)]
struct StreamCursor {
    last_event_id: Option<String>,
    /// 服务器给过的 `retry`（毫秒；可能是 `Infinity`）。
    retry_ms: Option<f64>,
    /// 自（重新）打开以来是否成功投递过 JSON-RPC 消息。
    received: bool,
}

/// `consumeSse` 的 `onMessage?(message)`。
type SseMessageHandler = Arc<dyn Fn(&Value) + Send + Sync>;

pub(super) fn parse_sse_message(
    events: &TransportEvents,
    event: SseEvent,
) -> Result<Option<Value>, McpTransportError> {
    if kiana_json::js_string::js_trim(&event.data).is_empty()
        || event.event.as_deref().is_some_and(|name| name != "message")
    {
        return Ok(None);
    }
    let value = match kiana_json::js_parse::parse(&event.data) {
        Ok(value) => value,
        Err(_) => {
            events.emit_error(&McpTransportError::syntax(
                "Invalid JSON in an MCP server-sent event. The event's data must be a \
                 JSON-RPC message. Check the server's event formatting and error logs.",
            ))?;
            return Ok(None);
        }
    };
    if let Err(error) = parse_json_rpc_message_value(&value) {
        events.emit_error(&McpTransportError::from(error))?;
        return Ok(None);
    }
    Ok(Some(value))
}

impl TransportInner {
    /// `consumeSse(stream, cursor, onMessage?)`（§17.8）。
    ///
    /// 把 `TransportEvents`、重连游标与 SSE 解析器接起来的适配层。`on_event` 按顺序做：
    /// 1. 跳过空 data 与自定义事件，完整事件块仍可更新恢复点。
    /// 2. JSON 解码或 JSON-RPC 校验失败时发出错误并继续读流。
    /// 3. 合法消息先用于匹配请求答复，再投递给监听器。成功投递才计入重连进度。
    ///
    /// `cancel` 用 transport 的令牌：`close()` 会结束读循环并返回 `Ok(())`。
    async fn consume_sse(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
        stream: crate::auth_provider::FetchByteStream,
        cursor: Arc<Mutex<StreamCursor>>,
        on_message: Option<SseMessageHandler>,
    ) -> Result<(), McpTransportError> {
        let id_cursor = Arc::clone(&cursor);
        let retry_cursor = Arc::clone(&cursor);
        let received_cursor = Arc::clone(&cursor);
        let inner = Arc::clone(self);
        let cancel = session.cancel.clone();
        let options = ConsumeSseOptions {
            max_event_bytes: self.options.max_message_bytes,
            on_event: Some(Arc::new(move |event: SseEvent| {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                let Some(value) = parse_sse_message(&inner.events, event)? else {
                    return Ok(());
                };
                // 响应流用这个回调记录 answered；代码顺序是先记录、再 emit_message。
                if let Some(on_message) = &on_message {
                    on_message(&value);
                }
                inner.events.emit_message(&value)?;
                if let Ok(mut state) = received_cursor.lock() {
                    state.received = true;
                }
                Ok(())
            })),
            on_id: Some(Arc::new(move |id: &str| {
                if let Ok(mut state) = id_cursor.lock() {
                    state.last_event_id = (!id.is_empty()).then(|| id.to_owned());
                }
            })),
            on_retry: Some(Arc::new(move |delay_ms: f64| {
                if let Ok(mut state) = retry_cursor.lock() {
                    state.retry_ms = Some(delay_ms);
                }
            })),
            cancel: Some(session.cancel.clone()),
        };
        consume_sse_stream(stream, options).await
    }

    /// `consumeResponseStream(body, requestId)`（§17.9）：读一个请求的 SSE 答复，必要时用 GET
    /// 与 `Last-Event-ID` 恢复；最终仍无答复则合成一个 `-32603` 错误响应。
    ///
    /// 循环状态：
    /// - `answered`：`on_message` 看到 id 匹配的 JSON-RPC **响应**时置位（不区分 result/error）；
    /// - `cursor.last_event_id`：由完整事件块的 `id:` 字段更新，没有它就无法续读；
    /// - `cursor.retry_ms`：服务器给的 `retry:`，优先于指数退避；
    /// - `attempt`：连续无进展的重试次数，投递合法消息且前进到新恢复点时归零；
    /// - `failure`：最近一次流错误；既用于 `is_retryable` 判定是否继续重连，也用于最终
    ///   合成错误响应时的摘要。
    ///
    /// 退出条件（任一）：已答复、已 `close()`、流错误不可重试、没有 `last_event_id`、
    /// 服务器不支持 GET、或 `attempt` 达到 `max_retries`。正常 EOF 但尚未答复时只要有
    /// `last_event_id` 就继续续读。已关闭时收尾返回 `Ok(())`，不会合成错误响应。
    pub(super) async fn consume_response_stream(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
        body: crate::auth_provider::FetchByteStream,
        request_id: JsonRpcId,
    ) -> Result<(), McpTransportError> {
        let cursor = Arc::new(Mutex::new(StreamCursor::default()));
        let answered = Arc::new(AtomicBool::new(false));
        let answered_flag = Arc::clone(&answered);
        let wanted = request_id.clone();
        let on_message: SseMessageHandler = Arc::new(move |message: &Value| {
            if is_json_rpc_response(message)
                && value_to_json_rpc_id(&message["id"]).is_some_and(|id| id == wanted)
            {
                answered_flag.store(true, Ordering::SeqCst);
            }
        });
        let mut stream = Some(body);
        let mut failure: Option<McpTransportError> = None;
        let mut attempt: u32 = 0;
        let mut resume_from = None;
        loop {
            if let Some(current) = stream.take() {
                match self
                    .consume_sse(
                        session,
                        current,
                        Arc::clone(&cursor),
                        Some(Arc::clone(&on_message)),
                    )
                    .await
                {
                    Ok(()) => failure = None,
                    Err(error) => failure = Some(error),
                }
            }
            // 最常见的退出点：答复已到，或 transport 已被关闭。
            if answered.load(Ordering::SeqCst) {
                return Ok(());
            }
            if session.cancel.is_cancelled() {
                return if self.manages_sessions() {
                    Err(session.cancellation_error())
                } else {
                    Ok(())
                };
            }
            if let Some(expired) = failure
                .as_ref()
                .filter(|reason| reason.is_session_expired())
            {
                let reported = self.expire_session(session, expired);
                return if self.manages_sessions() {
                    Err(expired.clone())
                } else {
                    reported
                };
            }
            if failure.as_ref().is_some_and(|error| !is_retryable(error)) {
                break;
            }
            let (last_event_id, received, retry_ms) = {
                let Ok(mut state) = cursor.lock() else {
                    return Ok(());
                };
                (
                    state.last_event_id.clone(),
                    std::mem::take(&mut state.received),
                    state.retry_ms,
                )
            };
            if received && last_event_id != resume_from {
                attempt = 0;
            }
            // 没有恢复点：即使想续读也不知道从哪里开始。
            let Some(last_event_id) = last_event_id else {
                break;
            };
            if attempt >= self.max_retries() {
                break;
            }
            let delay = self.reconnect_delay(attempt, retry_ms);
            attempt += 1;
            // 等待期间 close() 会取消令牌：`sleep` 返回 false，静默退出。
            if !Self::sleep(session, delay).await {
                return if self.manages_sessions() {
                    Err(session.cancellation_error())
                } else {
                    Ok(())
                };
            }
            resume_from = Some(last_event_id);
            match self.open_sse_stream(session, resume_from.as_deref()).await {
                Ok(Some(reopened)) => stream = Some(reopened),
                Ok(None) => {
                    failure = Some(error("server does not support GET streams (HTTP 405)"));
                    break;
                }
                Err(error) => failure = Some(error),
            }
        }
        self.finish_failed_response_stream(session, request_id, failure.as_ref())
    }

    fn finish_failed_response_stream(
        &self,
        session: &HttpSession,
        request_id: JsonRpcId,
        failure: Option<&McpTransportError>,
    ) -> Result<(), McpTransportError> {
        // close() 之后不再合成错误：请求方已不再等待，报错只会制造噪声。
        if session.cancel.is_cancelled() {
            return if self.manages_sessions() {
                Err(session.cancellation_error())
            } else {
                Ok(())
            };
        }
        let reason = match failure {
            None => "stream ended without a response".to_owned(),
            Some(error) => error.message(),
        };
        // 走到这里说明流已无法恢复：让等待答复的调用方以一条 JSON-RPC 错误结束。
        let response = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {
                "code": JsonRpcErrorCodes::INTERNAL_ERROR,
                "message": format!("MCP response stream failed: {reason}"),
            },
        });
        self.events.emit_message(&response)
    }

    /// `startGetStream()`：初始化完成后的服务端→客户端流（只能启动一次）。
    ///
    /// `open_get_stream: Some(false)` 或已 `close()` 时不启动；`get_stream_started` 用
    /// `swap(true)` 做一次性闸门，因此重复（或并发）调用只 spawn 一个任务。任务返回的错误被
    /// 丢弃（与 TS 的 `void` promise 一致），需要上报的错误在 `run_get_stream` 里经
    /// `emit_error` 发出。
    pub(super) fn start_get_stream(self: &Arc<Self>, session: &Arc<HttpSession>) {
        if self.options.open_get_stream == Some(false) || session.cancel.is_cancelled() {
            return;
        }
        if session.get_stream_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let inner = Arc::clone(self);
        let session = Arc::clone(session);
        tokio::spawn(async move {
            // TS 的 `void this.runGetStream()`：promise 的错误不会回来，这里同样丢弃。
            let _ = inner.run_get_stream(&session).await;
        });
    }

    /// `runGetStream()`（§17.10）：保持服务端→客户端流，断开时按退避重连。
    ///
    /// 状态机：每轮先用 `cursor.last_event_id` 打开 GET 流；流结束（正常或错误）后清掉
    /// `received`，再决定是否重连。
    /// - `Ok(None)`（405）：服务器不提供 GET 流，静默返回；
    /// - 不可重试错误或重试耗尽：发出错误并关闭传输；
    /// - 正常结束的流成功投递过合法消息，或持续超过重连延迟上限，才重置连续失败计数；
    /// - `sleep` 被 `close()` 取消：直接返回，不报错。
    ///
    /// `cursor` 跨重连保留（`last_event_id`/`retry_ms`）；`opened_at` 每轮重新取。
    async fn run_get_stream(
        self: &Arc<Self>,
        session: &Arc<HttpSession>,
    ) -> Result<(), McpTransportError> {
        let cursor = Arc::new(Mutex::new(StreamCursor::default()));
        let mut attempt: u32 = 0;
        while !session.cancel.is_cancelled() {
            let last_event_id = cursor
                .lock()
                .ok()
                .and_then(|state| state.last_event_id.clone());
            let outcome = match self
                .open_sse_stream(session, last_event_id.as_deref())
                .await
            {
                Ok(None) => return Ok(()),
                Ok(Some(stream)) => {
                    let opened_at = tokio::time::Instant::now();
                    let result = self
                        .consume_sse(session, stream, Arc::clone(&cursor), None)
                        .await;
                    let received = cursor
                        .lock()
                        .ok()
                        .is_some_and(|mut state| std::mem::take(&mut state.received));
                    if result.is_ok()
                        && (received || opened_at.elapsed() >= reconnect_wait(self.max_delay()))
                    {
                        attempt = 0;
                    }
                    result
                }
                Err(error) => Err(error),
            };
            if session.cancel.is_cancelled() {
                return Ok(());
            }
            if let Err(reason) = outcome {
                if reason.is_session_expired() {
                    return self.expire_session(session, &reason);
                }
                if !is_retryable(&reason) {
                    return self.events.emit_error(&reason);
                }
            }
            if attempt >= self.max_retries() {
                let reason = error("MCP server-to-client stream dropped and could not be reopened");
                return self.close_after_get_failure(session, &reason).await;
            }
            let retry_ms = cursor.lock().ok().and_then(|state| state.retry_ms);
            let delay = self.reconnect_delay(attempt, retry_ms);
            attempt += 1;
            if !Self::sleep(session, delay).await {
                return Ok(());
            }
        }
        Ok(())
    }

    pub(super) fn expire_session(
        &self,
        session: &HttpSession,
        reason: &McpTransportError,
    ) -> Result<(), McpTransportError> {
        if self.manages_sessions() {
            {
                let mut expired = session
                    .expired
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if expired.is_some() || session.cancel.is_cancelled() {
                    return Ok(());
                }
                *expired = Some(reason.clone());
                session.cancel.cancel();
            }
            return self.events.emit_error(reason);
        }
        if !self.begin_close() {
            return Ok(());
        }
        // 会话已经失效，无需发 DELETE。错误监听器返回失败时仍要通知关闭。
        let reported = self.events.emit_error(reason);
        reported.and(self.events.emit_close())
    }

    async fn close_after_get_failure(
        &self,
        session: &HttpSession,
        reason: &McpTransportError,
    ) -> Result<(), McpTransportError> {
        if session.cancel.is_cancelled() {
            return Ok(());
        }
        let reported = self.events.emit_error(reason);
        reported.and(self.close().await)
    }

    /// `openSseStream(lastEventId)`（§17.11）：405 时返回 `None`（没有 GET 流）。
    ///
    /// 405 停止重连，响应流恢复失败时通知等待答复的请求。已建立会话收到 404 时，立即返回
    /// 会话失效错误。成功响应必须有 SSE 内容类型和响应体。
    async fn open_sse_stream(
        &self,
        session: &HttpSession,
        last_event_id: Option<&str>,
    ) -> Result<Option<crate::auth_provider::FetchByteStream>, McpTransportError> {
        let mut headers = vec![("accept".to_owned(), "text/event-stream".to_owned())];
        if let Some(last_event_id) = last_event_id {
            headers.push(("last-event-id".to_owned(), last_event_id.to_owned()));
        }
        let (mut response, sent_session) = self
            .authorized_fetch(
                session,
                HttpRoute::Streamable,
                Method::GET,
                headers,
                None,
                None,
            )
            .await?;
        match response.status() {
            405 => return Ok(None),
            404 if sent_session => {
                return Err(McpTransportError::session_expired(String::new()));
            }
            _ => {}
        }
        tokio::select! {
            biased;
            _ = session.cancel.cancelled() => return Err(session.cancellation_error()),
            result = Self::check_response(&mut response, sent_session) => result?,
        }
        session.capture_session(&response);
        let content_type = content_type(&response);
        // TS：`if (type !== "text/event-stream" || !response.body) { discard; throw McpHttpError(
        // `Unsupported MCP GET response content type: ${type ?? "missing"}`) }`。消息里写的是**实际**
        // content type（`text/event-stream` 无体时也是它），而不是 "missing"。
        if content_type.as_deref() != Some("text/event-stream") || !response_has_body(&response) {
            response.discard().await;
            return Err(McpTransportError::http(
                response.status(),
                format!(
                    "Unsupported MCP GET response content type: {}",
                    content_type.as_deref().unwrap_or("missing")
                ),
                "",
            ));
        }
        // `response.body` 非空：`take_stream()` 必然成功（`consume == false` 时 `body` 就是 `Some`）。
        match response.take_stream() {
            Some(stream) => Ok(Some(stream)),
            None => {
                response.discard().await;
                Err(McpTransportError::http(
                    response.status(),
                    format!(
                        "Unsupported MCP GET response content type: {}",
                        content_type.as_deref().unwrap_or("missing")
                    ),
                    "",
                ))
            }
        }
    }

    /// `reconnectDelay(attempt, serverDelayMs)`（§17.12）。
    ///
    /// 服务器给过 `retry:` 时优先使用该值，否则采用指数退避。两者都受安全时间区间限制。
    pub(super) fn reconnect_delay(&self, attempt: u32, server_delay_ms: Option<f64>) -> Duration {
        if let Some(server_delay_ms) = server_delay_ms {
            return reconnect_wait(server_delay_ms);
        }
        let initial = self
            .options
            .reconnect
            .and_then(|reconnect| reconnect.initial_delay_ms)
            .unwrap_or(DEFAULT_RECONNECT_INITIAL_DELAY_MS);
        // `Math.min(initial * 2 ** attempt, maxDelay())`；`attempt` 很大时是 `Infinity`。
        let backoff = (initial as f64) * 2f64.powi(attempt.min(1_000) as i32);
        reconnect_wait(backoff.min(self.max_delay()))
    }

    /// `maxDelay()`。
    pub(super) fn max_delay(&self) -> f64 {
        self.options
            .reconnect
            .and_then(|reconnect| reconnect.max_delay_ms)
            .unwrap_or(DEFAULT_RECONNECT_MAX_DELAY_MS) as f64
    }

    /// `maxRetries()`。
    pub(super) fn max_retries(&self) -> u32 {
        self.options
            .reconnect
            .and_then(|reconnect| reconnect.max_retries)
            .unwrap_or(DEFAULT_RECONNECT_MAX_RETRIES)
    }

    /// transport 在等待期间关闭时返回 `false`。
    async fn sleep(session: &HttpSession, delay: Duration) -> bool {
        tokio::select! {
            biased;
            _ = session.cancel.cancelled() => false,
            _ = tokio::time::sleep(delay) => true,
        }
    }
}

/// `isRetryable(error)`（§17.12）：瞬时状态、`TypeError`（网络失败）、`E*`/`UND_ERR` 码可重试。
///
/// 分类实现见 [`McpTransportError::is_retryable`]：HTTP 错误只看 408/429/5xx；不是 HTTP、
/// 不是 `TypeError`、也没有 `code` 的普通 `Error` 不可重试（例如超限的 SSE 错误）。
fn is_retryable(error: &McpTransportError) -> bool {
    error.is_retryable()
}

/// 将重连等待限制在 100 毫秒至 60 秒，防止过小的重试间隔和无效的超长等待。
pub(super) fn reconnect_wait(delay_ms: f64) -> Duration {
    Duration::from_millis((delay_ms as u64).clamp(100, 60_000))
}
