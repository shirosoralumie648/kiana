use serde_json::Value;
use tokio::sync::mpsc;

use crate::{ControlRequest, ControlResponse, ResultObject, SdkError};

/// Kiana 为当前查询写出的协议消息。
#[derive(Debug, Clone, PartialEq)]
pub enum ProtocolEvent {
    Header(Value),
    Event(Value),
    Result(ResultObject),
    ControlRequest(ControlRequest),
    ControlResponse(ControlResponse),
}

/// 单轮查询的事件流。
#[derive(Debug)]
pub struct Query {
    events: mpsc::UnboundedReceiver<Result<ProtocolEvent, SdkError>>,
    result: Option<ResultObject>,
}

impl Query {
    pub(crate) fn new(events: mpsc::UnboundedReceiver<Result<ProtocolEvent, SdkError>>) -> Self {
        Self {
            events,
            result: None,
        }
    }

    /// 按协议顺序读取下一条事件。收到结果或会话结束后，流会关闭。
    pub async fn next_event(&mut self) -> Option<Result<ProtocolEvent, SdkError>> {
        let event = self.events.recv().await?;
        if let Ok(ProtocolEvent::Result(result)) = &event {
            self.result = Some(result.clone());
        }
        Some(event)
    }

    /// 读到本轮结果，也可取回此前通过 [`Self::next_event`] 读到的结果。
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
}
