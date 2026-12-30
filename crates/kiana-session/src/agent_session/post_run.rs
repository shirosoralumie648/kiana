//! 协调会话运行后的重试、压缩、队列检查与 settle 边界。
//! 会话运行循环使用这些方法判断是否继续。

use kiana_ai::fallback_models::{
    FallbackChain, FallbackSwitch, MAX_OVERLOADED_ATTEMPTS, count_overloads,
};
use kiana_ai::provider_failure::diagnose;
use kiana_ai::types::ModelInputModality;
use kiana_ai::utils::provider_retry::RateLimitRetry;
use kiana_config::models::resolver::find_exact_model_reference_match;

use super::helpers::message_contains_image;
use super::*;

#[derive(Default)]
pub(super) struct FallbackTurn {
    pub(super) sequence: Option<u64>,
    pub(super) model: Option<Model>,
    pub(super) overloads: u32,
    pub(super) report_strip: bool,
    pub(super) chain: Option<FallbackChain>,
}

/// 延迟落盘的失败 assistant 尝试，重试/切换时丢弃，最终失败或 run 结束时冲刷。
pub(super) struct PendingFailedAssistant {
    pub(super) original_key: String,
    pub(super) message: AgentMessage,
}

// The extra request has already consumed its allowance. Never retry it as a fresh
// user turn, switch models, or resend tools after a failed continuation.
fn is_text_continuation(message: &AssistantMessage) -> bool {
    message.diagnostics.as_ref().is_some_and(|entries| {
        entries
            .iter()
            .any(|item| item.kind == kiana_agent_core::agent_loop::TEXT_CONTINUATION)
    })
}

impl Core {
    /// 把延迟的失败 assistant 写入会话文件并登记消息键；失败时记录持久化错误。
    pub(super) fn flush_pending_failed_assistant(&self) -> bool {
        let Some(pending) = lock(&self.pending_failed_assistant).take() else {
            return true;
        };
        match self.with_session_mut(|manager| manager.append_message(pending.message.clone())) {
            Ok(entry_id) => {
                self.note_message_persisted(Some(&entry_id), &pending.message);
                let mut ids = lock(&self.entry_ids_by_message);
                ids.insert(pending.original_key, entry_id.clone());
                ids.insert(message_key(&pending.message), entry_id);
                true
            }
            Err(error) => {
                self.record_persistence_error(&error);
                self.agent.abort();
                false
            }
        }
    }

    /// 丢弃当前失败的 assistant 尝试：延迟未落盘时直接移除并清掉半截流；
    /// 已落盘（例如扩展 turn_end 边界先冲刷过）时退回上下文省略。
    pub(super) fn discard_failed_attempt(
        &self,
        message: &AssistantMessage,
    ) -> Result<bool, AgentSessionError> {
        if lock(&self.pending_failed_assistant).take().is_some() {
            self.clear_stream_partial();
            self.refresh_finalized_context();
            return Ok(true);
        }
        self.omit_recovery_attempt(message)?;
        Ok(false)
    }

