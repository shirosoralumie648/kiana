//! 宿主自定义工具注册与双向工具调用回调。

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures::FutureExt;
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::{Map, Value};

use crate::{BoxFuture, CancellationToken, ControlResponse};

/// 注册给 Kiana 会话的宿主自定义工具元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDefinition {
    /// 唯一工具名称。
    pub name: String,
    /// 提供给模型的工具用途描述。
    pub description: String,
    /// 工具输入参数的 JSON Schema 对象。
    pub input_schema: Value,
}

impl ToolDefinition {
    /// Defines a host tool with a name, description, and input schema.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
        }
    }
}

/// Kiana 向宿主发起自定义工具调用时的请求载荷。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallRequest {
    /// 被调用的工具名称。
    pub tool_name: String,
    /// 模型传入的工具参数。
    pub input: Value,
    /// 可选的工具调用关联 ID。
    pub tool_use_id: Option<String>,
}

impl ToolCallRequest {
    /// 从 `call_host_tool` / `call_tool` 控制请求原始对象中解析调用参数。
    pub fn from_control_raw(raw: &Value) -> Result<Self, String> {
        let object = raw
            .as_object()
            .ok_or_else(|| "tool call request must be a JSON object".to_owned())?;
        let tool_name = object
            .get("tool_name")
            .or_else(|| object.get("toolName"))
            .or_else(|| object.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| "missing string field 'tool_name' in tool call request".to_owned())?;
        let input = object
            .get("input")
            .or_else(|| object.get("args"))
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        let tool_use_id = object
            .get("tool_use_id")
            .or_else(|| object.get("toolUseId"))
            .or_else(|| object.get("toolUseID"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(Self {
            tool_name: tool_name.to_owned(),
            input,
            tool_use_id,
        })
    }
}

/// 宿主自定义工具的返回结果。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallOutput {
    /// 返回给模型的结构化或文本内容。
    pub content: Value,
    /// 工具是否以模型可见的业务错误结束。
    pub is_error: bool,
}

impl ToolCallOutput {
    /// 返回纯文本工具输出。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: Value::String(text.into()),
            is_error: false,
        }
    }

    /// 返回任意 JSON 值作为工具输出。
    pub fn json(value: Value) -> Self {
        Self {
            content: value,
            is_error: false,
        }
    }

    /// 返回一条模型可见的工具执行错误，不中止宿主会话。
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: Value::String(message.into()),
            is_error: true,
        }
    }

    pub(crate) fn to_response_value(&self, tool_use_id: Option<&str>) -> Value {
        let mut object = Map::new();
        object.insert("content".into(), self.content.clone());
        object.insert("is_error".into(), Value::Bool(self.is_error));
        if let Some(id) = tool_use_id {
            object.insert("tool_use_id".into(), Value::String(id.to_owned()));
        }
        kiana_json::normalize_numbers(Value::Object(object))
    }
}

/// 宿主执行自定义工具时返回的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ToolCallError {
    /// 错误消息文本，也是 `Display` 输出的内容。
    pub message: String,
    /// 为 `true` 时作为工具结果返回给模型（`is_error: true`），否则返回控制帧错误。
    pub model_visible: bool,
}

impl ToolCallError {
    /// 宿主执行失败（返回 `control_response` 错误帧）。
    pub fn host(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            model_visible: false,
        }
    }

    /// 模型可见的工具业务错误（返回 `is_error: true` 的工具输出，让模型自行修正重试）。
    pub fn model_visible(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            model_visible: true,
        }
    }
}

impl From<String> for ToolCallError {
    fn from(message: String) -> Self {
        Self::host(message)
    }
}

impl From<&str> for ToolCallError {
    fn from(message: &str) -> Self {
        Self::host(message)
    }
}

/// 处理宿主自定义工具调用的异步处理器。
pub trait ToolHandler: Send + Sync {
    /// 处理一次宿主自定义工具调用，成功返回工具输出，失败返回 [`ToolCallError`]。
    ///
    /// 调用没有内置超时：`cancel` 在宿主取消这次请求时触发，处理器应尽快返回，取消后
    /// 调用方不再发送响应。返回的错误按 `ToolCallError::model_visible` 分流：`true` 作为
    /// `is_error: true` 的工具输出交给模型，`false` 作为 `control_response` 错误帧返回。
    /// 处理器 panic 会被捕获并当作宿主错误。
    fn call(
        &self,
        request: ToolCallRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ToolCallOutput, ToolCallError>>;
}

type ToolFuture = BoxFuture<'static, Result<ToolCallOutput, ToolCallError>>;
type ToolFn = dyn Fn(ToolCallRequest, CancellationToken) -> ToolFuture + Send + Sync;

/// 将闭包适配为可共享的 [`ToolHandler`]。
pub struct ToolCallback(Box<ToolFn>);

impl ToolCallback {
    /// Wraps a synchronous callback as a host tool handler.
    pub fn from_fn<F>(callback: F) -> Self
    where
        F: Fn(ToolCallRequest, CancellationToken) -> Result<ToolCallOutput, ToolCallError>
            + Send
            + Sync
            + 'static,
    {
        Self::from_async_fn(move |request, cancel| std::future::ready(callback(request, cancel)))
    }

