//! Validate the session's model selection before and after cooperative takeover.

use std::sync::atomic::Ordering;
use std::time::Duration;

use kiana_ai::models::thinking::clamp_thinking_level;
use kiana_config::models::resolver::parse_thinking_level;
use kiana_config::settings::effective_default_thinking_level;
use kiana_session_core::session_manager::{ModelRef, SessionEntry, SessionManager};
use kiana_session_core::virtual_models::get_branch_selection;

use super::{AgentSession, AgentSessionError};
use crate::agent_session::{
    AgentSessionEvent, Core, Model, ModelMutationOptions, ModelThinkingLevel, lock,
};

#[derive(Clone, PartialEq)]
pub(super) struct TakeoverSelection {
    reference: Option<ModelRef>,
    model: Option<Model>,
    thinking: ModelThinkingLevel,
}

impl Core {
    pub(in crate::agent_session) fn discard_skill_overrides_for_takeover(&self) {
        self.skill_state().overrides = Default::default();
    }

    pub(in crate::agent_session) fn skill_sync_allowed(&self) -> bool {
        !self.with_session(SessionManager::is_read_only)
    }

    fn takeover_selection(
        &self,
        manager: &SessionManager,
    ) -> Result<TakeoverSelection, AgentSessionError> {
        let branch = manager.get_branch(None);
        let reference = get_branch_selection(&branch, &|provider, id| {
            self.model_runtime.get_model(provider, id)
        });
        let Some(reference_value) = reference.as_ref() else {
            return Ok(TakeoverSelection {
                reference,
                model: None,
                thinking: self.agent.thinking_level(),
            });
        };
        let model = self
            .model_runtime
            .get_model(&reference_value.provider, &reference_value.model_id)
            .ok_or_else(|| {
                AgentSessionError::other("接手模型不可用或尚未配置认证；请先配置该模型，再重试。")
            })?;
        let has_thinking = branch
            .iter()
            .any(|entry| matches!(entry, SessionEntry::ThinkingLevelChange(_)));
        let requested = if has_thinking {
            parse_thinking_level(&manager.build_session_context().thinking_level)
                .unwrap_or(ModelThinkingLevel::Off)
        } else {
            self.settings_manager
                .get_model_thinking_level(&model.provider, &model.id)
                .unwrap_or_else(|| {
                    effective_default_thinking_level(
                        &self.settings_manager.get_settings(),
                        Some(&model),
                    )
                    .0
                })
        };
        let thinking = clamp_thinking_level(&model, requested);
        Ok(TakeoverSelection {
            reference,
            model: Some(model),
            thinking,
        })
    }

    /// Snapshot a follower selection without blocking its executor behind a
    /// concurrent takeover or context-changing operation.
    fn try_takeover_preflight(&self) -> Result<Option<TakeoverSelection>, AgentSessionError> {
        let activity = match self.follower.activity.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(AgentSessionError::other(
                    "接手模型检查需要等待当前操作结束。",
                ));
            }
        };
        if *activity != 0
            || self.is_streaming_active()
            || self.agent.is_streaming()
            || self.is_compacting()
            || self.is_emitting_agent_settled.load(Ordering::SeqCst)
        {
            return Err(AgentSessionError::other(
                "接手模型检查需要等待当前操作结束。",
            ));
        }
        let selection = self.with_session_mut(|manager| {
            if !manager.is_read_only() {
                return Ok(None);
            }
            manager
                .adopt_external_entries()
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.takeover_selection(manager).map(Some)
        });
        if selection.as_ref().is_ok_and(Option::is_some) {
            self.refresh_finalized_context();
        }
        selection
    }

    fn validate_takeover_override(
        &self,
        selection: &TakeoverSelection,
    ) -> Result<(), AgentSessionError> {
        if (self.follower.startup_model_explicit.load(Ordering::SeqCst)
            || self.follower.model_explicit.load(Ordering::SeqCst))
            && let Some(target) = selection.model.as_ref()
            && !super::super::helpers::models_equal(self.selected_model().as_ref(), Some(target))
        {
            return Err(AgentSessionError::other(
                "接手模型与本窗口显式选择不同；请重新打开并确认模型后重试。",
            ));
        }
        if (self
            .follower
            .startup_thinking_explicit
            .load(Ordering::SeqCst)
            || self.follower.thinking_explicit.load(Ordering::SeqCst))
            && selection.model.is_some()
            && self.agent.thinking_level() != selection.thinking
        {
            return Err(AgentSessionError::other(
                "接手模型的会话思考强度与本窗口显式选择不同；请确认后重试。",
            ));
        }
        Ok(())
    }
}

pub(super) struct PendingTakeover(pub(super) std::sync::Arc<Core>);

