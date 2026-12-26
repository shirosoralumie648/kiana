//! 协调会话运行后的重试、压缩、队列检查与 settle 边界。
//! 会话运行循环使用这些方法判断是否继续。

use kiana_ai::fallback_models::{
    FallbackChain, FallbackSwitch, MAX_OVERLOADED_ATTEMPTS, count_overloads,
};
use kiana_config::models::resolver::find_exact_model_reference_match;

use super::*;

#[derive(Default)]
pub(super) struct FallbackTurn {
    pub(super) sequence: Option<u64>,
    pub(super) cutoff: Option<String>,
    pub(super) model: Option<Model>,
    pub(super) overloads: u32,
    pub(super) report_strip: bool,
    pub(super) chain: Option<FallbackChain>,
}

impl Core {
    async fn apply_fallback_model(
        &self,
        message: &AssistantMessage,
    ) -> Result<bool, AgentSessionError> {
        let mut chain = {
            let mut turn = lock(&self.fallback_turn);
            turn.overloads = count_overloads(turn.overloads, message);
            if turn.overloads < MAX_OVERLOADED_ATTEMPTS {
                return Ok(false);
            }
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
            return Ok(false);
        };
        let signal = kiana_ai::utils::abort::AbortScope::new();
        *lock(&self.retry_abort) = Some(signal.token());
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            signal.token().cancel();
        }
        let candidate = chain
            .next(
                &self.model_runtime,
                |reference| {
                    find_exact_model_reference_match(reference, &models)
                        .filter(|model| !is_virtual_model(model))
                },
                &signal,
                |warning| self.emit_fallback_warning(warning),
            )
            .await;
        *lock(&self.retry_abort) = None;
        lock(&self.fallback_turn).chain = Some(chain);
        if signal.is_aborted() {
            self.agent_run_abort_requested.store(true, Ordering::SeqCst);
            return Ok(false);
        }
        let Some(candidate) = candidate else {
            return Ok(false);
        };
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            return Ok(false);
        }

        // Retain original entries in the transcript, but omit the unfinished attempt from context.
        let cutoff = lock(&self.fallback_turn).cutoff.clone();
        let mut already_omitted = HashSet::new();
        let targets = self
            .branch()
            .into_iter()
            .rev()
            .take_while(|entry| Some(entry.id()) != cutoff.as_deref())
            .filter_map(|entry| match entry {
                SessionEntry::ContextEdit(entry) if entry.replacement.is_none() => {
                    already_omitted.insert(entry.target_id);
                    None
                }
                SessionEntry::Message(entry)
                    if matches!(entry.message.role(), "assistant" | "toolResult")
                        && !already_omitted.contains(&entry.id) =>
                {
                    Some(entry.id)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        self.omit_context_entries(targets.into_iter().rev())?;
        lock(&self.pending_tool_names).clear();
        let switched = FallbackSwitch::new(&from, &candidate);
        let fast_mode_warning = (lock(&self.fast_mode).is_effective_for(&from)
            && !fast_mode::model_supports_fast_mode(&candidate))
        .then(|| format!("Fast mode disabled: {} does not support it", candidate.name));
        {
            let mut turn = lock(&self.fallback_turn);
            turn.cutoff = self.with_session(|manager| manager.get_leaf_id().map(str::to_owned));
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
        if let Some(retry) = self.retry_fast_mode_error(&message).await? {
            return Ok(retry);
        }
        if self.apply_fallback_model(&message).await? {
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
                self.queue_message(PendingMessageKind::Steering, message, None);
            } else if let Some(context) = outcome.additional_context_xml() {
                self.queue_message(
                    PendingMessageKind::Steering,
                    format!("<hook-context>{context}</hook-context>"),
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
        let emit_result = runner
            .emit_boundary(
                BoundaryBaseEvent::AgentBeforeSettle(AgentBeforeSettleEvent {
                    entries: Vec::new(),
                    r#continue: false,
                    context,
                    outcome,
                    event_type: AgentBeforeSettleEventType::AgentBeforeSettle,
                }),
                build,
            )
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
