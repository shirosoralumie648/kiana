//! Query event streams, completion results, and cancellation.

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use futures::Stream;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::WaitForCancellationFutureOwned;

use crate::turn::{TurnAccumulator, TurnSummary};
use crate::{
    AssistantStreamEvent, CancellationToken, ControlRequest, ControlResponse, ResultObject,
    SdkError, StreamEvent,
};

/// Kiana 为当前查询写出的协议消息。
#[derive(Debug, Clone, PartialEq)]
pub enum ProtocolEvent {
    /// 会话头消息（`session` / `header` 类型），携带会话 ID。
    Header(Value),
    /// 尚未强类型化的流事件 JSON。
    Event(Value),
    /// 查询的终态结果对象。
    Result(ResultObject),
    /// Kiana 发来、需要宿主回应的控制请求。
    ControlRequest(ControlRequest),
    /// 宿主发回 Kiana 的控制响应。
    ControlResponse(ControlResponse),
}

impl ProtocolEvent {
    /// 提取顶层或嵌套在 `message_update` 中的助手文本增量。
    pub fn text_delta(&self) -> Option<&str> {
        let Self::Event(event) = self else {
            return None;
        };
        let delta_event = if event.get("type")?.as_str()? == "message_update" {
            event.get("assistantMessageEvent")?
        } else {
            event
        };
        if delta_event.get("type")?.as_str()? == "text_delta" {
            delta_event.get("delta")?.as_str()
        } else {
            None
        }
    }

    /// 提取顶层或嵌套在 `message_update` 中的助手思考增量。
    pub fn thinking_delta(&self) -> Option<&str> {
        let Self::Event(event) = self else {
            return None;
        };
        let delta_event = if event.get("type")?.as_str()? == "message_update" {
            event.get("assistantMessageEvent")?
        } else {
            event
        };
        if delta_event.get("type")?.as_str()? == "thinking_delta" {
            delta_event.get("delta")?.as_str()
        } else {
            None
        }
    }
}

/// 为 [`StreamEvent`] 提供与线格式无关的助手文本、思考与执行输出访问方法。
pub trait StreamEventExt {
    /// 提取顶层或嵌套在 `message_update` 中的助手文本增量。
    fn text_delta(&self) -> Option<&str>;

    /// 提取顶层或嵌套在 `message_update` 中的助手思考增量。
    fn thinking_delta(&self) -> Option<&str>;

    /// 提取 `bash_execution_update` 中的 Shell 输出增量。
    fn bash_output_delta(&self) -> Option<&str>;
}

impl StreamEventExt for StreamEvent {
    fn text_delta(&self) -> Option<&str> {
        match self {
            Self::TextDelta { delta, .. }
            | Self::MessageUpdate {
                assistant_message_event: AssistantStreamEvent::TextDelta { delta, .. },
                ..
            } => Some(delta),
            _ => None,
        }
    }

    fn thinking_delta(&self) -> Option<&str> {
        match self {
            Self::ThinkingDelta { delta, .. }
            | Self::MessageUpdate {
                assistant_message_event: AssistantStreamEvent::ThinkingDelta { delta, .. },
                ..
            } => Some(delta),
            _ => None,
        }
    }

    fn bash_output_delta(&self) -> Option<&str> {
        match self {
            Self::BashExecutionUpdate { delta, .. } => Some(delta),
            _ => None,
        }
    }
}

/// 为协议 [`ResultObject`] 提供失败归因转换和强类型结构化输出反序列化扩展。
pub trait ResultObjectExt {
    /// 当 `is_error() == true` 时将结果转为语义化 [`SdkError`]，避免调用方静默吞掉失败轮次。
    fn into_ok(self) -> Result<ResultObject, SdkError>;

    /// 若存在 `structured_output` 则反序列化为目标类型 `T`。
    fn structured_output_as<T: DeserializeOwned>(&self) -> Result<Option<T>, SdkError>;

    /// 要求存在 `structured_output` 并反序列化为目标类型 `T`，缺失时返回协议错误。
    fn require_structured_output<T: DeserializeOwned>(&self) -> Result<T, SdkError>;
}

impl ResultObjectExt for ResultObject {
    fn into_ok(self) -> Result<ResultObject, SdkError> {
        if self.is_error() {
            Err(SdkError::from_result(self))
        } else {
            Ok(self)
        }
    }