impl Drop for PendingTakeover {
    fn drop(&mut self) {
        self.0
            .follower
            .takeover_pending
            .store(false, Ordering::SeqCst);
    }
}

/// Cancellation cannot revoke a handoff already committed by another thread.
/// Tell subscribers immediately and again after the worker has settled.
struct TakeoverCancelNotice {
    cancel: tokio_util::sync::CancellationToken,
    core: std::sync::Weak<Core>,
    completed: bool,
    started: bool,
}

fn emit_takeover_uncertain(core: &Core, message: &str) {
    core.emit(AgentSessionEvent::HookNotification {
        message: message.into(),
        level: "warning".into(),
        hook_event: "takeover".into(),
    });
}

impl Drop for TakeoverCancelNotice {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.cancel.cancel();
        if self.started
            && let Some(core) = self.core.upgrade()
        {
            emit_takeover_uncertain(
                &core,
                "接手已取消，但交接结果可能仍在变化；请检查当前窗口写权和模型。",
            );
        }
    }
}

fn takeover_handoff_error(
    error: kiana_session_core::session_manager::SessionManagerError,
) -> AgentSessionError {
    let detail = error.to_string();
    if detail.contains("writer rejected") {
        AgentSessionError::other(
            "接手模型或会话在等待期间发生变化，或原写权被共享；原窗口未因本次请求释放写权，请检查后重试。",
        )
    } else if detail.contains("uncertain") || detail.contains("ownership may have changed") {
        AgentSessionError::other("接手结果不确定，原窗口可能已释放写权；请检查两个窗口后重试。")
    } else {
        AgentSessionError::other(detail)
    }
}

fn takeover_after_release_error(error: impl std::fmt::Display) -> AgentSessionError {
    AgentSessionError::other(format!(
        "接手结果不确定：{error}；原窗口可能已释放写权，请检查两个窗口。"
    ))
}

