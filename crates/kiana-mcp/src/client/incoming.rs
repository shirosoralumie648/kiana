//! 按 JSON-RPC 消息类型分发入站响应、服务端请求和通知。
//! 处理服务端请求的执行和回包，以及进度和取消通知。

use std::sync::{Arc, Mutex, PoisonError};

use futures_core::future::BoxFuture;
use serde_json::{Map, Value};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{
    JsonRpcMessage, JsonRpcResponse, McpError, is_json_rpc_id, parse_json_rpc_message_typed,
    value_to_json_rpc_id,
};
use crate::transports::{McpTransport, McpTransportSendOptions};

use super::requests::{remove_pending, timeout_deadline};
use super::state::ClientInner;
use super::subscriptions::emit_error;
use super::{CancellationToken, JsonRpcId, RequestContext, classify_json_rpc_message};

/// `RequestHandler = (params, context) => unknown | Promise<unknown>`。
///
/// `Ok(value)` 作为 JSON-RPC 响应的 `result`（`null` 会被换成 `{}`）。`Err(error)` 变成错误
/// 响应：包在 [`McpError::JsonRpc`] 里的错误原样保留 code/message/data，其他错误用 `-32603`
/// 加 `error.message()`。
pub type RequestHandler = Arc<
    dyn Fn(Option<&Value>, RequestContext) -> BoxFuture<'static, Result<Value, McpTransportError>>
        + Send
        + Sync,
>;

/// `incoming` 表的条目（服务端请求的 `AbortController`）。
///
/// `reason` 只由第一次 abort 写入：服务端 `notifications/cancelled` 与客户端关闭都可能取消
/// 同一个请求，但两者都先检查 `token.is_cancelled()`，因此
/// [`RequestContext::reason`] 始终是第一次取消的原因。
pub(super) struct IncomingEntry {
    pub(super) token: CancellationToken,
    pub(super) reason: Arc<Mutex<Option<Value>>>,
}

/// `handleMessage(message)`：response → request → notification → 非法。
pub(super) fn handle_message(
    inner: &Arc<ClientInner>,
    message: &Value,
) -> Result<(), McpTransportError> {
    match classify_json_rpc_message(message) {
        Some(crate::jsonrpc::JsonRpcClassification::Response) => handle_response(inner, message),
        Some(crate::jsonrpc::JsonRpcClassification::Request) => {
            // TS 的 `void this.handleRequest(message)` 在第一个 `await` 之前**同步**执行：
            // 查 handler、`incoming.set(...)` 都是同步的。这里把同步前奏做完（见
            // [`begin_request`]），只有真正的等待部分放进 task，因此紧随其后的
            // `notifications/cancelled` 仍能取消它（§30.30）。
            let inner = Arc::clone(inner);
            let Some(started) = begin_request(&inner, message) else {
                return Ok(());
            };
            tokio::spawn(async move {
                let _ = finish_request(&inner, started).await;
            });
            Ok(())
        }
        Some(crate::jsonrpc::JsonRpcClassification::Notification) => {
            let method = message
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            handle_notification(inner, &method, message.get("params"))
        }
        None => emit_error(
            inner,
            McpTransportError::from(McpError::new(
                crate::jsonrpc::JsonRpcErrorCodes::INVALID_REQUEST,
                "Received invalid JSON-RPC message",
            )),
        ),
    }
}

/// `handleResponse(message)`：解析响应、按 id 取走 pending 条目并结算。
///
/// 无法解析成响应 → `emit_error` 报 `-32600 Received invalid JSON-RPC message`。id 不在
/// `pending` 里（迟到的答复、重复响应，或该请求已被超时/取消先结算）→ 报
/// `Received response for unknown MCP request <id>`。`emit_error` 自身的错误（error listener
/// 抛出）会作为返回值向上传播到传输的消息派发点。
fn handle_response(inner: &Arc<ClientInner>, message: &Value) -> Result<(), McpTransportError> {
    let typed = match parse_json_rpc_message_typed(message) {
        Ok(JsonRpcMessage::Response(response)) => response,
        _ => {
            return emit_error(
                inner,
                McpTransportError::from(McpError::new(
                    crate::jsonrpc::JsonRpcErrorCodes::INVALID_REQUEST,
                    "Received invalid JSON-RPC message",
                )),
            );
        }
    };
    let (id, outcome) = response_outcome(typed);
    let entry = {
        let mut state = inner.lock();
        let entry = state.pending.remove(&id);
        if entry
            .as_ref()
            .is_some_and(|item| item.method != "initialize")
        {
            state.consecutive_session_expiries = 0;
        }
        entry
    };
    let Some(entry) = entry else {
        return emit_error(
            inner,
            McpTransportError::new(format!("Received response for unknown MCP request {id}")),
        );
    };
    remove_pending(inner, &id, entry, outcome);
    Ok(())
}

