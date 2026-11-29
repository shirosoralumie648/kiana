use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use futures::stream::{FuturesUnordered, StreamExt};

use crate::{CancellationToken, ControlResponse, PermissionPromptOutcome, PermissionPromptRequest};

/// 可在线程之间转移的装箱 future。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 宿主处理权限请求时返回的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PermissionError(pub String);

impl PermissionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl From<String> for PermissionError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for PermissionError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// 由宿主决定是否允许 Kiana 调用工具。
pub trait PermissionHandler: Send + Sync {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>>;
}

type Decision = (
    String,
    Option<Result<PermissionPromptOutcome, PermissionError>>,
);

pub(crate) struct PermissionCallbacks {
    handler: Option<Arc<dyn PermissionHandler>>,
    pending: HashMap<String, CancellationToken>,
    decisions: FuturesUnordered<BoxFuture<'static, Decision>>,
}

impl PermissionCallbacks {
    pub(crate) fn new(handler: Option<Arc<dyn PermissionHandler>>) -> Self {
        Self {
            handler,
            pending: HashMap::new(),
            decisions: FuturesUnordered::new(),
        }
    }

    pub(crate) fn start(&mut self, request_id: String, request: PermissionPromptRequest) {
        if self.pending.contains_key(&request_id) {
            return;
        }
        let cancel = CancellationToken::new();
        self.pending.insert(request_id.clone(), cancel.clone());
        let handler = self.handler.clone();
        self.decisions.push(Box::pin(async move {
            let outcome = match handler {
                Some(handler) => tokio::select! {
                    // 先轮询回调，让等待取消令牌的回调有机会收尾。
                    biased;
                    outcome = handler.decide(request, cancel.clone()) => Some(outcome),
                    _ = cancel.cancelled() => None,
                },
                None => Some(Err(PermissionError::new(
                    "No permission handler is configured",
                ))),
            };
            (request_id, outcome)
        }));
    }

    pub(crate) fn cancel(&self, request_id: &str) {
        if let Some(cancel) = self.pending.get(request_id) {
            cancel.cancel();
        }
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.decisions.is_empty()
    }

    pub(crate) async fn next_response(&mut self) -> Option<ControlResponse> {
        let (request_id, outcome) = self.decisions.next().await?;
        let cancel = self.pending.remove(&request_id)?;
        if cancel.is_cancelled() {
            return None;
        }
        let outcome = outcome?.and_then(|outcome| {
            outcome
                .to_json_value()
                .map_err(|error| PermissionError::new(error.to_string()))
        });
        Some(match outcome {
            Ok(response) => ControlResponse::Success {
                request_id,
                response: Some(response),
            },
            Err(error) => ControlResponse::Error {
                request_id,
                error: error.to_string(),
            },
        })
    }
}

impl Drop for PermissionCallbacks {
    fn drop(&mut self) {
        for cancel in self.pending.values() {
            cancel.cancel();
        }
    }
}
