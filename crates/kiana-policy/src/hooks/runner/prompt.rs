//! 通过宿主模型执行器运行提示词钩子。
//! 协调执行状态、取消与超时，并记录模型返回的结果。

use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use crate::hooks::audit::{HookAuditOutcome, HookHandlerKind};
use crate::hooks::event::{HookDecision, HookEvent, HookSource};
use crate::hooks::prompt::{
    PromptHookConfig, PromptHookError, PromptHookExecutor, PromptHookRequest, PromptHookStatus,
    parse_response, render_prompt,
};

use super::{HookOutcome, HookRunRecord, HookRunner, HookTurnState};

impl HookRunner {
    pub(super) async fn run_prompt(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        hook: &PromptHookConfig,
        input_json: &str,
        cancelled: impl Future<Output = ()>,
    ) -> HookRunRecord {
        let started = Instant::now();
        let event = outcome.event;
        let mut model = hook.model.clone();
        let executor = self.prompt_executor.get().map(Arc::as_ref);
        let _lifecycle = executor.map(|executor| {
            executor.status(
                event,
                PromptHookStatus::Started(hook.status_message.as_deref()),
            );
            PromptLifecycle { executor, event }
        });
        let response = tokio::select! {
            biased;
            () = cancelled => Err(PromptHookError::Request("cancelled".to_owned())),
            result = tokio::time::timeout(hook.timeout, async {
                let executor = executor.ok_or_else(|| {
                    PromptHookError::Request("no prompt hook executor is configured".to_owned())
                })?;
                let (selected_model, request) = executor.execute(PromptHookRequest {
                    prompt: render_prompt(&hook.prompt, input_json),
                    model: hook.model.clone(),
                })?;
                model = Some(selected_model);
                let response = request.await?;
                model = Some(response.model);
                parse_response(&response.text)
            }) => result.unwrap_or_else(|_| Err(PromptHookError::Request(format!(
                "timed out after {}s", hook.timeout.as_secs_f32()
            )))),
        };

        let warnings_start = outcome.warnings.len();
        let result = match response {
            Ok((true, _)) => {
                if event == HookEvent::PermissionRequest {
                    self.apply_handler_decision(
                        outcome,
                        state,
                        source,
                        HookDecision::Allow,
                        None,
                        false,
                    );
                }
                HookAuditOutcome::Success
            }
            Ok((false, reason)) if event.blocks_on_exit_two() => {
                self.apply_handler_decision(
                    outcome,
                    state,
                    source,
                    HookDecision::Deny,
                    reason,
                    hook.failure_blocks(),
                );
                HookAuditOutcome::Blocked
            }
            Ok((false, reason)) if event.feedback_on_exit_two() => {
                outcome.model_feedback.push(
                    reason.unwrap_or_else(|| "Prompt hook condition was not met".to_string()),
                );
                HookAuditOutcome::Warning
            }
            Ok((false, reason)) => {
                let reason = reason.as_deref().unwrap_or("condition was not met");
                outcome.warnings.push(format!(
                    "{source} prompt hook condition was not met for {event}: {reason}"
                ));
                HookAuditOutcome::Warning
            }
            Err(error) => {
                if let PromptHookError::Provider { model: actual, .. } = &error {
                    model = Some(actual.clone());
                }
                outcome
                    .warnings
                    .push(format!("{source} prompt hook: {error}"));
                if hook.failure_blocks() {
                    self.deny_hook_failure(outcome, warnings_start);
                }
                HookAuditOutcome::Warning
            }
        };
        let mut record = HookRunRecord {
            event,
            source,
            handler: HookHandlerKind::Prompt(model),
            summary: hook.prompt.clone(),
            outcome: result,
            exit_code: None,
            http_status: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            duration: started.elapsed(),
            asynchronous: false,
            status_message: hook.status_message.clone(),
            warnings: Vec::new(),
        };
        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }
}

struct PromptLifecycle<'a> {
    executor: &'a dyn PromptHookExecutor,
    event: HookEvent,
}

impl Drop for PromptLifecycle<'_> {
    fn drop(&mut self) {
        self.executor.status(self.event, PromptHookStatus::Finished);
    }
}