/// response → `(id, 结算值)`。
fn response_outcome(response: JsonRpcResponse) -> (JsonRpcId, Result<Value, McpTransportError>) {
    match response {
        JsonRpcResponse::Success(success) => (success.id, Ok(success.result)),
        JsonRpcResponse::Error(error) => {
            let data = error.error.data.clone();
            // 冻结契约里 `McpError.code` 是 `i64`，而 JSON-RPC 的 code 在 TS 里是 f64；
            // 非整数 code 在这里被截断（见模块文档的已知偏差）。
            #[allow(clippy::cast_possible_truncation)]
            let code = error.error.code as i64;
            let mut mcp = McpError::new(code, error.error.message);
            if let (McpError::JsonRpc { data: slot, .. }, Some(data)) = (&mut mcp, data) {
                *slot = Some(data);
            }
            (error.id, Err(McpTransportError::from(mcp)))
        }
    }
}

/// `handleRequest` 的同步前奏（TS 在第一个 `await` 之前执行的部分）。
struct StartedRequest {
    transport: Arc<dyn McpTransport>,
    id: JsonRpcId,
    /// 有 handler 时的处理函数与上下文；`None` 表示要回 `-32601`。
    handler: Option<(RequestHandler, RequestContext)>,
    params: Option<Value>,
    method: String,
}

/// TS 的 `handleRequest` 在第一个 `await` 之前的部分：查 handler、`incoming.set(...)`。
///
/// 返回 `None` 表示无需处理（没有 transport，或消息没有合法 id）。
fn begin_request(inner: &Arc<ClientInner>, message: &Value) -> Option<StartedRequest> {
    let transport = inner.lock().transport.clone()?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let id = message.get("id").and_then(value_to_json_rpc_id)?;
    let handler = {
        let state = inner.lock();
        state
            .request_handlers
            .iter()
            .find(|entry| entry.method == method)
            .map(|entry| Arc::clone(&entry.handler))
    };
    let params = message.get("params").cloned();
    let handler = handler.map(|handler| {
        let controller = CancellationToken::new();
        let reason = Arc::new(Mutex::new(None));
        inner.lock().incoming.insert(
            id.clone(),
            IncomingEntry {
                token: controller.clone(),
                reason: Arc::clone(&reason),
            },
        );
        (
            handler,
            RequestContext {
                signal: controller,
                reason,
            },
        )
    });
    Some(StartedRequest {
        transport,
        id,
        handler,
        params,
        method,
    })
}

/// `handleRequest(message)` 的等待部分（服务端 → 客户端）。
async fn finish_request(
    inner: &Arc<ClientInner>,
    started: StartedRequest,
) -> Result<(), McpTransportError> {
    let StartedRequest {
        transport,
        id,
        handler,
        params,
        method,
    } = started;
    let Some((handler, context)) = handler else {
        let error = json_object([
            (
                "code",
                Value::Number(serde_json::Number::from(
                    crate::jsonrpc::JsonRpcErrorCodes::METHOD_NOT_FOUND,
                )),
            ),
            (
                "message",
                Value::String(format!("Method not found: {method}")),
            ),
        ]);
        let response = json_object([
            ("jsonrpc", Value::String("2.0".to_owned())),
            ("id", id_value(&id)),
            ("error", error),
        ]);
        return send_or_emit(inner, &transport, response).await;
    };

    // TS 的结构是 `try { await handler; await send(success) } catch { await send(error) }
    // finally { this.incoming.delete(id) }`：**成功响应发送失败**也会落进 catch（服务端会收到
    // **两条** 响应），而 `incoming` 条目在 try 与 catch 都结束后才删除。
    let outcome = handler(params.as_ref(), context).await;
    let finished = match outcome {
        Ok(value) => {
            // `result ?? {}`：nullish 合并，`undefined` 与 `null` 都替换成 `{}`。
            let result = if value.is_null() {
                Value::Object(Map::new())
            } else {
                value
            };
            let success = json_object([
                ("jsonrpc", Value::String("2.0".to_owned())),
                ("id", id_value(&id)),
                ("result", result),
            ]);
            match transport
                .send(success, McpTransportSendOptions::none())
                .await
            {
                Ok(()) => Ok(()),
                Err(send_error) => {
                    let response = error_response(&id, &send_error);
                    match transport
                        .send(response, McpTransportSendOptions::none())
                        .await
                    {
                        Ok(()) => Ok(()),
                        Err(send_error) => emit_error(inner, send_error),
                    }
                }
            }
        }
        // `await transport.send(...error...).catch((sendError) => this.emitError(sendError))`
        Err(error) => {
            let response = error_response(&id, &error);
            match transport
                .send(response, McpTransportSendOptions::none())
                .await
            {
                Ok(()) => Ok(()),
                Err(send_error) => emit_error(inner, send_error),
            }
        }
    };
    // `finally`：成功路径、成功响应发送失败、handler 抛错三条路径都要删除条目，否则服务端随后
    // 发来的 `notifications/cancelled` 会命中一个已经结束的 controller（评审 finding 1）。
    inner.lock().incoming.remove(&id);
    finished
}