impl AgentSession {
    /// Authenticate the current selection before asking the writer to release its lease.
    /// `timeout` bounds the lease wait; authentication uses the normal prompt policy.
    pub async fn upgrade_to_writer_checked(
        &self,
        timeout: Duration,
    ) -> Result<(), AgentSessionError> {
        if self
            .core
            .follower
            .takeover_pending
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AgentSessionError::other(
                "接手模型检查需要等待当前操作结束。",
            ));
        }
        let _pending = PendingTakeover(self.core.clone());
        let Some(selection) = self.core.try_takeover_preflight()? else {
            return Ok(());
        };
        self.core.validate_takeover_override(&selection)?;
        let cancel = tokio_util::sync::CancellationToken::new();
        let auth_signal = kiana_ai::utils::abort::AbortScope::from(cancel.clone());
        let mut notice = TakeoverCancelNotice {
            cancel: cancel.clone(),
            core: std::sync::Arc::downgrade(&self.core),
            completed: false,
            started: false,
        };
        if let Some(model) = selection.model.as_ref() {
            let check = self
                .core
                .model_runtime
                .check_auth(
                    &model.provider,
                    kiana_ai::auth::types::AuthOperationOptions {
                        signal: Some(auth_signal.clone()),
                    },
                )
                .await
                .map_err(|error| AgentSessionError::other(error.message))?;
            if check.is_none() {
                return Err(AgentSessionError::other(
                    "接手模型不可用或尚未配置认证；请先配置该模型，再重试。",
                ));
            }
        }
        let plan = self.plan_checked_takeover(&selection)?;
        notice.started = true;
        let core = self.core.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let result = plan.wait(timeout, Some(&cancel));
            if cancel.is_cancelled() {
                emit_takeover_uncertain(
                    &core,
                    "取消后的交接等待已结束；请检查当前窗口写权和模型。",
                );
            }
            result
        })
        .await
        .map_err(|error| {
            AgentSessionError::other(format!(
                "接手结果不确定，交接任务异常：{error}；请检查两个窗口。"
            ))
        })?;
        let prepared = match outcome {
            Ok(prepared) => prepared,
            Err(error) => {
                notice.completed = true;
                return Err(takeover_handoff_error(error));
            }
        };
        if let Some(model) = selection.model.as_ref() {
            match self
                .core
                .model_runtime
                .check_auth(
                    &model.provider,
                    kiana_ai::auth::types::AuthOperationOptions {
                        signal: Some(auth_signal.clone()),
                    },
                )
                .await
            {
                Ok(Some(_)) => {}
                Ok(None) => {
                    notice.completed = true;
                    return Err(AgentSessionError::other(
                        "接手结果不确定：交接后模型认证不可用，原窗口可能已释放写权；请检查两个窗口。",
                    ));
                }
                Err(error) => {
                    notice.completed = true;
                    return Err(AgentSessionError::other(format!(
                        "接手结果不确定：交接后模型认证检查失败（{}），原窗口可能已释放写权；请检查两个窗口。",
                        error.message
                    )));
                }
            }
        }
        // No await from here through committing the session/model: cancellation
        // drops `prepared` before this point or happens after the commit.
        notice.completed = true;
        self.commit_checked_takeover(prepared, selection)
    }

    fn plan_checked_takeover(
        &self,
        selection: &TakeoverSelection,
    ) -> Result<kiana_session_core::session_manager::BoundTakeoverPlan, AgentSessionError> {
        let activity = self
            .core
            .follower
            .activity
            .try_lock()
            .map_err(|_| AgentSessionError::other("接手模型检查需要等待当前操作结束。"))?;
        if *activity != 0 {
            return Err(AgentSessionError::other(
                "接手模型检查需要等待当前操作结束。",
            ));
        }
        self.core.with_session_mut(|manager| {
            if !manager.is_read_only() {
                return Err(AgentSessionError::other("接手状态已变化，请重试。"));
            }
            manager
                .adopt_external_entries()
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            if self.core.takeover_selection(manager)? != *selection {
                return Err(AgentSessionError::other(
                    "接手模型在认证期间发生变化；请重试。",
                ));
            }
            self.core.validate_takeover_override(selection)?;
            manager
                .plan_bound_takeover()
                .map_err(|error| AgentSessionError::other(error.to_string()))
        })
    }

    fn commit_checked_takeover(
        &self,
        prepared: kiana_session_core::session_manager::PreparedBoundTakeover,
        selection: TakeoverSelection,
    ) -> Result<(), AgentSessionError> {
        let activity = self.core.follower.activity.try_lock().map_err(|_| {
            AgentSessionError::other("接手结果不确定，当前窗口正在执行其他操作；请检查两个窗口。")
        })?;
        if *activity != 0 {
            return Err(AgentSessionError::other(
                "接手结果不确定，当前窗口正在执行其他操作；请检查两个窗口。",
            ));
        }
        self.core
            .with_session_mut(|manager| {
                if self.core.takeover_selection(manager)? != selection {
                    return Err(AgentSessionError::other(
                        "接手结果不确定，会话选择已变化；请检查两个窗口。",
                    ));
                }
                self.core.validate_takeover_override(&selection)?;
                manager
                    .commit_bound_takeover(prepared)
                    .map_err(|error| AgentSessionError::other(error.to_string()))
            })
            .map_err(takeover_after_release_error)?;
        if let Some(model) = selection.model {
            self.core.discard_skill_overrides_for_takeover();
            self.core.agent.set_model(model);
            self.core.agent.set_thinking_level(selection.thinking);
            self.core.follower.pending_tools.store(1, Ordering::SeqCst);
        }
        self.core.refresh_finalized_context();
        self.core
            .with_session_mut(|manager| manager.acknowledge_takeover());
        Ok(())
    }

    pub(super) fn upgrade_with_model_check(
        &self,
        timeout: Duration,
        authenticated: Option<&TakeoverSelection>,
    ) -> Result<(), AgentSessionError> {
        // The same gate protects refresh and context changes. Keep it held until the
        // model, tool definitions and transcript are all ready for a new prompt.
        let activity = lock(&self.core.follower.activity);
        if *activity != 0
            || self.core.is_streaming_active()
            || self.core.agent.is_streaming()
            || self.core.is_compacting()
            || self.core.is_emitting_agent_settled.load(Ordering::SeqCst)
        {
            return Err(AgentSessionError::other(
                "接手模型检查需要等待当前操作结束。",
            ));
        }
        if !self.core.with_session(SessionManager::is_read_only) {
            return Ok(());
        }
        let preflight = self.core.with_session_mut(|manager| {
            manager
                .adopt_external_entries()
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.core.takeover_selection(manager)
        });
        self.core.refresh_finalized_context();
        let preflight = preflight?;
        self.core.validate_takeover_override(&preflight)?;
        if let Some(model) = preflight.model.as_ref()
            && !self.core.model_runtime.has_configured_auth(&model.provider)
            && authenticated != Some(&preflight)
        {
            return Err(AgentSessionError::other(
                "接手模型的认证尚未确认；请使用异步接手重试。",
            ));
        }
        if authenticated.is_some_and(|checked| checked != &preflight) {
            return Err(AgentSessionError::other(
                "接手模型在认证期间发生变化；请重试。",
            ));
        }

        let selection = self.core.with_session_mut(|manager| {
            if self.core.takeover_selection(manager)? != preflight {
                return Err(AgentSessionError::other("接手模型在请求前发生变化；请重试。"));
            }
            let plan = manager.plan_bound_takeover().map_err(takeover_handoff_error)?;
            let prepared = plan.wait(timeout, None).map_err(takeover_handoff_error)?;
            if self.core.takeover_selection(manager).map_err(takeover_after_release_error)? != preflight {
                return Err(AgentSessionError::other("接手结果不确定：交接后模型目录或选择已变化；请检查两个窗口。"));
            }
            if let Some(model) = preflight.model.as_ref()
                && !self.core.model_runtime.has_configured_auth(&model.provider)
            {
                return Err(AgentSessionError::other("接手结果不确定：交接后认证快照未确认，原窗口可能已释放写权；请使用异步接手并检查两个窗口。"));
            }
            manager.commit_bound_takeover(prepared).map_err(takeover_after_release_error)?;
            let checked = self.core.takeover_selection(manager);
            match checked {
                Ok(selection) if selection == preflight => Ok(selection),
                _ => {
                    manager.release_writer_lease();
                    Err(AgentSessionError::other(
                        "接手模型或思考强度在等待期间发生变化；原窗口可能已释放写权，请检查后重试。",
                    ))
                }
            }
        });
        let selection = match selection {
            Ok(selection) => selection,
            Err(error) => {
                self.core.refresh_finalized_context();
                return Err(error);
            }
        };
        if let Some(model) = selection.model {
            // The old skill baseline belongs to the previous local selection.
            // Discard it before adopting the writer's selection so a later skill
            // reset cannot restore a stale model. Active skills resync on a run.
            self.core.discard_skill_overrides_for_takeover();
            self.core.agent.set_model(model);
            self.core.agent.set_thinking_level(selection.thinking);
            self.core.follower.pending_tools.store(1, Ordering::SeqCst);
        }
        self.core.refresh_finalized_context();
        self.core
            .with_session_mut(|manager| manager.acknowledge_takeover());
        Ok(())
    }
}