    fn structured_output_as<T: DeserializeOwned>(&self) -> Result<Option<T>, SdkError> {
        self.structured_output
            .as_ref()
            .map(|value| {
                serde_json::from_value(value.clone()).map_err(|error| {
                    SdkError::Protocol(format!("Failed to deserialize structured_output: {error}"))
                })
            })
            .transpose()
    }

    fn require_structured_output<T: DeserializeOwned>(&self) -> Result<T, SdkError> {
        self.structured_output_as()?.ok_or_else(|| {
            SdkError::Protocol("Result does not contain structured_output".to_owned())
        })
    }
}

/// 采用 headless 协议类型的查询事件。未来新增的流事件保留原始 JSON。
#[derive(Debug, Clone, PartialEq)]
pub enum TypedProtocolEvent {
    /// 已反序列化为强类型的流事件。
    Stream(StreamEvent),
    /// 查询的终态结果对象。
    Result(ResultObject),
    /// 需要宿主回应的控制请求。
    ControlRequest(ControlRequest),
    /// 宿主发回的控制响应。
    ControlResponse(ControlResponse),
}

impl TypedProtocolEvent {
    /// 提取助手文本增量，兼容两种事件格式。
    pub fn text_delta(&self) -> Option<&str> {
        match self {
            Self::Stream(event) => event.text_delta(),
            _ => None,
        }
    }

    /// 提取助手思考增量，兼容两种事件格式。
    pub fn thinking_delta(&self) -> Option<&str> {
        match self {
            Self::Stream(event) => event.thinking_delta(),
            _ => None,
        }
    }

    /// 提取 Bash 输出增量。
    pub fn bash_output_delta(&self) -> Option<&str> {
        match self {
            Self::Stream(event) => event.bash_output_delta(),
            _ => None,
        }
    }
}

impl TryFrom<ProtocolEvent> for TypedProtocolEvent {
    type Error = serde_json::Error;

    fn try_from(event: ProtocolEvent) -> Result<Self, Self::Error> {
        Ok(match event {
            ProtocolEvent::Header(value) | ProtocolEvent::Event(value) => {
                Self::Stream(serde_json::from_value(value)?)
            }
            ProtocolEvent::Result(result) => Self::Result(result),
            ProtocolEvent::ControlRequest(request) => Self::ControlRequest(request),
            ProtocolEvent::ControlResponse(response) => Self::ControlResponse(response),
        })
    }
}

/// 单轮查询的事件流。可用 [`futures::StreamExt::next`] 读取类型化事件。
///
/// 在结果到达前丢弃查询会请求中断。若子进程未在宽限时间内结束该轮，SDK 会终止会话。
#[derive(Debug)]
pub struct Query {
    events: Option<mpsc::Receiver<Result<ProtocolEvent, SdkError>>>,
    pending: VecDeque<Result<ProtocolEvent, SdkError>>,
    result: Option<ResultObject>,
    registration: Option<crate::process::QueryRegistration>,
    cancel: Option<Pin<Box<WaitForCancellationFutureOwned>>>,
}

impl Query {
    pub(crate) fn new(
        events: mpsc::Receiver<Result<ProtocolEvent, SdkError>>,
        registration: crate::process::QueryRegistration,
        cancel: Option<CancellationToken>,
        startup: Vec<Result<ProtocolEvent, SdkError>>,
    ) -> Self {
        Self {
            events: Some(events),
            pending: startup.into(),
            result: None,
            registration: Some(registration),
            cancel: cancel.map(|token| Box::pin(token.cancelled_owned())),
        }
    }

    /// 按协议顺序读取下一条事件。收到结果或会话结束后，流会关闭。
    pub async fn next_event(&mut self) -> Option<Result<ProtocolEvent, SdkError>> {
        poll_fn(|cx| self.poll_event(cx)).await
    }

    /// 按协议顺序读取下一条类型化事件，与 [`Self::next_event`] 共享读取位置。
    ///
    /// 已知事件携带无效字段时，本次读取返回协议错误，仍可继续读取后续事件或结果。
    pub async fn next_typed_event(&mut self) -> Option<Result<TypedProtocolEvent, SdkError>> {
        futures::StreamExt::next(self).await
    }

    /// 读取下一段助手文本，与原始和类型化事件读取共享位置。
    /// 跳过无文本增量的事件，传播传输错误。
    pub async fn next_text_delta(&mut self) -> Option<Result<String, SdkError>> {
        while let Some(event) = self.next_event().await {
            match event {
                Ok(event) => {
                    if let Some(delta) = event.text_delta() {
                        return Some(Ok(delta.to_owned()));
                    }
                }
                Err(error) => return Some(Err(error)),
            }
        }
        None
    }

