//! 实现出站请求和通知的消息构造与传输派发。
//! 驱动待处理请求的等待、超时、取消和结算。

use std::future::Future;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::oneshot;

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::McpError;
use crate::transports::{McpTransport, McpTransportSendOptions};

pub(super) use super::driver::{PendingDriver, remove_pending, timeout_deadline, timeout_millis};
use super::state::{PendingEntry, SessionRecoveryState, TimerSlot};
use super::{CancellationToken, ConnectionState, JsonRpcId, McpClient, McpRequestOptions};

type PendingReceiver = oneshot::Receiver<Result<Value, McpTransportError>>;

pub(super) enum RequestStart {
    Sent(PendingReceiver, Option<u64>),
    Reconnecting(u64),
}

// ---------------------------------------------------------------------------
// 消息构造
// ---------------------------------------------------------------------------

/// `{"jsonrpc":"2.0","id":..,"method":..,"params"?:..}`。
pub(super) fn request_message(id: &JsonRpcId, method: &str, params: Option<&Value>) -> Value {
    let mut message = Map::new();
    message.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
    message.insert(
        "id".to_owned(),
        serde_json::to_value(id).unwrap_or(Value::Null),
    );
    message.insert("method".to_owned(), Value::String(method.to_owned()));
    if let Some(params) = params {
        message.insert("params".to_owned(), params.clone());
    }
    Value::Object(message)
}

/// `{"jsonrpc":"2.0","method":..,"params"?:..}`。
pub(super) fn notification_message(method: &str, params: Option<&Value>) -> Value {
    let mut message = Map::new();
    message.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
    message.insert("method".to_owned(), Value::String(method.to_owned()));
    if let Some(params) = params {
        message.insert("params".to_owned(), params.clone());
    }
    Value::Object(message)
}

/// `{...params, _meta: {...(isObject(params?._meta) ? params._meta : {}), progressToken}}`。
///
/// JS 的对象展开对**非对象**值同样有定义（`client.ts:405-409`）：字符串按 UTF-16 索引展开成
/// `{"0":"a","1":"b",…}`，数组按元素索引展开成 `{"0":7,"1":8,…}`，数字/布尔/`null` 展开成空
/// 对象。只有对象字面量才有 `_meta` 可合并。
pub(super) fn with_progress_token(params: Option<&Value>, token: &JsonRpcId) -> Value {
    let mut object = Map::new();
    let mut meta = Map::new();
    if let Some(params) = params {
        match params {
            Value::Object(map) => {
                object = map.clone();
                // `isObject(params?._meta)`：只有 `_meta` 本身是对象时才复制它的键。
                if let Some(Value::Object(source)) = map.get("_meta") {
                    meta = source.clone();
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    object.insert(index.to_string(), value.clone());
                }
            }
            Value::String(text) => {
                // JS 字符串的索引以 UTF-16 code unit 计；代理对被拆成两个单元，单看一个单元不是
                // 合法 UTF-8，这里用 U+FFFD 顶替（serde_json 的字符串只能是 UTF-8，已知偏差）。
                for (index, unit) in text.encode_utf16().enumerate() {
                    object.insert(
                        index.to_string(),
                        Value::String(String::from_utf16_lossy(&[unit])),
                    );
                }
            }
            _ => {}
        }
    }
    meta.insert(
        "progressToken".to_owned(),
        serde_json::to_value(token).unwrap_or(Value::Null),
    );
    object.insert("_meta".to_owned(), Value::Object(meta));
    Value::Object(object)
}

/// `String(signal.reason ?? "Aborted")`（§13.5 的逐项实测表）。
///
/// - 没有 reason（裸 `abort()` 的 `DOMException`）→ `"AbortError: This operation was aborted"`；
/// - `null` → `"Aborted"`；
/// - 其余 → `String(value)`（`""`、`"0"`、`"false"`、`"NaN"`、`"[object Object]"` …）。
pub fn abort_reason_string(reason: Option<&Value>) -> String {
    match reason {
        None => "AbortError: This operation was aborted".to_owned(),
        Some(Value::Null) => "Aborted".to_owned(),
        Some(value) => kiana_json::js_string::js_string(Some(value)),
    }
}

// ---------------------------------------------------------------------------
// 请求 / 通知 / 注册（§13.4）
// ---------------------------------------------------------------------------

