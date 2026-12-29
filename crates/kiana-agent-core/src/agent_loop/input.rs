//! Per-delivery metadata travels with an input until it enters the transcript.

use std::sync::Arc;

use super::AgentEventSink;
use crate::types::{AgentEvent, AgentLoopConfig, AgentMessage, BoxFuture, GetMessagesFn};

type OnDelivery = Box<dyn FnOnce(&AgentMessage, bool) + Send + Sync>;

pub(crate) struct RunInput {
    pub(crate) message: AgentMessage,
    pub(crate) edited: bool,
    on_delivery: Option<OnDelivery>,
}

impl From<AgentMessage> for RunInput {
    fn from(message: AgentMessage) -> Self {
        Self {
            message,
            edited: false,
            on_delivery: None,
        }
    }
}

impl RunInput {
    pub(crate) fn with_delivery(
        message: AgentMessage,
        on_delivery: impl FnOnce(&AgentMessage, bool) + Send + Sync + 'static,
    ) -> Self {
        Self {
            on_delivery: Some(Box::new(on_delivery)),
            ..Self::from(message)
        }
    }

    pub(super) async fn deliver(self, emit: &AgentEventSink) -> AgentMessage {
        emit(AgentEvent::MessageStart {
            message: self.message.clone(),
        })
        .await;
        emit(AgentEvent::MessageEnd {
            message: self.message.clone(),
        })
        .await;
        if let Some(on_delivery) = self.on_delivery {
            on_delivery(&self.message, self.edited);
        }
        self.message
    }
}

pub(crate) type GetRunInputs = Arc<dyn Fn() -> BoxFuture<'static, Vec<RunInput>> + Send + Sync>;

pub(crate) struct RunQueues {
    pub(crate) steering: Option<GetRunInputs>,
    pub(crate) follow_up: Option<GetRunInputs>,
}

impl RunQueues {
    pub(super) fn from_config(config: &AgentLoopConfig) -> Self {
        Self {
            steering: adapt_queue(config.get_steering_messages.clone()),
            follow_up: adapt_queue(config.get_follow_up_messages.clone()),
        }
    }

    pub(super) async fn poll_steering(&self) -> Vec<RunInput> {
        poll(&self.steering).await
    }

    pub(super) async fn poll_follow_up(&self) -> Vec<RunInput> {
        poll(&self.follow_up).await
    }
}

fn adapt_queue(get_messages: Option<GetMessagesFn>) -> Option<GetRunInputs> {
    let get_messages = get_messages?;
    Some(Arc::new(move || {
        let messages = get_messages();
        Box::pin(async move { messages.await.into_iter().map(RunInput::from).collect() })
    }))
}

async fn poll(get_messages: &Option<GetRunInputs>) -> Vec<RunInput> {
    match get_messages {
        Some(get_messages) => get_messages().await,
        None => Vec::new(),
    }
}