/// `{jsonrpc:"2.0", id, error}`：`McpError` → `{code, message, data}`，其他错误 → `-32603`。
fn error_response(id: &JsonRpcId, error: &McpTransportError) -> Value {
    let (code, message, data) = match error.as_mcp() {
        Some(McpError::JsonRpc {
            code,
            message,
            data,
        }) => (*code, message.clone(), data.clone()),
        Some(other) => (
            crate::jsonrpc::JsonRpcErrorCodes::INTERNAL_ERROR,
            other.to_string(),
            None,
        ),
        None => (
            crate::jsonrpc::JsonRpcErrorCodes::INTERNAL_ERROR,
            error.message(),
            None,
        ),
    };
    let mut fields = vec![
        (
            "code".to_owned(),
            Value::Number(serde_json::Number::from(code)),
        ),
        ("message".to_owned(), Value::String(message)),
    ];
    if let Some(data) = data {
        fields.push(("data".to_owned(), data));
    }
    json_object([
        ("jsonrpc", Value::String("2.0".to_owned())),
        ("id", id_value(id)),
        ("error", Value::Object(fields.into_iter().collect())),
    ])
}

/// 发送一条响应；失败时 `emitError(sendError)`（`-32601` 分支用）。
async fn send_or_emit(
    inner: &Arc<ClientInner>,
    transport: &Arc<dyn McpTransport>,
    message: Value,
) -> Result<(), McpTransportError> {
    match transport
        .send(message, McpTransportSendOptions::none())
        .await
    {
        Ok(()) => Ok(()),
        Err(error) => emit_error(inner, error),
    }
}

