//! Permission requests and host callbacks for pending tool execution.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::Arc;

use futures::FutureExt;
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;

use crate::{CancellationToken, ControlResponse, PermissionPromptOutcome, PermissionPromptRequest};

/// 可在线程之间转移的装箱 future。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 宿主处理权限请求时返回的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PermissionError(/** 错误文本。 */ pub String);

impl PermissionError {
    /// Creates an error from the message returned by the host permission handler.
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
    /// 对一次工具调用请求作出允许、拒绝或改写的裁决；取消令牌触发时应尽快结束。
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>>;
}

type CallbackFuture = BoxFuture<'static, Result<PermissionPromptOutcome, PermissionError>>;
type Callback = dyn Fn(PermissionPromptRequest, CancellationToken) -> CallbackFuture + Send + Sync;

/// 将闭包适配为可在多个会话之间共享的权限处理器。
pub struct PermissionCallback(Box<Callback>);

impl PermissionCallback {
    /// 使用可以立即返回的同步闭包决定是否允许工具调用。
    pub fn from_fn<F>(callback: F) -> Self
    where
        F: Fn(
                PermissionPromptRequest,
                CancellationToken,
            ) -> Result<PermissionPromptOutcome, PermissionError>
            + Send
            + Sync
            + 'static,
    {
        Self::from_async_fn(move |request, cancel| std::future::ready(callback(request, cancel)))
    }

    /// 使用异步闭包决定是否允许工具调用。
    pub fn from_async_fn<F, Fut>(callback: F) -> Self
    where
        F: Fn(PermissionPromptRequest, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<PermissionPromptOutcome, PermissionError>> + Send + 'static,
    {
        Self(Box::new(move |request, cancel| {
            Box::pin(callback(request, cancel))
        }))
    }
}

impl PermissionHandler for PermissionCallback {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>> {
        (self.0)(request, cancel)
    }
}

/// 为协议权限结果提供简写。SDK 发送响应时会填充原请求的工具调用 ID。
pub trait PermissionPromptOutcomeExt {
    /// 允许调用并保留原始输入。
    fn allow() -> Self;

    /// 允许调用并用给定的 JSON 对象替换输入。
    fn allow_with_input(input: Value) -> Self;

    /// 拒绝调用并说明原因。
    fn deny(reason: impl Into<String>) -> Self;

    /// 拒绝调用并停止当前轮次。
    fn deny_and_interrupt(reason: impl Into<String>) -> Self;
}

impl PermissionPromptOutcomeExt for PermissionPromptOutcome {
    fn allow() -> Self {
        Self::Allow {
            updated_input: None,
            updated_permissions: Vec::new(),
            tool_use_id: None,
        }
    }

    fn allow_with_input(input: Value) -> Self {
        Self::Allow {
            updated_input: Some(input),
            updated_permissions: Vec::new(),
            tool_use_id: None,
        }
    }

    fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            message: reason.into(),
            interrupt: false,
            tool_use_id: None,
        }
    }

    fn deny_and_interrupt(reason: impl Into<String>) -> Self {
        Self::Deny {
            message: reason.into(),
            interrupt: true,
            tool_use_id: None,
        }
    }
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
        let request_tool_use_id = request.tool_use_id.clone();
        self.decisions.push(Box::pin(async move {
            let mut outcome = match handler {
                Some(handler) => tokio::select! {
                    // 先轮询回调，让等待取消令牌的回调有机会收尾。
                    biased;
                    outcome = AssertUnwindSafe(async {
                        handler.decide(request, cancel.clone()).await
                    }).catch_unwind() => Some(outcome.unwrap_or_else(|_| {
                        Err(PermissionError::new("permission handler panicked"))
                    })),
                    _ = cancel.cancelled() => None,
                },
                None => Some(Err(PermissionError::new(
                    "No permission handler is configured",
                ))),
            };
            if let Some(Ok(outcome)) = &mut outcome {
                let tool_use_id = match outcome {
                    PermissionPromptOutcome::Allow { tool_use_id, .. }
                    | PermissionPromptOutcome::Deny { tool_use_id, .. } => tool_use_id,
                };
                if tool_use_id.is_none() {
                    *tool_use_id = request_tool_use_id;
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(tool_use_id: Option<&str>) -> PermissionPromptRequest {
        let value = json!({
            "tool_name": "Read",
            "input": { "path": "README.md" },
            "tool_use_id": tool_use_id,
        });
        PermissionPromptRequest::from_json_value(&value).unwrap()
    }

    async fn respond(handler: PermissionCallback, request_id: Option<&str>) -> Value {
        let mut callbacks = PermissionCallbacks::new(Some(Arc::new(handler)));
        callbacks.start("prompt-id".into(), request(request_id));
        let Some(ControlResponse::Success {
            request_id,
            response: Some(response),
        }) = callbacks.next_response().await
        else {
            panic!("expected successful permission response");
        };
        assert_eq!(request_id, "prompt-id");
        response
    }

    #[tokio::test]
    async fn sync_callback_can_allow_with_original_input_and_inherited_id() {
        let handler = PermissionCallback::from_fn(|request, cancel| {
            assert_eq!(request.tool_name, "Read");
            assert!(!cancel.is_cancelled());
            Ok(PermissionPromptOutcome::allow())
        });
        assert_eq!(
            respond(handler, Some("request-tool-id")).await,
            json!({
                "behavior": "allow",
                "updatedInput": {},
                "updatedPermissions": [],
                "toolUseID": "request-tool-id",
            })
        );
    }

    #[tokio::test]
    async fn async_callback_can_deny_and_interrupt_with_an_explicit_id() {
        let handler = PermissionCallback::from_async_fn(|request, _| async move {
            let mut outcome = PermissionPromptOutcome::deny_and_interrupt(request.tool_name);
            if let PermissionPromptOutcome::Deny { tool_use_id, .. } = &mut outcome {
                *tool_use_id = Some("explicit-tool-id".into());
            }
            Ok(outcome)
        });
        assert_eq!(
            respond(handler, Some("request-tool-id")).await,
            json!({
                "behavior": "deny",
                "message": "Read",
                "interrupt": true,
                "toolUseID": "explicit-tool-id",
            })
        );
    }

    #[test]
    fn outcome_shortcuts_preserve_replacement_input_and_deny_defaults() {
        let replacement = json!({"path": "other.txt"});
        let outcome = PermissionPromptOutcome::allow_with_input(replacement.clone());
        assert_eq!(
            outcome.to_json_value().unwrap()["updatedInput"],
            replacement
        );
        let outcome = PermissionPromptOutcome::deny("denied");
        assert_eq!(
            outcome.to_json_value().unwrap(),
            json!({"behavior": "deny", "message": "denied", "interrupt": false, "toolUseID": null})
        );
    }
}
