//! Pending request driver loop, timeout normalization, and cancellation settlement.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::oneshot;

use crate::MAX_TIMER_DELAY_MS;
use crate::auth_provider::McpTransportError;
use crate::jsonrpc::McpError;
use crate::transports::{McpTransport, McpTransportSendOptions};

use super::requests::{abort_reason_string, notification_message};
use super::state::{ClientInner, PendingEntry, TimerSlot};
use super::subscriptions::emit_error;
use super::{CancellationToken, JsonRpcId};

/// `transport.send(...)` 的 future（`Option` 让它只被 poll 一次，之后分支让位）。
pub(super) type SendFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), McpTransportError>> + Send + 'a>>;

/// 一次请求的等待部分（对应 TS `new Promise((resolve, reject) => {...})` 里的那些监听）。
pub(super) struct PendingDriver {
    pub(super) inner: Arc<ClientInner>,
    pub(super) id: JsonRpcId,
    pub(super) method: String,
    pub(super) tool_name: Option<String>,
    pub(super) timeout_ms: Option<u64>,
    pub(super) cancellable: bool,
    pub(super) signal: Option<CancellationToken>,
    pub(super) signal_reason: Option<Value>,
    pub(super) timer: Arc<TimerSlot>,
    pub(super) receiver: oneshot::Receiver<Result<Value, McpTransportError>>,
}

impl PendingDriver {
    pub(super) fn spawn(
        self,
        transport: Arc<dyn McpTransport>,
        message: Value,
        send_signal: CancellationToken,
    ) -> oneshot::Receiver<Result<Value, McpTransportError>> {
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let mut send_future: Option<SendFuture<'_>> = Some(Box::pin(transport.send(
                message,
                McpTransportSendOptions::with_signal(Some(send_signal)),
            )));
            let outcome = self.run(&mut send_future).await;
            let _ = sender.send(outcome);
            // Settlement cancels new dispatch and retries while allowing an exchange already
            // in progress to deliver a late response to the usual unknown-request handler.
            if let Some(send_future) = send_future {
                let _ = send_future.await;
            }
        });
        receiver
    }

    /// 等待循环：五个分支里谁先结算这个请求。
    pub(super) async fn run(
        self,
        send_future: &mut Option<SendFuture<'_>>,
    ) -> Result<Value, McpTransportError> {
        let PendingDriver {
            inner,
            id,
            method,
            tool_name,
            timeout_ms,
            cancellable,
            signal,
            signal_reason,
            timer,
            mut receiver,
        } = self;
        let mut deadline_rx = timer.subscribe();
        let abort_token = signal;

        loop {
            let current_deadline = *deadline_rx.borrow_and_update();
            let sleep = async {
                match current_deadline.zip(timeout_ms) {
                    Some((at, timeout_ms)) => {
                        tokio::time::sleep_until(at).await;
                        timeout_ms
                    }
                    None => std::future::pending::<u64>().await,
                }
            };
            tokio::pin!(sleep);
            let send_branch = async {
                match send_future.as_mut() {
                    Some(future) => future.await,
                    None => std::future::pending::<Result<(), McpTransportError>>().await,
                }
            };
            tokio::pin!(send_branch);
            let abort_branch = async {
                match &abort_token {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                biased;
                result = &mut receiver => {
                    return match result {
                        Ok(outcome) => outcome,
                        // 发送端被丢弃（`markClosed` 已 drain）：等价于连接关闭。
                        Err(_) => Err(McpTransportError::from(McpError::connection_closed())),
                    };
                }
                outcome = &mut send_branch => {
                    *send_future = None;
                    if let Err(error) = outcome {
                        cancel_pending(&inner, &id, error, false, None);
                    }
                }
                () = abort_branch => {
                    let reason = abort_reason_string(signal_reason.as_ref());
                    let error = McpTransportError::from(McpError::aborted());
                    let settled = cancel_pending(
                        &inner,
                        &id,
                        error.clone(),
                        cancellable,
                        Some(&reason),
                    );
                    if settled {
                        return Err(error);
                    }
                    // 请求已经结算（例如响应先到）：继续等 receiver 给出结果。
                }
                changed = deadline_rx.changed() => {
                    if changed.is_err() {
                        // 定时器槽已丢弃（请求结算）：继续等 receiver 的结果。
                        deadline_rx = timer.subscribe();
                    }
                }
                timeout_ms = &mut sleep => {
                    // `entry.cancellable`：进度通知可能已经把条目换掉，这里读当前值。
                    let notify = inner
                        .lock()
                        .pending
                        .get(&id)
                        .is_some_and(|entry| entry.cancellable);
                    let error = McpTransportError::request_timeout(timeout_ms, &method, tool_name.as_deref());
                    let settled = cancel_pending(
                        &inner,
                        &id,
                        error.clone(),
                        notify,
                        Some("Request timed out"),
                    );
                    if settled {
                        return Err(error);
                    }
                }
            }
        }
    }
}

/// 归一化配置超时，供首次启动、进度续期和超时诊断共用。
///
/// 非有限值和非正值不设定时器。正值截断到整毫秒，并限制在 1 ms 到定时器上限之间。
pub(super) fn timeout_millis(timeout_ms: f64) -> Option<u64> {
    if !timeout_ms.is_finite() || timeout_ms <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let millis = timeout_ms.trunc() as u64;
    Some(millis.clamp(1, MAX_TIMER_DELAY_MS))
}

pub(super) fn timeout_deadline(timeout_ms: Option<u64>) -> Option<tokio::time::Instant> {
    timeout_ms.map(|millis| tokio::time::Instant::now() + Duration::from_millis(millis))
}

/// `removePending(id, entry)` + 结算。
pub(super) fn remove_pending(
    inner: &Arc<ClientInner>,
    id: &JsonRpcId,
    mut entry: PendingEntry,
    outcome: Result<Value, McpTransportError>,
) {
    {
        let mut state = inner.lock();
        state.pending.remove(id);
        if let Some(token) = &entry.progress_token {
            state.progress_requests.remove(token);
        }
    }
    entry.timer.set(None);
    entry.send_signal.cancel();
    if let Some(sender) = entry.sender.take() {
        let _ = sender.send(outcome);
    }
}

/// `cancelPending(id, error, notifyServer, reason?)`。
fn cancel_pending(
    inner: &Arc<ClientInner>,
    id: &JsonRpcId,
    error: McpTransportError,
    notify_server: bool,
    reason: Option<&str>,
) -> bool {
    let entry = {
        let mut state = inner.lock();
        state.pending.remove(id)
    };
    let Some(entry) = entry else {
        return false;
    };
    let transport = inner.lock().transport.clone();
    remove_pending(inner, id, entry, Err(error));
    if let (true, Some(transport)) = (notify_server, transport) {
        let mut params = Map::new();
        params.insert(
            "requestId".to_owned(),
            serde_json::to_value(id).unwrap_or(Value::Null),
        );
        // `...(reason ? {reason} : {})`：空字符串也会省略 `reason` 键。
        if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
            params.insert("reason".to_owned(), Value::String(reason.to_owned()));
        }
        let message = notification_message("notifications/cancelled", Some(&Value::Object(params)));
        let error_inner = Arc::clone(inner);
        tokio::spawn(async move {
            if let Err(send_error) = transport
                .send(message, McpTransportSendOptions::none())
                .await
            {
                let _ = emit_error(&error_inner, send_error);
            }
        });
    }
    true
}