    async fn apply_fallback_model(
        &self,
        message: &AssistantMessage,
        after_retry: bool,
    ) -> Result<bool, AgentSessionError> {
        if self.account_bound {
            return Ok(false);
        }
        if message.stop_reason != StopReason::Error {
            lock(&self.fallback_turn).overloads = 0;
            return Ok(false);
        }
        let error = message.error_message.as_deref().unwrap_or_default();
        let diagnosis = diagnose(error);
        let Some(trigger) = diagnosis.fallback_trigger else {
            return Ok(false);
        };
        let allowed_now = diagnosis.switches_immediately() || trigger == "overloaded";
        if !after_retry && !allowed_now {
            return Ok(false);
        }
        if after_retry && !matches!(trigger, "service_error" | "network_error") {
            return Ok(false);
        }
        {
            let mut turn = lock(&self.fallback_turn);
            turn.overloads = count_overloads(turn.overloads, message);
            if trigger == "overloaded" && turn.overloads < MAX_OVERLOADED_ATTEMPTS {
                return Ok(false);
            }
        }
        if self
            .settings_manager
            .get_fallback_disabled()
            .iter()
            .any(|disabled| disabled == trigger)
        {
            return Ok(false);
        }
        let mut chain = {
            let mut turn = lock(&self.fallback_turn);
            let Some(chain) = turn.chain.take() else {
                return Ok(false);
            };
            chain
        };
        chain.skip(&message.provider, &message.model);
        let models = self.model_runtime.get_models(None);
        let from = self.model_for_message(message).or_else(|| {
            self.model_runtime
                .get_model(&message.provider, &message.model)
        });
        let Some(from) = from else {
            lock(&self.fallback_turn).chain = Some(chain);
            return Ok(false);
        };
        let messages = self.scoped_request_projection().1.messages;
        let has_image = messages.iter().any(|message| match message {
            AgentMessage::Standard(message) => message_contains_image(message),
            AgentMessage::Custom(_) => false,
        });
        let estimated_tokens = estimate_messages_tokens(&messages);
        let Some(candidate) = self
            .pick_fallback_candidate(&mut chain, &models, has_image, estimated_tokens)
            .await
        else {
            lock(&self.fallback_turn).chain = Some(chain);
            return Ok(false);
        };
        lock(&self.fallback_turn).chain = Some(chain);

        // 只丢弃失败的尝试；已完成的工具调用与结果保留在上下文里，避免切换后重复执行。
        self.discard_failed_attempt(message)?;
        lock(&self.pending_tool_names).clear();
        let attempts = self.retry_attempt.load(Ordering::SeqCst) as u32 + 1;
        let switched = FallbackSwitch::for_reason(&from, &candidate, trigger, attempts);
        let fast_mode_warning = (lock(&self.fast_mode).is_effective_for(&from)
            && !fast_mode::model_supports_fast_mode(&candidate))
        .then(|| format!("快速模式已关闭：{} 不支持快速模式", candidate.name));
        {
            let mut turn = lock(&self.fallback_turn);
            turn.model = Some(candidate);
            turn.overloads = 0;
            turn.report_strip = true;
        }
        self.reset_retry_budget();
        self.telemetry
            .record_retry_event(&kiana_telemetry::error_class::RetryEvent {
                attempt: switched.attempts,
                reason: kiana_telemetry::error_class::classify_error(None, &switched.reason)
                    .to_string(),
                delay_ms: 0,
                model_switched: true,
            });
        self.emit(AgentSessionEvent::FallbackModelSwitched {
            from: switched.from,
            to: switched.to,
            reason: switched.reason,
            attempts: switched.attempts,
            warning: switched.warning.clone(),
        });
        self.emit_fallback_warning(switched.warning);
        if let Some(warning) = fast_mode_warning {
            self.emit_fast_mode_warning(warning);
        }
        Ok(true)
    }