/// 按插入序构造 JSON 对象（`json!` 之外的可读写法，避免宏里的键序陷阱）。
fn json_object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let mut map = Map::new();
    for (key, value) in fields {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// `JsonRpcId` → JSON 值（数字按 ECMAScript 文本写出）。
fn id_value(id: &JsonRpcId) -> Value {
    serde_json::to_value(id).unwrap_or(Value::Null)
}

/// `handleNotification(message)`：先处理内置通知，再按 method 派发给注册的监听器。
///
/// 内置的两条是 `notifications/progress`（续期 + 回调）与 `notifications/cancelled`（取消
/// 服务端请求）。它们先于普通监听器执行，因此监听器看到的是已经生效的副作用。
///
/// 监听器返回 `Err` 时先交给 `emit_error`；只要 error listener 不抛错，循环继续调用后续
/// 监听器。只有 error listener 自己抛错才会中断派发，并把该错误返回给传输。
fn handle_notification(
    inner: &Arc<ClientInner>,
    method: &str,
    params: Option<&Value>,
) -> Result<(), McpTransportError> {
    if method == "notifications/progress" {
        handle_progress(inner, params)?;
    } else if method == "notifications/cancelled" {
        handle_cancelled(inner, params);
    }
    // TS 直接迭代 `Set`：迭代期间新增的 listener 会在同一次迭代里被访问，删除尚未访问的则跳过
    // （§30.3 的实测行为）。这里用 [`ListenerSet::next_after`] 的实时游标复刻，而不是快照。
    let set = {
        let state = inner.lock();
        state
            .notification_listeners
            .iter()
            .find(|group| group.method == method)
            .map(|group| Arc::clone(&group.listeners))
    };
    let Some(set) = set else {
        return Ok(());
    };
    let mut cursor: Option<u64> = None;
    loop {
        let next = set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next_after(cursor);
        let Some((seq, listener)) = next else {
            break;
        };
        cursor = Some(seq);
        if let Err(error) = listener(params) {
            emit_error(inner, error)?;
        }
    }
    Ok(())
}

/// `handleProgress(params)`：只为仍在 pending 里的请求续期并回调。
///
/// 以下情况都返回 `Ok(())` 且不做任何事：`params` 不是对象、`progressToken` 不是合法
/// [`JsonRpcId`]、`progress` 不是数字、令牌没有登记（请求没带 `on_progress` 或已结算）。
/// 命中时把截止时刻重置为“现在 + 原 `timeoutMs`”，再以**原始 `params`** 调用回调；回调返回
/// 的 `Err` 交给 `emit_error`。
fn handle_progress(
    inner: &Arc<ClientInner>,
    params: Option<&Value>,
) -> Result<(), McpTransportError> {
    let Some(Value::Object(map)) = params else {
        return Ok(());
    };
    let Some(token) = map
        .get("progressToken")
        .filter(|value| is_json_rpc_id(value))
    else {
        return Ok(());
    };
    if !map.get("progress").is_some_and(Value::is_number) {
        return Ok(());
    }
    let Some(token) = value_to_json_rpc_id(token) else {
        return Ok(());
    };
    let request = {
        let state = inner.lock();
        let Some(request_id) = state.progress_requests.get(&token) else {
            return Ok(());
        };
        let request_id = request_id.clone();
        let entry = state.pending.get(&request_id);
        entry.map(|entry| {
            (
                request_id,
                Arc::clone(&entry.timer),
                entry.timeout_ms,
                entry.on_progress.clone(),
            )
        })
    };
    let Some((_request_id, timer, timeout_ms, on_progress)) = request else {
        return Ok(());
    };
    // 进度通知只为**仍在 pending 里**的请求续期（结算后的进度被静默忽略，§30.2）。
    timer.set(timeout_deadline(timeout_ms));
    if let Some(callback) = on_progress {
        // `entry.onProgress?.(params as unknown as ProgressNotification)`：TS 只做类型断言，
        // 回调收到的就是服务器发来的 `params` 原样（未知键、类型不符的 `total`/`message`、
        // 原始键序都保留）。因此这里传原始 `Value` 而不是重建的类型化结构体。
        let params = Value::Object(map.clone());
        // 回调抛出的错误交给 `emitError`。
        if let Err(error) = callback(&params) {
            emit_error(inner, error)?;
        }
    }
    Ok(())
}

/// `handleCancelled(params)`：取消正在处理的服务端请求。
///
/// `incoming.get(requestId)?.abort(params.reason)`：`AbortController.abort()` 的语义是
/// **首次调用生效，后续 abort 是 no-op**，因此只有第一个 `notifications/cancelled` 的 reason
/// 会被记录。没有 `reason` 字段时是 `abort(undefined)`，`signal.reason` 仍是默认的
/// `DOMException`（`name = "AbortError"`、`message = "This operation was aborted"`），
/// 而不是"没有 reason"（§13.5 的表）；显式 `reason: null` 则给出 `null`。
fn handle_cancelled(inner: &Arc<ClientInner>, params: Option<&Value>) {
    let Some(Value::Object(map)) = params else {
        return;
    };
    let Some(id) = map.get("requestId").filter(|value| is_json_rpc_id(value)) else {
        return;
    };
    let Some(id) = value_to_json_rpc_id(id) else {
        return;
    };
    let state = inner.lock();
    if let Some(entry) = state.incoming.get(&id) {
        // 只在首次取消时写入 reason（后续 `abort()` 不再改变 `signal.reason`）。
        {
            let mut slot = entry.reason.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() && !entry.token.is_cancelled() {
                *slot = Some(
                    map.get("reason")
                        .cloned()
                        .unwrap_or_else(default_abort_reason),
                );
            }
        }
        entry.token.cancel();
    }
}

/// `AbortController.abort(undefined)` 给出的默认 `DOMException` 的 JSON 化表示
/// （`{"name":"AbortError","message":"This operation was aborted"}`）。
fn default_abort_reason() -> Value {
    json_object([
        ("name", Value::String("AbortError".to_owned())),
        (
            "message",
            Value::String("This operation was aborted".to_owned()),
        ),
    ])
}
