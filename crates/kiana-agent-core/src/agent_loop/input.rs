//! Per-delivery metadata travels with an input until it enters the transcript.

use std::sync::Arc;

use super::AgentEventSink;
use crate::types::{AgentEvent, AgentLoopConfig, AgentMessage, BoxFuture, GetMessagesFn};

type OnDelivery = Box<dyn FnOnce(&AgentMessage, bool) + Send + Sync>;

/// An acknowledgment held by the session persistence listener for one queued message.
pub struct QueuedMessageDelivery {
    on_delivery: OnDelivery,
    edited: bool,
}

impl QueuedMessageDelivery {
    /// Confirm only after the corresponding canonical message has been appended.
    pub fn confirm(self, original_message: &AgentMessage) {
        (self.on_delivery)(original_message, self.edited);
    }
}

pub(crate) type DeliveryEventSink =
    Arc<dyn Fn(AgentEvent, Option<QueuedMessageDelivery>) -> BoxFuture<'static, ()> + Send + Sync>;

pub(crate) struct RunEventSink {
    pub(crate) event: AgentEventSink,
    pub(crate) with_delivery: Option<DeliveryEventSink>,
}

impl From<AgentEventSink> for RunEventSink {
    fn from(event: AgentEventSink) -> Self {
        Self {
            event,
            with_delivery: None,
        }
    }
}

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

    pub(super) async fn deliver(self, emit: &RunEventSink) -> AgentMessage {
        (emit.event)(AgentEvent::MessageStart {
            message: self.message.clone(),
        })
        .await;
        let end = AgentEvent::MessageEnd {
            message: self.message.clone(),
        };
        if let (Some(dispatch), Some(on_delivery)) = (&emit.with_delivery, self.on_delivery) {
            dispatch(
                end,
                Some(QueuedMessageDelivery {
                    on_delivery,
                    edited: self.edited,
                }),
            )
            .await;
        } else {
            (emit.event)(end).await;
        }
        self.message
    }
}

pub(crate) type GetRunInputs = Arc<dyn Fn() -> BoxFuture<'static, Vec<RunInput>> + Send + Sync>;

pub(crate) struct RunQueues {
    pub(crate) steering: Option<GetRunInputs>,
    pub(crate) follow_up: Option<GetRunInputs>,
    pub(crate) continuation: Option<crate::agent::continuation::Allowance>,
}

impl RunQueues {
    pub(super) fn from_config(config: &AgentLoopConfig) -> Self {
        Self {
            steering: adapt_queue(config.get_steering_messages.clone()),
            follow_up: adapt_queue(config.get_follow_up_messages.clone()),
            continuation: None,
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