    /// 依次挑选满足图片与上下文窗口要求的备用模型；取消或没有候选时返回 `None`。
    async fn pick_fallback_candidate(
        &self,
        chain: &mut FallbackChain,
        models: &[Model],
        has_image: bool,
        estimated_tokens: u64,
    ) -> Option<Model> {
        let signal = kiana_ai::utils::abort::AbortScope::new();
        *lock(&self.retry_abort) = Some(signal.token());
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            signal.token().cancel();
        }
        let candidate = loop {
            let candidate = chain
                .next(
                    &self.model_runtime,
                    |reference| {
                        find_exact_model_reference_match(reference, models)
                            .filter(|model| !is_virtual_model(model))
                    },
                    &signal,
                    |warning| self.emit_fallback_warning(warning),
                )
                .await;
            if signal.is_aborted() {
                break None;
            }
            let Some(candidate) = candidate else {
                break None;
            };
            if has_image && !candidate.input.contains(&ModelInputModality::Image) {
                self.emit_fallback_warning(format!(
                    "跳过备用模型 {}/{}：不支持图片输入",
                    candidate.provider, candidate.id
                ));
                continue;
            }
            if candidate
                .context_window
                .is_some_and(|window| estimated_tokens > window)
            {
                self.emit_fallback_warning(format!(
                    "跳过备用模型 {}/{}：上下文窗口不够",
                    candidate.provider, candidate.id
                ));
                continue;
            }
            break Some(candidate);
        };
        *lock(&self.retry_abort) = None;
        if signal.is_aborted() {
            self.agent_run_abort_requested.store(true, Ordering::SeqCst);
            return None;
        }
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            return None;
        }
        candidate
    }

    fn emit_fallback_warning(&self, message: String) {
        self.emit(AgentSessionEvent::HookNotification {
            message,
            level: "warning".to_owned(),
            hook_event: "fallback_models".to_owned(),
        });
    }

    // -- 运行后处理 ---------------------------------------------------------

    pub(super) fn spawn_notification_hooks(&self, inputs: Vec<HookInput>) {
        let runtime = Arc::clone(&self.hook_runtime);
        let closed = self.config_watch_cancel.clone();
        spawn_local_dispatch(async move {
            for input in inputs {
                tokio::select! {
                    biased;
                    () = closed.cancelled() => break,
                    _ = runtime.run_event(&input) => {}
                }
            }
        });
    }

    pub(super) fn will_retry_after_agent_end(&self, messages: &[AgentMessage]) -> bool {
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            return false;
        }
        let settings = self.settings_manager.get_retry_settings();
        if !settings.enabled {
            return false;
        }
        let retry_attempt = self.retry_attempt.load(Ordering::SeqCst);
        let content_retry_attempt = self.content_retry_attempt.load(Ordering::SeqCst);
        for message in messages.iter().rev() {
            if let Some(assistant) = as_assistant(message) {
                if assistant.is_model_refusal() || is_text_continuation(assistant) {
                    return false;
                }
                if kiana_core::content_retry::classify_empty_reply(assistant).is_some() {
                    return content_retry_attempt
                        < kiana_core::content_retry::MAX_CONTENT_RETRY_ATTEMPTS;
                }
                return (retry_attempt as f64) < settings.max_retries
                    && self.can_retry_in_session(assistant);
            }
        }
        false
    }

    pub(super) fn should_stop_post_run(&self) -> bool {
        let persistence_failed = lock(&self.persistence_error).is_some();
        if persistence_failed || self.finish_model_refusal() {
            return true;
        }
        let mut last = lock(&self.last_assistant_message);
        last.take_if(|message| {
            is_text_continuation(message)
                && (message.stop_reason != StopReason::Stop
                    || kiana_core::content_retry::classify_empty_reply(message).is_some())
        })
        .is_some()
    }

    /// An explicit refusal ends this run before any recovery or settle hook can continue it.
    fn finish_model_refusal(&self) -> bool {
        let message = {
            let mut last = lock(&self.last_assistant_message);
            if !last
                .as_ref()
                .is_some_and(AssistantMessage::is_model_refusal)
            {
                return false;
            }
            last.take()
        };
        let attempt = self
            .reset_retry_budget()
            .max(self.content_retry_attempt.swap(0, Ordering::SeqCst));
        lock(&self.pending_content_retry_reminder).take();
        if attempt > 0 {
            let error = message
                .and_then(|message| message.error_message)
                .unwrap_or_else(|| "模型明确拒答".into());
            self.emit(AgentSessionEvent::AutoRetryEnd {
                success: false,
                attempt,
                final_error: Some(error),
            });
        }
        true
    }

    pub(super) fn can_retry_in_session(&self, message: &AssistantMessage) -> bool {
        self.is_retryable_error(message) && self.blocked_rate_limit(message).is_none()
    }

    pub(super) fn blocked_rate_limit(&self, message: &AssistantMessage) -> Option<RateLimitRetry> {
        let hint = RateLimitRetry::from_message(message)?;
        let wait = hint.remaining_ms();
        let settings = self.settings_manager.get_retry_settings();
        let exceeds_session_cap = settings.enabled && wait as f64 > settings.max_agent_delay_ms;
        let exceeds_wall_clock = self.agent.budget().is_some_and(|budget| {
            kiana_agent_core::budget::with_budget(&budget, |controller| {
                controller
                    .remaining_wall_clock()
                    .is_some_and(|remaining| std::time::Duration::from_millis(wait) >= remaining)
            })
        });
        (hint.blocked() || exceeds_session_cap || exceeds_wall_clock).then_some(hint)
    }

    /// run 后处理：取走 `last_assistant_message`，按 abort → 可重试（`prepare_retry`，
    /// 退避可被取消）→ 报告 `AutoRetryEnd` 失败 → 压缩检查 → 是否还有排队消息的顺序
    /// 决定返回值；`true` 表示 `start_run` 的循环应该 `continue_()` 推进下一轮。
    pub(super) async fn handle_post_agent_run(&self) -> Result<bool, AgentSessionError> {
        let message = lock(&self.last_assistant_message).take();
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        let Some(message) = message else {
            return Ok(self.agent.has_queued_messages());
        };
        if is_text_continuation(&message) {
            // Subsequent input runs its own context preflight. Do not start another
            // request (including a paid compaction) just to settle the suffix.
            return Ok(self.agent.has_queued_messages());
        }
        // Explicit quota failures retain the existing switch to a different fallback model.
        let blocked_retry = self.blocked_rate_limit(&message);
        if let Some(hint) = blocked_retry.filter(|_| self.is_retryable_error(&message)) {
            let error = message
                .error_message
                .clone()
                .unwrap_or_else(|| hint.retry_message());
            let attempt = self.reset_retry_budget();
            if attempt > 0 {
                self.emit(AgentSessionEvent::AutoRetryEnd {
                    success: false,
                    attempt,
                    final_error: Some(error.clone()),
                });
            }
            return Err(AgentSessionError::other(error));
        }
        if blocked_retry.is_none()
            && let Some(retry) = self.retry_fast_mode_error(&message).await?
        {
            return Ok(retry);
        }
        // 余额、额度、模型下线、连不上，以及连续三次过载：立即切换备用模型。
        if self.apply_fallback_model(&message, false).await? {
            return Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst));
        }
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        if self.is_retryable_error(&message) && self.prepare_retry(&message).await? {
            if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                self.finish_cancelled_retry();
            }
            *lock(&self.failed_response) = Some(message);
            return Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst));
        }
        // 服务持续出错或断线：先按重试设置重试，耗尽或被关闭后再切换备用模型。
        if self.apply_fallback_model(&message, true).await? {
            return Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst));
        }
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        if let Some(kind) = kiana_core::content_retry::classify_empty_reply(&message) {
            if self.prepare_content_retry(&message, kind).await? {
                if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                    self.finish_cancelled_retry();
                }
                return Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst));
            }
            // 重试耗尽或重试被关闭：清掉内容重试状态；有过重试时报告最终失败。
            let content_attempt = self.content_retry_attempt.swap(0, Ordering::SeqCst);
            lock(&self.pending_content_retry_reminder).take();
            if content_attempt > 0 {
                self.emit(AgentSessionEvent::AutoRetryEnd {
                    success: false,
                    attempt: content_attempt,
                    final_error: Some(kiana_core::content_retry::no_answer_failure_message(
                        content_attempt,
                    )),
                });
            }
            return Ok(false);
        }
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        let retry_attempt = self.retry_attempt.load(Ordering::SeqCst);
        if message.stop_reason == StopReason::Error && retry_attempt > 0 {
            self.emit(AgentSessionEvent::AutoRetryEnd {
                success: false,
                attempt: retry_attempt,
                final_error: message.error_message.clone(),
            });
            self.retry_attempt.store(0, Ordering::SeqCst);
        }
        if self.check_compaction(&message, true).await? {
            return Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst));
        }
        Ok(!self.agent_run_abort_requested.load(Ordering::SeqCst)
            && self.agent.has_queued_messages())
    }

    /// `agent_before_settle` 边界派发。返回是否继续下一轮（扩展 `continue` 或 agent 有
    /// 排队消息，且最终 context 判定 `can_continue`）。扩展请求 continue 但 context
    /// 不可续时发 `ExtensionError` 并返回 `false`。派发期间（`is_before_settle`）收到的
    /// abort 记入 `abort_during_before_settle`，等边界结束再让循环退出。
    pub(super) async fn run_before_settle_boundary(&self) -> bool {
        let should_continue = self.before_settle_decision().await;
        if !should_continue {
            // The decision above was the last read of the queue. A prompt
            // submitted while Notification runs belongs to a subsequent run.
            self.prompt_queue_handoff.close();
            let input = self.hook_input(HookEvent::Notification).with_notification(
                "idle_prompt",
                "The session is idle.",
                "Session idle",
            );
            let _ = self.run_hook_event(&input).await;
        }
        should_continue
    }

    async fn before_settle_decision(&self) -> bool {
        // Stop：hook deny 的语义是“不要结束回合”。达到每轮 deny 上限后 crate 会把
        // deny 降级为 ask；对 Stop 来说 ask 不能再续命，否则 hook 可以无限拖住回合。
        let stop_outcome = self.stop_hook().await;
        let mut stop_continue = false;
        if let Some(outcome) = &stop_outcome {
            if !outcome.continue_execution {
                // `continue: false`：不要继续回合，也不要再跑 before_settle 扩展。
                // 置 abort 标志让 `start_run_inner` 的循环在本次边界后退出；排队消息
                // 不会把 run 拖回下一轮。
                self.agent_run_abort_requested.store(true, Ordering::SeqCst);
                return false;
            }
            if outcome.is_denied() {
                stop_continue = true;
                let mut message = outcome
                    .blocking_error()
                    .unwrap_or("Continue working before stopping.")
                    .to_string();
                if let Some(context) = outcome.additional_context_xml() {
                    message.push_str("\n\n<hook-context>");
                    message.push_str(&context);
                    message.push_str("</hook-context>");
                }
                self.queue_message(PendingMessageKind::Steering, message, None, None);
            } else if let Some(context) = outcome.additional_context_xml() {
                self.queue_message(
                    PendingMessageKind::Steering,
                    format!("<hook-context>{context}</hook-context>"),
                    None,
                    None,
                );
            }
        }

        let Some(runner) = self.runner() else {
            return stop_continue || self.agent.has_queued_messages();
        };
        if !runner.has_handlers("agent_before_settle") {
            return stop_continue || self.agent.has_queued_messages();
        }
        self.is_before_settle.store(true, Ordering::SeqCst);
        self.abort_during_before_settle
            .store(false, Ordering::SeqCst);
        let outcome = *lock(&self.last_activity_outcome);
        let weak = lock(&self.self_ref).clone();
        let build: BuildBoundaryContext = Arc::new(move |drafts| {
            let weak = weak.clone();
            Box::pin(async move {
                match weak.upgrade() {
                    Some(core) => core
                        .build_boundary_context(drafts, "agent_before_settle")
                        .map_err(|error| error.to_string()),
                    None => Err("session is disposed".to_string()),
                }
            })
        });
        let context = match self.build_boundary_context(Vec::new(), "agent_before_settle") {
            Ok(context) => context,
            Err(_error) => {
                self.is_before_settle.store(false, Ordering::SeqCst);
                return false;
            }
        };
        let emit_result = self
            .with_boundary_inputs(runner.emit_boundary(
                BoundaryBaseEvent::AgentBeforeSettle(AgentBeforeSettleEvent {
                    entries: Vec::new(),
                    r#continue: false,
                    context,
                    outcome,
                    event_type: AgentBeforeSettleEventType::AgentBeforeSettle,
                }),
                build,
            ))
            .await;
        let result = match emit_result {
            Ok(result) => {
                self.is_before_settle.store(false, Ordering::SeqCst);
                result
            }
            Err(_) => {
                self.is_before_settle.store(false, Ordering::SeqCst);
                return false;
            }
        };
        self.commit_boundary_drafts(result.entries.clone()).await;
        self.flush_pending_custom_messages();
        let final_context = self.build_boundary_context(Vec::new(), "agent_before_settle");
        self.is_before_settle.store(false, Ordering::SeqCst);
        if self.abort_during_before_settle.load(Ordering::SeqCst) {
            return false;
        }
        let should_continue =
            result.r#continue || stop_continue || self.agent.has_queued_messages();
        let can_continue = final_context
            .map(|context| context.can_continue)
            .unwrap_or(false);
        if should_continue && !can_continue {
            if result.r#continue {
                self.report_invalid_boundary_continuation("agent_before_settle");
            }
            return false;
        }
        should_continue
    }
}