/// Reset to pending if the caller is cancelled or the session thread stops.
struct ToolRefreshGuard<'a>(&'a std::sync::atomic::AtomicU8);

impl Drop for ToolRefreshGuard<'_> {
    fn drop(&mut self) {
        let _result = self
            .0
            .compare_exchange(2, 1, Ordering::SeqCst, Ordering::SeqCst);
    }
}

impl Core {
    pub(in crate::agent_session) async fn prepare_takeover_tools(
        &self,
    ) -> Result<(), AgentSessionError> {
        match self
            .follower
            .pending_tools
            .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => {}
            Err(0) => return Ok(()),
            Err(_) => {
                return Err(AgentSessionError::other(
                    "接手模型的工具正在同步，请稍后重试。",
                ));
            }
        }
        let _guard = ToolRefreshGuard(&self.follower.pending_tools);
        let core = lock(&self.self_ref)
            .upgrade()
            .ok_or_else(|| AgentSessionError::other("接手模型的会话已关闭。"))?;
        self.follower
            .bridge
            .dispatch(None, move || async move {
                core.rebuild_builtin_tool_definitions();
            })
            .await
            .map_err(|error| {
                AgentSessionError::other(format!("接手模型的工具同步失败：{error}"))
            })?;
        self.follower.pending_tools.store(0, Ordering::SeqCst);
        Ok(())
    }
}

impl Core {
    pub(in crate::agent_session) fn set_thinking_level_explicit(
        &self,
        level: ModelThinkingLevel,
        options: super::super::ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        let _activity = self.follower_activity();
        let before = self.agent.thinking_level();
        let result = self.set_thinking_level_impl(level, options);
        if result.is_ok() || self.agent.thinking_level() != before {
            self.mark_thinking_override();
        }
        result
    }
}

impl Core {
    /// `setModel(model, options)`。
    pub(in crate::agent_session) async fn set_model_impl(
        &self,
        model: Model,
        explicit_thinking: Option<ModelThinkingLevel>,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        let _activity = self.follower_activity();
        let before = self.current_model();
        let result = self
            .update_model(model, explicit_thinking, options, false)
            .await;
        if result.is_ok() || self.current_model() != before {
            self.mark_model_override();
            if explicit_thinking.is_some() {
                self.mark_thinking_override();
            }
        }
        result.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU8;

    #[test]
    fn cancelled_tool_refresh_is_retryable_but_completed_refresh_stays_complete() {
        let state = AtomicU8::new(2);
        drop(ToolRefreshGuard(&state));
        assert_eq!(state.load(Ordering::SeqCst), 1);

        state.store(2, Ordering::SeqCst);
        let guard = ToolRefreshGuard(&state);
        state.store(0, Ordering::SeqCst);
        drop(guard);
        assert_eq!(state.load(Ordering::SeqCst), 0);
    }
}
