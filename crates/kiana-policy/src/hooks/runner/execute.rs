//! 校验事件输入并依次执行匹配的钩子，保留钩子之间的输入改写。

mod synchronous;

use std::future::{Future, pending};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use crate::path_glob::GlobRoots;
use serde_json::Value;

use crate::hooks::audit::HookAuditOutcome;
use crate::hooks::command::CommandContext;
use crate::hooks::config::{CommandHookConfig, HookHandlerConfig};
use crate::hooks::error::HookError;
use crate::hooks::event::{HookDecision, HookEvent};
use crate::hooks::input::{HookInput, POLICY_SETTINGS_SOURCE};
use crate::hooks::matcher::HookMatcher;

use super::once::{OncePermit, OnceReservation};
use super::{HookOutcome, HookRunRecord, HookRunner, HookTurnState, RegisteredHook};

struct HookInputs {
    current: Option<Value>,
    updated: Option<Value>,
}

impl HookRunner {
    /// 用新回合状态执行一个事件。
    pub async fn run_event(&self, input: &HookInput) -> Result<HookOutcome, HookError> {
        let mut state = HookTurnState::new();
        self.run_event_with_state(input, &mut state).await
    }

    /// 用调用方提供的回合状态执行一个事件。
    pub async fn run_event_with_state(
        &self,
        input: &HookInput,
        state: &mut HookTurnState,
    ) -> Result<HookOutcome, HookError> {
        self.run_event_with_async_completion(input, state, pending, |_, _| {})
            .await
    }

    /// 后台完成时回投运行记录。只有 `asyncRewake` 在支持阻断的事件上退出 2 时，
    /// 才附带唤醒键（工具调用 ID、hook 标识）。
    pub async fn run_event_with_async_completion<F>(
        &self,
        input: &HookInput,
        state: &mut HookTurnState,
        cancelled: impl Fn() -> F + Send + Sync,
        completed: impl Fn(HookRunRecord, Option<(Option<String>, u64)>) + Clone + Send + Sync + 'static,
    ) -> Result<HookOutcome, HookError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.validate_input(input)?;
        if state.depth > self.config.max_depth {
            return Err(HookError::RecursionLimit {
                depth: state.depth,
                limit: self.config.max_depth,
            });
        }
        let mut outcome = HookOutcome::new(input.hook_event_name);
        let mut inputs = HookInputs {
            current: input.tool_input.clone(),
            updated: None,
        };
        let home = ["HOME", "USERPROFILE"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|path| path.is_absolute());
        let roots = GlobRoots {
            workspace_root: Some(self.config.project_root.as_path()),
            home: home.as_deref(),
        };

        for (index, hook) in self.registry.matching_hooks(input) {
            if let Some(condition) = hook.handler.if_condition()
                && !input.tool_name.as_deref().is_some_and(|tool_name| {
                    condition.matches_with_roots(
                        tool_name,
                        inputs.current.as_ref().unwrap_or(&Value::Null),
                        &roots,
                    )
                })
            {
                continue;
            }
            let blocking = hook.handler.failure_blocks();
            let once = if hook.handler.once() {
                match self.reserve_once(index, blocking, cancelled()).await {
                    Ok(Some(permit)) => Some(permit),
                    Ok(None) => continue,
                    Err(()) => {
                        self.apply_hook_failure(
                            &mut outcome,
                            hook.source,
                            "cancelled while waiting for a required once hook".to_owned(),
                        );
                        break;
                    }
                }
            } else {
                None
            };

            let mut hook_input = input.clone();
            hook_input.cwd = self.config.project_root.to_string_lossy().into_owned();
            hook_input.tool_input = inputs.current.clone();
            let input_json = hook_input.to_json_string();

            if let HookHandlerConfig::Command(command) = &hook.handler
                && (command.is_async || command.async_rewake)
                && !blocking
            {
                let rewake = command
                    .async_rewake
                    .then(|| rewake_key(input, hook, command));
                let completed = completed.clone();
                let record = self.start_async_command(
                    &mut outcome,
                    self.command_context(hook, state.depth),
                    command,
                    input_json,
                    once,
                    cancelled(),
                    move |record| {
                        let key = (record.exit_code == Some(2)
                            && record.outcome == HookAuditOutcome::Blocked)
                            .then_some(rewake)
                            .flatten();
                        completed(record, key);
                    },
                );
                outcome.runs.push(record);
                continue;
            }

            let (record, cancelled) = self
                .run_sync_hook(
                    &mut outcome,
                    state,
                    hook,
                    &input_json,
                    &mut inputs,
                    cancelled(),
                )
                .await;
            if let Some(record) = record {
                if let Some(once) = once {
                    once.finish(record.outcome);
                }
                outcome.runs.push(record);
            }
            if cancelled {
                break;
            }
        }

        outcome.updated_input = inputs.updated;
        self.downgrade_policy_config_change(input, &mut outcome);
        Ok(outcome)
    }

    async fn reserve_once(
        &self,
        index: usize,
        blocking: bool,
        cancelled: impl Future<Output = ()>,
    ) -> Result<Option<OncePermit>, ()> {
        tokio::pin!(cancelled);
        loop {
            match self.once_hooks.reserve(index) {
                OnceReservation::Acquired(permit) => return Ok(Some(permit)),
                OnceReservation::Consumed => return Ok(None),
                OnceReservation::Busy(mut completed) if blocking => {
                    tokio::select! {
                        biased;
                        () = &mut cancelled => return Err(()),
                        _ = completed.changed() => {},
                    }
                }
                OnceReservation::Busy(_) => return Ok(None),
            }
        }
    }

    fn command_context(&self, hook: &RegisteredHook, depth: u32) -> CommandContext {
        CommandContext {
            project_root: self.config.project_root.clone(),
            env_allowlist: self.config.env_allowlist.clone(),
            depth,
            event: hook.event,
            source: hook.source,
        }
    }

    fn downgrade_policy_config_change(&self, input: &HookInput, outcome: &mut HookOutcome) {
        if outcome.event == HookEvent::ConfigChange
            && input.source.as_deref() == Some(POLICY_SETTINGS_SOURCE)
            && outcome.decision != HookDecision::Passthrough
            && !outcome.enforced_denial
        {
            outcome.decision = HookDecision::Passthrough;
            outcome.reason = None;
            outcome.warnings.push(
                "policy settings hooks cannot block config changes; decision downgraded to passthrough"
                    .to_string(),
            );
        }
    }

    fn validate_input(&self, input: &HookInput) -> Result<(), HookError> {
        if input.hook_event_name.requires_tool_name()
            && input
                .tool_name
                .as_deref()
                .is_none_or(|name| name.trim().is_empty())
        {
            return Err(HookError::InvalidInput(format!(
                "{} requires a non-empty tool_name",
                input.hook_event_name
            )));
        }
        Ok(())
    }
}

fn rewake_key(
    input: &HookInput,
    hook: &RegisteredHook,
    command: &CommandHookConfig,
) -> (Option<String>, u64) {
    let mut identity = DefaultHasher::new();
    hook.source.hash(&mut identity);
    hook.matcher
        .as_ref()
        .map(HookMatcher::pattern)
        .hash(&mut identity);
    command.command.hash(&mut identity);
    command
        .if_condition
        .as_ref()
        .map(|condition| (condition.tool_name(), condition.content()))
        .hash(&mut identity);
    (input.tool_use_id.clone(), identity.finish())
}
