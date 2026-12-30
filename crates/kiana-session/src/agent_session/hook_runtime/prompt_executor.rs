//! Model requests used by configured prompt hooks.

use super::*;

pub(super) struct SessionPromptHookExecutor(pub(super) Weak<Core>);

impl PromptHookExecutor for SessionPromptHookExecutor {
    fn execute(
        &self,
        request: PromptHookRequest,
    ) -> Result<(String, PromptHookFuture<'_>), PromptHookError> {
        let core = self
            .0
            .upgrade()
            .ok_or_else(|| PromptHookError::Model("session is no longer available".to_owned()))?;
        if core.account_bound {
            return Err(PromptHookError::Model(
                "固定账号请求已暂停：当前不支持模型钩子".into(),
            ));
        }
        let runtime = core.model_runtime.clone();
        let model = match request.model {
            Some(reference) => {
                find_exact_model_reference_match(&reference, &runtime.get_models(None)).ok_or_else(
                    || PromptHookError::Model(format!("could not resolve model {reference:?}")),
                )?
            }
            None => core.current_model().ok_or_else(|| {
                PromptHookError::Model("the session has no current model".to_owned())
            })?,
        };
        let selected_model = model.id.clone();
        let signal = core.agent.signal().unwrap_or_default().child_token();
        let future: PromptHookFuture<'_> = Box::pin(async move {
            // Timeout or cancellation must also stop provider work started in another task.
            let _cancel_on_drop = signal.clone().drop_guard();
            let context = Context {
                system_prompt: Some(PROMPT_HOOK_SYSTEM.to_owned()),
                messages: vec![Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(request.prompt),
                    timestamp: now_ms(),
                })],
                tools: None,
            };
            let options = SimpleStreamOptions {
                base: StreamOptions {
                    signal: Some(signal),
                    ..Default::default()
                },
                ..Default::default()
            };
            let response = runtime
                .complete_simple(&model, &context, options.into())
                .await;
            if response.stop_reason != StopReason::Stop {
                return Err(PromptHookError::Provider {
                    model: response.model,
                    message: response.error_message.unwrap_or_else(|| {
                        format!("model request ended with {:?}", response.stop_reason)
                    }),
                });
            }
            Ok(PromptHookResponse {
                model: response.model,
                text: content_text_assistant(&response.content, ""),
            })
        });
        Ok((selected_model, future))
    }

    fn status(&self, event: HookEvent, status: PromptHookStatus<'_>) {
        let Some(core) = self.0.upgrade() else { return };
        let hook_event = event.as_str().to_owned();
        let event = match status {
            PromptHookStatus::Started(status_message) => AgentSessionEvent::HookStarted {
                hook_event,
                status_message: status_message.map(str::to_owned),
            },
            PromptHookStatus::Finished => AgentSessionEvent::HookFinished { hook_event },
        };
        core.hook_runtime.emit(event);
    }
}