    /// Wraps an asynchronous callback as a host tool handler.
    pub fn from_async_fn<F, Fut>(callback: F) -> Self
    where
        F: Fn(ToolCallRequest, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolCallOutput, ToolCallError>> + Send + 'static,
    {
        Self(Box::new(move |request, cancel| {
            Box::pin(callback(request, cancel))
        }))
    }
}

impl ToolHandler for ToolCallback {
    fn call(
        &self,
        request: ToolCallRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ToolCallOutput, ToolCallError>> {
        (self.0)(request, cancel)
    }
}

/// 绑定了元数据定义与回调实现的宿主自定义工具。
#[derive(Clone)]
pub struct RegisteredTool {
    /// 工具的名称、描述和输入 schema。
    pub definition: ToolDefinition,
    /// 实际执行这个工具的回调。
    pub handler: Arc<dyn ToolHandler>,
}

impl RegisteredTool {
    /// Pairs a wire tool definition with the handler that executes it.
    pub fn new(definition: ToolDefinition, handler: Arc<dyn ToolHandler>) -> Self {
        Self {
            definition,
            handler,
        }
    }
}

type ToolOutcome = (
    String,
    Option<String>,
    Option<Result<ToolCallOutput, ToolCallError>>,
);

pub(crate) struct ToolCallbacks {
    handlers: HashMap<String, Arc<dyn ToolHandler>>,
    pending: HashMap<String, CancellationToken>,
    inflight: FuturesUnordered<BoxFuture<'static, ToolOutcome>>,
}

impl ToolCallbacks {
    pub(crate) fn new(tools: Vec<RegisteredTool>) -> Self {
        let handlers = tools
            .into_iter()
            .map(|tool| (tool.definition.name, tool.handler))
            .collect();
        Self {
            handlers,
            pending: HashMap::new(),
            inflight: FuturesUnordered::new(),
        }
    }

    pub(crate) fn start(&mut self, request_id: String, request: Result<ToolCallRequest, String>) {
        if self.pending.contains_key(&request_id) {
            return;
        }
        let parsed = match request {
            Ok(request) => request,
            Err(error) => {
                self.pending
                    .insert(request_id.clone(), CancellationToken::new());
                self.inflight.push(Box::pin(async move {
                    (request_id, None, Some(Err(ToolCallError::host(error))))
                }));
                return;
            }
        };
        let cancel = CancellationToken::new();
        self.pending.insert(request_id.clone(), cancel.clone());
        let handler = self.handlers.get(&parsed.tool_name).cloned();
        let tool_use_id = parsed.tool_use_id.clone();
        self.inflight.push(Box::pin(async move {
            let outcome = match handler {
                Some(handler) => tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    result = AssertUnwindSafe(async {
                        handler.call(parsed, cancel.clone()).await
                    }).catch_unwind() => Some(result.unwrap_or_else(|_| {
                        Err(ToolCallError::host("custom tool handler panicked"))
                    })),
                },
                None => Some(Err(ToolCallError::host(format!(
                    "No host tool registered with name '{}'",
                    parsed.tool_name
                )))),
            };
            (request_id, tool_use_id, outcome)
        }));
    }

    pub(crate) fn cancel(&self, request_id: &str) {
        if let Some(cancel) = self.pending.get(request_id) {
            cancel.cancel();
        }
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.inflight.is_empty()
    }

    pub(crate) async fn next_response(&mut self) -> Option<ControlResponse> {
        let (request_id, tool_use_id, outcome) = self.inflight.next().await?;
        let cancel = self.pending.remove(&request_id)?;
        if cancel.is_cancelled() {
            return None;
        }
        Some(match outcome? {
            Ok(output) => ControlResponse::Success {
                request_id,
                response: Some(output.to_response_value(tool_use_id.as_deref())),
            },
            Err(error) if error.model_visible => ControlResponse::Success {
                request_id,
                response: Some(
                    ToolCallOutput::error(error.message).to_response_value(tool_use_id.as_deref()),
                ),
            },
            Err(error) => ControlResponse::Error {
                request_id,
                error: error.message,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[tokio::test]
    async fn cancel_before_polling_never_invokes_the_callback() {
        let called = Arc::new(AtomicBool::new(false));
        let handler_called = Arc::clone(&called);
        let tool = RegisteredTool::new(
            ToolDefinition::new(
                "lookup",
                "Find a ticket",
                serde_json::json!({"type":"object"}),
            ),
            Arc::new(ToolCallback::from_fn(move |_, _| {
                handler_called.store(true, Ordering::SeqCst);
                Ok(ToolCallOutput::text("found"))
            })),
        );
        let mut callbacks = ToolCallbacks::new(vec![tool]);
        callbacks.start(
            "cancelled".into(),
            Ok(ToolCallRequest {
                tool_name: "lookup".into(),
                input: Value::Null,
                tool_use_id: None,
            }),
        );
        callbacks.cancel("cancelled");
        assert!(callbacks.next_response().await.is_none());
        assert!(!called.load(Ordering::SeqCst));
    }
}

impl Drop for ToolCallbacks {
    fn drop(&mut self) {
        for cancel in self.pending.values() {
            cancel.cancel();
        }
    }
}
