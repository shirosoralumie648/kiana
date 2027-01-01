//! Per-delivery metadata travels with an input until it enters the transcript.

use std::sync::Arc;

use super::AgentEventSink;
use crate::types::{AgentEvent, AgentLoopConfig, AgentMessage, BoxFuture, GetMessagesFn};

type OnDelivery = Box<dyn FnOnce(&AgentMessage, bool) + Send + Sync>;

enum DeliveryOrigin {
    Queued(OnDelivery),
    LoopReminder,
}

/// Per-message metadata for the session persistence listener, outside the model transcript.
pub struct QueuedMessageDelivery {
    origin: DeliveryOrigin,
    edited: bool,
}

impl QueuedMessageDelivery {
    /// Only the agent loop creates these reminders. User text cannot set the origin.
    pub fn is_loop_reminder(&self) -> bool {
        matches!(self.origin, DeliveryOrigin::LoopReminder)
    }

    /// Acknowledge a queued input only after its canonical message has been appended.
    pub fn confirm(self, original_message: &AgentMessage) {
        if let DeliveryOrigin::Queued(on_delivery) = self.origin {
            on_delivery(original_message, self.edited);
        }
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
    origin: Option<DeliveryOrigin>,
}

impl From<AgentMessage> for RunInput {
    fn from(message: AgentMessage) -> Self {
        Self {
            message,
            edited: false,
            origin: None,
        }
    }
}

impl RunInput {
    pub(crate) fn with_delivery(
        message: AgentMessage,
        on_delivery: impl FnOnce(&AgentMessage, bool) + Send + Sync + 'static,
    ) -> Self {
        Self {
            origin: Some(DeliveryOrigin::Queued(Box::new(on_delivery))),
            ..Self::from(message)
        }
    }

    pub(super) fn loop_reminder(reminders: Vec<String>) -> Self {
        Self {
            origin: Some(DeliveryOrigin::LoopReminder),
            ..Self::from(super::request::reminder_message(reminders))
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
        if let (Some(dispatch), Some(origin)) = (&emit.with_delivery, self.origin) {
            dispatch(
                end,
                Some(QueuedMessageDelivery {
                    origin,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delivery_distinguishes_a_loop_reminder_from_identical_user_input() {
        let reminder = RunInput::loop_reminder(vec!["check".into()]);
        let original = reminder.message.clone();
        let (send, received) = std::sync::mpsc::channel();
        let sink = RunEventSink {
            event: Arc::new(|_| Box::pin(async {})),
            with_delivery: Some(Arc::new(move |event, delivery| {
                let AgentEvent::MessageEnd { message } = event else {
                    panic!("expected message end");
                };
                let delivery = delivery.unwrap();
                send.send(delivery.is_loop_reminder()).unwrap();
                delivery.confirm(&message);
                Box::pin(async {})
            })),
        };
        let (ack, confirmed) = std::sync::mpsc::channel();
        let mut queued = RunInput::with_delivery(original.clone(), move |_, edited| {
            ack.send(edited).unwrap();
        });
        queued.edited = true;
        assert_eq!(reminder.deliver(&sink).await, original);
        RunInput::from(original.clone()).deliver(&sink).await;
        assert_eq!(queued.deliver(&sink).await, original);
        assert_eq!(received.try_iter().collect::<Vec<_>>(), [true, false]);
        assert!(confirmed.try_recv().unwrap());
    }
}