    /// 将后续文本增量依次传给回调，然后返回本轮结果。
    pub async fn collect_text(
        mut self,
        mut on_delta: impl FnMut(&str),
    ) -> Result<ResultObject, SdkError> {
        while let Some(event) = self.next_event().await {
            let event = event?;
            if let ProtocolEvent::Result(result) = event {
                return Ok(result);
            }
            if let Some(delta) = event.text_delta() {
                on_delta(delta);
            }
        }
        self.result().await
    }

    /// 消费剩余事件并聚合本轮的文本、思考、Bash 输出、工具调用与审批事件摘要。
    pub async fn collect_turn(self) -> Result<TurnSummary, SdkError> {
        self.collect_turn_with_handler(|_| {}).await
    }

    /// 边回调每条强类型事件、边聚合本轮完整执行摘要。
    pub async fn collect_turn_with_handler(
        mut self,
        mut on_event: impl FnMut(&TypedProtocolEvent),
    ) -> Result<TurnSummary, SdkError> {
        let mut accumulator = TurnAccumulator::default();
        while let Some(event) = self.next_typed_event().await {
            let event = event?;
            on_event(&event);
            if let TypedProtocolEvent::Result(result) = event {
                return Ok(accumulator.finish(result));
            }
            accumulator.record(&event);
        }
        let result = self.result().await?;
        Ok(accumulator.finish(result))
    }

    /// 读到本轮结果，也可取回此前通过 [`Self::next_event`] 读到的结果。
    /// 需要在等待超时时中断当前轮次时，可使用 [`Self::result_with_timeout`]。
    pub async fn result(&mut self) -> Result<ResultObject, SdkError> {
        if let Some(result) = &self.result {
            return Ok(result.clone());
        }
        while let Some(event) = self.next_event().await {
            if let ProtocolEvent::Result(result) = event? {
                return Ok(result);
            }
        }
        Err(SdkError::Closed)
    }

    /// 在给定时间内等待读取结果。超时会立即请求中断并关闭此查询的事件游标。
    pub async fn result_with_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<ResultObject, SdkError> {
        match tokio::time::timeout(timeout, self.result()).await {
            Ok(result) => result,
            Err(_) => {
                self.finish();
                Err(SdkError::Timeout)
            }
        }
    }

    /// 等待读取结果，同时响应外部取消令牌并在取消时主动发送 `interrupt`。
    pub async fn result_with_cancel(
        &mut self,
        cancel: CancellationToken,
    ) -> Result<ResultObject, SdkError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                self.finish();
                Err(SdkError::Cancelled)
            }
            result = self.result() => result,
        }
    }

    fn finish(&mut self) {
        self.registration.take();
        self.events.take();
        self.pending.clear();
        self.cancel.take();
    }

    fn poll_event(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<ProtocolEvent, SdkError>>> {
        let Some(events) = &mut self.events else {
            return Poll::Ready(None);
        };
        if let Some(cancel) = &mut self.cancel
            && cancel.as_mut().poll(cx).is_ready()
        {
            self.finish();
            return Poll::Ready(Some(Err(SdkError::Cancelled)));
        }
        let event = match self.pending.pop_front() {
            Some(event) => Some(event),
            None => ready!(events.poll_recv(cx)),
        };
        match &event {
            Some(Ok(ProtocolEvent::Result(result))) => {
                self.result = Some(result.clone());
                self.finish();
            }
            Some(Err(_)) | None => self.finish(),
            _ => {}
        }
        Poll::Ready(event)
    }
}

impl Stream for Query {
    type Item = Result<TypedProtocolEvent, SdkError>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_event(cx).map(|event| {
            event.map(|event| {
                event.and_then(|event| {
                    TypedProtocolEvent::try_from(event).map_err(|error| {
                        SdkError::Protocol(format!("Invalid stream event: {error}"))
                    })
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn known_stream_event_fields_are_typed_and_validated() {
        let value = json!({"type": "text_delta", "delta": "hello", "query_id": "q"});
        assert!(matches!(
            TypedProtocolEvent::try_from(ProtocolEvent::Event(value)),
            Ok(TypedProtocolEvent::Stream(StreamEvent::TextDelta { delta, context }))
                if delta == "hello" && context.query_id.as_deref() == Some("q")
        ));
        let malformed = json!({"type": "text_delta", "delta": 3});
        assert!(TypedProtocolEvent::try_from(ProtocolEvent::Event(malformed)).is_err());
    }
}
