//! Runs both context projections on the session thread and preserves input on dispatch failure.

use super::*;
use std::future::Future;

impl Core {
    pub(super) fn install_context_hooks(&self, session_id: usize, bridge: SessionThreadBridge) {
        let previous = self.agent.transform_context();
        let hidden_bridge = bridge.clone();
        self.agent
            .set_transform_context(Some(Arc::new(move |messages, signal| {
                let previous = previous.clone();
                dispatch_context(
                    &hidden_bridge,
                    messages,
                    signal,
                    move |mut messages, signal| async move {
                        match lookup_core(session_id) {
                            Some(core) => {
                                order_request_sections(&mut messages);
                                core.transform_hidden_declarations(messages, signal, previous)
                                    .await
                            }
                            None => messages,
                        }
                    },
                )
            })));

        let previous = self.agent.transform_context();
        self.agent
            .set_transform_context(Some(Arc::new(move |messages, signal| {
                let previous = previous.clone();
                dispatch_context(
                    &bridge,
                    messages,
                    signal,
                    move |messages, signal| async move {
                        match lookup_core(session_id) {
                            Some(core) => {
                                core.transform_request_prompt(messages, signal, previous)
                                    .await
                            }
                            None => messages,
                        }
                    },
                )
            })));
    }

    async fn transform_request_prompt(
        &self,
        messages: Vec<AgentMessage>,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::types::TransformContextFn>,
    ) -> Vec<AgentMessage> {
        let mut messages = match previous {
            Some(previous) => previous(messages, signal).await,
            None => messages,
        };
        let options = lock(&self.run_system_prompt_options).clone();
        let forced = options
            .as_ref()
            .and_then(|options| self.forced_system_prompt(options));
        if let Some(forced) = forced {
            let llm = convert_to_llm(&messages);
            let current = get_current_system_message(&llm);
            let head = SystemMessage {
                role: SystemRole::System,
                content: SystemContent::Text(forced),
                sections: None,
                tools_added: current
                    .as_ref()
                    .and_then(|message| message.tools_added.clone()),
                tools_removed: None,
                timestamp: current
                    .as_ref()
                    .map_or_else(now_ms, |message| message.timestamp),
            };
            messages.retain(|message| message.role() != "system");
            messages.insert(0, AgentMessage::Standard(Message::System(head)));
        }
        let llm = (self.agent.convert_to_llm())(messages.clone());
        self.mint_main_attestation(&llm);
        messages
    }
}

fn order_request_sections(messages: &mut [AgentMessage]) {
    let system: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(message @ Message::System(_)) => Some(message.clone()),
            _ => None,
        })
        .collect();
    let Some(sections) = get_current_system_message(&system).and_then(|message| message.sections)
    else {
        return;
    };
    if !sections.contains_key("mode_contract") {
        return;
    }
    let mut ordered = sections.clone();
    order_layered_prompt_sections(&mut ordered);
    if ordered.keys().eq(sections.keys()) {
        return;
    }
    // Transcript patches append new slots. Reorder before extensions run, preserving their
    // freedom to add separate system messages and preserving the transcript's tool deltas.
    let mut ordered = Some(ordered);
    for message in messages {
        if let AgentMessage::Standard(Message::System(system)) = message
            && system.sections.is_some()
        {
            system.sections = ordered.take();
        }
    }
}

fn dispatch_context<F, Fut>(
    bridge: &SessionThreadBridge,
    messages: Vec<AgentMessage>,
    signal: Option<CancellationToken>,
    transform: F,
) -> futures::future::BoxFuture<'static, Vec<AgentMessage>>
where
    F: FnOnce(Vec<AgentMessage>, Option<CancellationToken>) -> Fut + Send + 'static,
    Fut: Future<Output = Vec<AgentMessage>> + 'static,
{
    let original = messages.clone();
    let signal_for_transform = signal.clone();
    let result = bridge.dispatch(signal_for_transform.clone(), move || {
        transform(messages, signal_for_transform)
    });
    Box::pin(async move {
        result.await.unwrap_or_else(|error| {
            // Agent-core checks the run signal before opening a provider stream.
            if let Some(signal) = signal {
                signal.cancel();
            }
            log_bridge_error("context transform did not run to completion", error);
            original
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Vec<AgentMessage> {
        vec![AgentMessage::Standard(Message::User(
            kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text("conversation history".to_owned()),
                timestamp: 12,
            },
        ))]
    }

    #[tokio::test]
    async fn context_bridge_preserves_input_after_panic_cancellation_or_driver_loss() {
        let host = tokio::task::LocalSet::new();
        let bridge = host
            .run_until(async {
                let bridge = SessionThreadBridge::bind();
                let failed_run = CancellationToken::new();
                let result =
                    dispatch_context(&bridge, input(), Some(failed_run.clone()), |_, _| async {
                        panic!("transform failed")
                    })
                    .await;
                assert_eq!(result, input());
                assert!(failed_run.is_cancelled());

                let signal = CancellationToken::new();
                signal.cancel();
                let result =
                    dispatch_context(&bridge, input(), Some(signal), |_, _| async { Vec::new() })
                        .await;
                assert_eq!(result, input());

                let result =
                    dispatch_context(&bridge, input(), None, |_, _| async { Vec::new() }).await;
                assert!(result.is_empty());
                bridge
            })
            .await;
        drop(host);
        let result = dispatch_context(&bridge, input(), None, |_, _| async { Vec::new() }).await;
        assert_eq!(result, input());
    }
}
