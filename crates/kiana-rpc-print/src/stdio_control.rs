//! 通过标准输入输出与宿主交换权限请求和响应。

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiana_headless_protocol::ProtocolError;
use kiana_headless_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
};
use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct StdioControl {
    inner: Arc<StdioControlInner>,
}

struct StdioControlInner {
    write_line: Arc<dyn Fn(String) -> io::Result<()> + Send + Sync>,
    next_request_id: AtomicU64,
    pending: Mutex<HashMap<String, oneshot::Sender<ControlResponse>>>,
}

impl StdioControl {
    /// 写入回调每次接收一条包含换行符的完整记录。
    pub fn new(write_line: Arc<dyn Fn(String) -> io::Result<()> + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(StdioControlInner {
                write_line,
                next_request_id: AtomicU64::new(1),
                pending: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn handle_response(&self, response: ControlResponse) {
        let request_id = match &response {
            ControlResponse::Success { request_id, .. }
            | ControlResponse::Error { request_id, .. } => request_id,
        };
        let sender = self.inner.pending.lock().unwrap().remove(request_id);
        if let Some(sender) = sender {
            let _ = sender.send(response);
        }
    }

    pub fn cancel_request(&self, request_id: &str) {
        let sender = self.inner.pending.lock().unwrap().remove(request_id);
        drop(sender);
    }

    /// 输入结束时唤醒所有正在等待宿主审批的调用。
    pub fn cancel_all(&self) {
        let pending = std::mem::take(&mut *self.inner.pending.lock().unwrap());
        drop(pending);
    }

    pub fn send_control_response(&self, response: &ControlResponse) -> io::Result<()> {
        (self.inner.write_line)(response.to_json_line())
    }
}

struct PendingRequest<'a> {
    control: &'a StdioControl,
    request_id: &'a str,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        self.control.cancel_request(self.request_id);
    }
}

impl ExternalPermissionHandler for StdioControl {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            let id = self.inner.next_request_id.fetch_add(1, Ordering::Relaxed);
            let request = ControlRequest {
                request_id: format!("req_{id}"),
                request: ControlRequestPayload::CanUseTool(request),
            };
            let (sender, receiver) = oneshot::channel();
            self.inner
                .pending
                .lock()
                .unwrap()
                .insert(request.request_id.clone(), sender);
            // 写入失败或调用方丢弃审批 future 时也要清理队列。
            let pending = PendingRequest {
                control: self,
                request_id: &request.request_id,
            };
            (self.inner.write_line)(request.to_json_line())
                .map_err(|error| ExternalPermissionError::RequestFailed(error.to_string()))?;

            let response = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    drop(pending);
                    let line = ControlCancelRequest {
                        request_id: request.request_id,
                    }.to_json_line();
                    let _ = (self.inner.write_line)(line);
                    return Err(ExternalPermissionError::Aborted);
                }
                result = receiver => result.map_err(|_| ExternalPermissionError::Aborted)?,
            };

            match response {
                ControlResponse::Success { response, .. } => response
                    .as_ref()
                    .ok_or(ProtocolError::InvalidField("response"))
                    .and_then(PermissionPromptOutcome::from_json_value)
                    .map_err(|error| ExternalPermissionError::InvalidResult(error.to_string())),
                ControlResponse::Error { error, .. } => {
                    Err(ExternalPermissionError::RequestFailed(error))
                }
            }
        })
    }
}