impl McpClient {
    /// `request(method, params?, options?)`（`allowConnecting = false`）。
    ///
    /// `params` 是 `Some` 时原样放进 `params` 键，`None` 时省略该键。成功返回服务器响应的
    /// `result` 原始 JSON，不做 schema 校验（类型化转换由 `call_tool`/`read_resource` 等
    /// 便捷方法负责）。
    ///
    /// 返回的错误是"已失败的 future"而不是同步 `Err`：TS 的 `request()` 只会返回 Promise
    /// （rejected），不会同步抛出。同步的 `requireTransport`/预取消检查在**调用时**执行，
    /// 因此 id 是否被消耗、请求是否已经发出都有确定语义（评审 finding 2）。
    pub fn request(
        &self,
        method: &str,
        params: Option<Value>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Value, McpTransportError>> + Send + use<> {
        self.request_internal(method, params, options, false)
    }

    /// `notify(method, params?)`：发送一条无 id 的通知并等待传输接受。
    ///
    /// 只等待 `transport.send` 返回，不等任何响应（通知按定义没有响应）；要求状态是
    /// `Connected`。`params` 为 `None` 时省略 `params` 键。
    pub async fn notify(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<(), McpTransportError> {
        self.notify_internal(method, params.as_ref(), false).await
    }

    /// `requireTransport(allowConnecting)`：返回当前传输的克隆，或
    /// `McpConnectionClosedError("MCP client is <state>")`。
    ///
    /// `allow_connecting` 只供握手内部使用：`initialize` 与 `notifications/initialized` 必须
    /// 在状态仍是 `Connecting` 时发出；公开 API 一律传 `false`。状态名来自
    /// [`ConnectionState::as_str`]，错误消息逐字与 TS 对齐（测试
    /// `require_transport_messages_match_the_typescript_vectors`）。
    fn require_transport(
        &self,
        allow_connecting: bool,
    ) -> Result<Arc<dyn McpTransport>, McpTransportError> {
        let state = self.inner.lock();
        if let Some(transport) = &state.transport
            && (state.status == ConnectionState::Connected
                || (allow_connecting && state.status == ConnectionState::Connecting))
        {
            return Ok(Arc::clone(transport));
        }
        Err(McpTransportError::from(McpError::connection_closed_with(
            format!("MCP client is {}", state.status),
        )))
    }

    /// `requireTransport` + 发送一条无 id 的通知；`transport.send` 的返回值直接透出。
    pub(super) async fn notify_internal(
        &self,
        method: &str,
        params: Option<&Value>,
        allow_connecting: bool,
    ) -> Result<(), McpTransportError> {
        let transport = self.require_transport(allow_connecting)?;
        transport
            .send(
                notification_message(method, params),
                McpTransportSendOptions::none(),
            )
            .await
    }

    /// `requestInternal` 的**同步部分**：`requireTransport`、预取消检查、分配 id、注册 pending
    /// 条目、`armTimeout`，最后 spawn 等待部分。
    ///
    /// 它必须同步执行：TS 的 `requestInternal` 是 `async` 函数，但函数体在**第一个 `await`
    /// 之前**（也就是 `new Promise(...)` 之前）全部同步运行，`new Promise` 的 executor 同样
    /// 同步运行。因此 `client.callTool(...)` 在返回 Promise 之前就已经占用了 id、登记了 pending、
    /// 设好定时器并调用了 `transport.send`。如果 Rust 把这些留到首次 poll，调用方在同一个 tick
    /// 里取消信号时请求根本不会被发出（评审 finding 2：TS 发 `tools/call` + `cancelled`，Rust
    /// 只回 `AbortError`）。
    ///
    /// 失败（`requireTransport` 抛错 / 信号已取消）在这里同步返回 `Err`；公开的 `request`
    /// 把它包成一个"已失败的 future"，与 TS 的 rejected Promise 等价。
    pub(super) fn start_request(
        &self,
        method: &str,
        params: Option<Value>,
        options: &McpRequestOptions,
        allow_connecting: bool,
    ) -> Result<PendingReceiver, McpTransportError> {
        let started = self.begin_request(method, params.as_ref(), options, allow_connecting)?;
        if let RequestStart::Sent(receiver, None) = started {
            return Ok(receiver);
        }
        let (sender, receiver) = oneshot::channel();
        let client = self.clone();
        let method = method.to_owned();
        let options = options.clone();
        tokio::spawn(async move {
            let outcome = client
                .finish_managed_request(started, &method, params.as_ref(), &options)
                .await;
            let _ = sender.send(outcome);
        });
        Ok(receiver)
    }

    async fn finish_managed_request(
        &self,
        mut started: RequestStart,
        method: &str,
        params: Option<&Value>,
        options: &McpRequestOptions,
    ) -> Result<Value, McpTransportError> {
        let mut replayed = false;
        loop {
            let generation = match started {
                RequestStart::Reconnecting(generation) => generation,
                RequestStart::Sent(receiver, generation) => match await_pending(receiver).await {
                    Err(error) if error.is_session_expired() && generation.is_some() => {
                        let generation = generation.expect("managed request generation");
                        let action = self.expire_session(generation, &error);
                        if matches!(action, super::lifecycle::SessionExpiryAction::Close) {
                            let client = self.clone();
                            tokio::spawn(async move {
                                let _ = client.close().await;
                            });
                            return Err(error);
                        }
                        if replayed || !is_replayable(method) {
                            // Recover the connection for future requests even when this request
                            // may already have run and must be retried only by the caller.
                            let client = self.clone();
                            tokio::spawn(async move {
                                let _ = client.recover_session(generation).await;
                            });
                            return Err(error);
                        }
                        replayed = true;
                        generation
                    }
                    outcome => return outcome,
                },
            };
            if let Some(signal) = options.signal.as_ref() {
                let client = self.clone();
                let recovering =
                    tokio::spawn(async move { client.recover_session(generation).await });
                tokio::select! {
                    biased;
                    () = signal.cancelled() => return Err(McpError::aborted().into()),
                    result = recovering => result.map_err(|_| McpError::connection_closed())??,
                }
            } else {
                self.recover_session(generation).await?;
            }
            started = self.begin_request(method, params, options, false)?;
        }
    }

    pub(super) fn begin_request(
        &self,
        method: &str,
        params: Option<&Value>,
        options: &McpRequestOptions,
        handshake: bool,
    ) -> Result<RequestStart, McpTransportError> {
        let mut state = self.inner.lock();
        let transport = state
            .transport
            .as_ref()
            .filter(|_| {
                state.status == ConnectionState::Connected
                    || (handshake && state.status == ConnectionState::Connecting)
            })
            .cloned()
            .ok_or_else(|| {
                McpTransportError::from(McpError::connection_closed_with(format!(
                    "MCP client is {}",
                    state.status
                )))
            })?;
        if options
            .signal
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(McpTransportError::from(McpError::aborted()));
        }
        let generation = (!handshake && state.manages_sessions).then_some(state.session_generation);
        if let Some(generation) = generation {
            match state.session_recovery {
                SessionRecoveryState::Ready => {}
                SessionRecoveryState::Expired => return Ok(RequestStart::Reconnecting(generation)),
                SessionRecoveryState::Exhausted => {
                    return Err(McpError::connection_closed().into());
                }
            }
        }
        let id = state.next_request_id;
        state.next_request_id += 1;
        // JS 的数字是 f64；id 从 1 开始，序列化时按整数写出。
        #[allow(clippy::cast_precision_loss)]
        let jsonrpc_id = JsonRpcId::Number(id as f64);
        let progress_token = options.on_progress.as_ref().map(|_| jsonrpc_id.clone());
        let request_params = match &progress_token {
            None => params.cloned(),
            Some(token) => Some(with_progress_token(params, token)),
        };
        let message = request_message(&jsonrpc_id, method, request_params.as_ref());
        let timeout_ms = (!handshake)
            .then(|| {
                timeout_millis(
                    options
                        .timeout_ms
                        .unwrap_or_else(|| self.inner.options.timeout_for(method)),
                )
            })
            .flatten();
        let tool_name = if method == "tools/call" {
            request_params
                .as_ref()
                .and_then(|params| params.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        };
        let cancellable = method != "initialize";
        let (sender, receiver) = oneshot::channel();
        let timer = Arc::new(TimerSlot::new());
        let send_signal = CancellationToken::new();
        state.pending.insert(
            jsonrpc_id.clone(),
            PendingEntry {
                sender: Some(sender),
                timeout_ms,
                method: method.to_owned(),
                started_at: tokio::time::Instant::now(),
                timer: Arc::clone(&timer),
                cancellable,
                on_progress: options.on_progress.clone(),
                progress_token: progress_token.clone(),
                send_signal: send_signal.clone(),
            },
        );
        if let Some(token) = &progress_token {
            state
                .progress_requests
                .insert(token.clone(), jsonrpc_id.clone());
        }
        // `armTimeout` 同样是同步的。
        timer.set(timeout_deadline(timeout_ms));
        drop(state);

        let driver = PendingDriver {
            inner: Arc::clone(&self.inner),
            id: jsonrpc_id,
            method: method.to_owned(),
            tool_name,
            timeout_ms,
            cancellable,
            signal: options.signal.clone(),
            signal_reason: options.signal_reason.clone(),
            timer,
            receiver,
        };
        Ok(RequestStart::Sent(
            driver.spawn(transport, message, send_signal),
            generation,
        ))
    }

    /// 等待 `start_request` 的等待部分。
    ///
    /// 等待循环在**独立 task** 里运行：调用方 drop 掉 `request()` 的 future 不影响它，
    /// 超时/取消/发送失败仍会结算 pending 条目（§13.8）。
    pub(super) fn request_internal(
        &self,
        method: &str,
        params: Option<Value>,
        options: &McpRequestOptions,
        allow_connecting: bool,
    ) -> impl Future<Output = Result<Value, McpTransportError>> + Send + use<> {
        let started = self.start_request(method, params, options, allow_connecting);
        async move {
            match started {
                Ok(receiver) => await_pending(receiver).await,
                Err(error) => Err(error),
            }
        }
    }
}

fn is_replayable(method: &str) -> bool {
    matches!(
        method,
        "ping"
            | "tools/list"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "prompts/list"
            | "prompts/get"
            | "completion/complete"
            | "tasks/get"
            | "tasks/list"
            | "tasks/result"
    )
}

/// 等 `start_request` 的驱动 task 给出结果。
///
/// 驱动 task 消失（运行时关闭）等价于连接关闭：TS 里 Promise 的 executor 不会凭空消失，
/// 这里给一个与 `markClosed` 相同的错误，避免调用方永远挂起。
pub(super) async fn await_pending(
    receiver: oneshot::Receiver<Result<Value, McpTransportError>>,
) -> Result<Value, McpTransportError> {
    match receiver.await {
        Ok(outcome) => outcome,
        Err(_) => Err(McpTransportError::from(McpError::connection_closed())),
    }
}
