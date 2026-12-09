//! 通过标准输入输出与宿主交换控制请求和响应。

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiana_protocol::ProtocolError;
use kiana_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Matches stdio control replies to pending requests and writes outbound frames.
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

    /// Delivers a matching control response to its pending request, if the request still exists.
    pub fn handle_response(&self, response: ControlResponse) {
        let request_id = match &response {
            ControlResponse::Success { request_id, .. }
            | ControlResponse::Error { request_id, .. } => request_id,
        };
        let sender = crate::lock_unpoisoned(&self.inner.pending).remove(request_id);
        if let Some(sender) = sender {
            let _ = sender.send(response);
        }
    }

    /// Drops the pending reply sender for the supplied request ID.
    pub fn cancel_request(&self, request_id: &str) {
        let sender = crate::lock_unpoisoned(&self.inner.pending).remove(request_id);
        drop(sender);
    }

    fn remove_pending(&self, request_id: &str) -> bool {
        crate::lock_unpoisoned(&self.inner.pending)
            .remove(request_id)
            .is_some()
    }

    /// 输入结束时唤醒所有正在等待宿主响应的调用。
    pub fn cancel_all(&self) {
        let pending = std::mem::take(&mut *crate::lock_unpoisoned(&self.inner.pending));
        drop(pending);
    }

    /// 会话中断时取消所有挂起请求，并为每条请求精确发送一次 `control_cancel_request`。
    pub fn abort_pending(&self) {
        let pending = std::mem::take(&mut *crate::lock_unpoisoned(&self.inner.pending));
        for (request_id, sender) in pending {
            drop(sender);
            let line = ControlCancelRequest { request_id }.to_json_line();
            let _ = (self.inner.write_line)(line);
        }
    }

    pub(crate) async fn request(
        &self,
        payload: ControlRequestPayload,
        cancel: CancellationToken,
        max_line_bytes: Option<usize>,
    ) -> Result<ControlResponse, ExternalPermissionError> {
        if cancel.is_cancelled() {
            return Err(ExternalPermissionError::Aborted);
        }
        let id = self.inner.next_request_id.fetch_add(1, Ordering::Relaxed);
        let request = ControlRequest {
            request_id: format!("req_{id}"),
            request: payload,
        };
        let line = request.to_json_line();
        if let Some(limit) = max_line_bytes
            && line.len().saturating_sub(1) > limit
        {
            return Err(ExternalPermissionError::RequestFailed(format!(
                "Host tool request exceeds the negotiated {limit}-byte JSONL limit"
            )));
        }
        let (sender, receiver) = oneshot::channel();
        crate::lock_unpoisoned(&self.inner.pending).insert(request.request_id.clone(), sender);
        let _pending = PendingRequest {
            control: self,
            request_id: &request.request_id,
            cancel: cancel.clone(),
        };
        (self.inner.write_line)(line)
            .map_err(|error| ExternalPermissionError::RequestFailed(error.to_string()))?;

        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ExternalPermissionError::Aborted),
            result = receiver => result.map_err(|_| ExternalPermissionError::Aborted),
        }
    }

    /// Writes the response envelope to the control stream.
    pub fn send_control_response(&self, response: &ControlResponse) -> io::Result<()> {
        (self.inner.write_line)(response.to_json_line())
    }
}

struct PendingRequest<'a> {
    control: &'a StdioControl,
    request_id: &'a str,
    cancel: CancellationToken,
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        if self.control.remove_pending(self.request_id) && self.cancel.is_cancelled() {
            let line = ControlCancelRequest {
                request_id: self.request_id.to_owned(),
            }
            .to_json_line();
            let _ = (self.control.inner.write_line)(line);
        }
    }
}

impl ExternalPermissionHandler for StdioControl {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            let response = self
                .request(ControlRequestPayload::CanUseTool(request), cancel, None)
                .await?;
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
