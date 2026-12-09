//! 运行必须在本次事件内完成的钩子。

use std::future::Future;

use crate::hooks::command;
use crate::hooks::config::HookHandlerConfig;
use crate::hooks::http;

use super::{HookInputs, HookOutcome, HookRunRecord, HookRunner, HookTurnState, RegisteredHook};

impl HookRunner {
    pub(super) async fn run_sync_hook(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        hook: &RegisteredHook,
        input_json: &str,
        inputs: &mut HookInputs,
        cancelled: impl Future<Output = ()>,
    ) -> (Option<HookRunRecord>, bool) {
        let record = match &hook.handler {
            HookHandlerConfig::Command(command_config) => {
                let context = self.command_context(hook, state.depth);
                let run = command::run_command(
                    &command_config.command,
                    command_config.timeout,
                    input_json,
                    &context,
                    cancelled,
                )
                .await;
                if run.cancelled && !command_config.failure_blocks() {
                    return (None, true);
                }
                let cancelled = run.cancelled;
                let record = self.apply_command_run(
                    outcome,
                    state,
                    hook.source,
                    command_config,
                    run,
                    &mut inputs.current,
                    &mut inputs.updated,
                );
                return (Some(record), cancelled);
            }
            HookHandlerConfig::Http(http_config) => {
                let run = tokio::select! {
                    biased;
                    () = cancelled => {
                        if http_config.failure_blocks() {
                            self.apply_hook_failure(
                                outcome, hook.source,
                                format!("HTTP request to `{}` was cancelled", http_config.url),
                            );
                        }
                        return (None, true);
                    }
                    run = http::run_http(&self.client, http_config, &self.policy, input_json) => run,
                };
                self.apply_http_run(
                    outcome,
                    state,
                    hook.source,
                    http_config,
                    run,
                    &mut inputs.current,
                    &mut inputs.updated,
                )
            }
            HookHandlerConfig::Prompt(prompt) => {
                self.run_prompt(outcome, state, hook.source, prompt, input_json, cancelled)
                    .await
            }
        };
        (Some(record), false)
    }
}
