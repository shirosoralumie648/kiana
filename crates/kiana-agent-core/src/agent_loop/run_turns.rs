//! 在一次代理运行中推进模型轮次，并按顺序提交消息、工具结果与事件。
//!
//! `agent_loop` 把上下文、流函数、取消令牌和事件接收器交给 `run_loop`。每轮准备上下文、
//! 读取模型响应并记录用量，之后执行工具或为未执行的调用生成结果。后续轮次优先处理工具
//! 结果和插入的 steering 输入，暂时无事可做时再消费 follow-up 输入或接受显式继续。
//!
//! # 终止与取消
//! 预算、取消、模型错误或循环检测可阻止工具执行。`RunControl` 为模型和工具阶段提供
//! 取消信号。预算锁只在读取和更新用量等同步操作期间持有。正常结束时等待事件接收器，
//! 最后发出 `AgentEnd`，底层循环失败则用 `AgentLoopError` 返回给上层运行入口。

mod cross_parameter;
mod loop_display;
use loop_display::record_loop_diagnostic;
mod edit_reminder;
use edit_reminder::EditReminder;

use cross_parameter::CrossParameterFailures;
use kiana_ai::models::calculate_cost;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, Model, StopReason, ToolResultMessage,
};
use tokio_util::sync::CancellationToken;

use super::request::{reminder_message, stream_assistant_response};
use super::run_control::RunControl;
use super::{
    AgentEventSink, AgentLoopError, LOOP_STOP_REASON, declare_tool_changes,
    emit_skipped_tool_result, emit_skipped_tool_result_with_details, execute_tool_calls,
    fail_tool_calls_from_truncated_message, is_aborted, lock, model_level_to_ai, now_unix_ms,
    poll_steering, reasoning_or_off, sync_assistant_message,
};
use crate::budget::{BudgetStopReason, BudgetWarning, final_turn_instruction, usage_token_count};
use crate::loop_guard::{LoopDetection, LoopGuardOutcome, tool_result_text};
use crate::types::{
    AgentContext, AgentEvent, AgentLoopConfig, AgentMessage, AgentToolCall, AgentTurnContext,
    AgentTurnDecision, BoxFuture, PrepareRequestContext, StreamFn,
};

pub(super) async fn run_loop(
    context: AgentContext,
    new_messages: &mut Vec<AgentMessage>,
    config: AgentLoopConfig,
    signal: Option<CancellationToken>,
    emit: AgentEventSink,
    stream_fn: StreamFn,
) -> Result<(), AgentLoopError> {
    let control = RunControl::new(
        config
            .budget
            .as_ref()
            .and_then(|budget| lock(budget).remaining_wall_clock()),
        signal,
    );
    let mut run = Run {
        context,
        new_messages,
        config,
        control,
        emit,
        stream_fn,
        last_turn: None,
        pending_messages: Vec::new(),
        edit_reminder: EditReminder::default(),
        cross_parameter_failures: CrossParameterFailures::default(),
        warned_unknown_cost: false,
    };
    run.turns().await?;
    run.emit(AgentEvent::AgentEnd {
        messages: run.new_messages.clone(),
    })
    .await;
    Ok(())
}

struct Run<'a> {
    context: AgentContext,
    new_messages: &'a mut Vec<AgentMessage>,
    config: AgentLoopConfig,
    control: RunControl,
    emit: AgentEventSink,
    stream_fn: StreamFn,
    last_turn: Option<AgentTurnContext>,
    pending_messages: Vec<AgentMessage>,
    edit_reminder: EditReminder,
    cross_parameter_failures: CrossParameterFailures,
    warned_unknown_cost: bool,
}

enum NextTurn {
    End,
    Continue {
        after_tools_or_steering: bool,
        explicit: bool,
    },
}

impl Run<'_> {
    fn emit(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        (self.emit)(event)
    }

    async fn turns(&mut self) -> Result<(), AgentLoopError> {
        self.pending_messages = poll_steering(&self.config).await;
        loop {
            let NextTurn::Continue {
                after_tools_or_steering,
                explicit,
            } = self.turn().await?
            else {
                break;
            };
            if after_tools_or_steering {
                continue;
            }
            // A queued follow-up satisfies an explicit continuation if both are present.
            self.pending_messages = match &self.config.get_follow_up_messages {
                Some(get_messages) => get_messages().await,
                None => Vec::new(),
            };
            if self.pending_messages.is_empty() && !explicit {
                break;
            }
        }
        self.flush_pending().await;
        Ok(())
    }

    async fn turn(&mut self) -> Result<NextTurn, AgentLoopError> {
        let mut reminders = Vec::new();
        let final_turn = match self.begin_turn(&mut reminders).await {
            Ok(final_turn) => final_turn,
            Err(()) => return Ok(NextTurn::End),
        };
        if !self.prepare_turn(&mut reminders).await {
            return Ok(NextTurn::End);
        }
        let mut message = stream_assistant_response(
            &mut self.context,
            &self.config,
            &self.control,
            &self.emit,
            &self.stream_fn,
            final_turn,
            reminders,
        )
        .await?;
        if let Some(budget) = &self.config.budget {
            let mut usage = message.usage.clone();
            if usage.cost.total == 0.0 && usage_token_count(&usage) > 0 {
                calculate_cost(&self.config.model, &mut usage);
            }
            lock(budget).record_usage(&usage);
        }
        self.new_messages
            .push(AgentMessage::Standard(Message::Assistant(message.clone())));

        let calls = message
            .content
            .iter()
            .filter_map(|content| match content {
                AssistantContentBlock::ToolCall(call) => Some(call.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let (tool_results, terminal, more_tools) = if message.stop_reason == StopReason::TimeCapped
        {
            self.mark_time_capped();
            (
                self.skip_calls(
                    &calls,
                    "Tool call was not executed: the timeCapped budget is exhausted.",
                )
                .await,
                true,
                false,
            )
        } else if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
            (
                self.skip_calls(
                    &calls,
                    "Tool call was not executed: the model response was interrupted.",
                )
                .await,
                true,
                false,
            )
        } else if let Some(reason) = final_turn {
            if let Some(budget) = &self.config.budget {
                lock(budget).finalize(message.stop_reason);
            }
            (
                self.skip_calls(&calls, &format!(
                        "Tool call was not executed: the {} budget is exhausted. Respond with a final answer without tools.",
                        reason.as_str(),
                    )).await,
                true,
                false,
            )
        } else if let Some(detection) = self.observe_assistant(&message) {
            let stop_message = detection.stop_message();
            message.raw_stop_reason = Some(LOOP_STOP_REASON.into());
            message.stop_reason = StopReason::Error;
            message.error_message = Some(stop_message.clone());
            record_loop_diagnostic(&mut message, &detection);
            sync_assistant_message(&mut self.context, self.new_messages, &message);
            (
                self.skip_loop_calls(
                    &calls,
                    &format!("Tool call was not executed. {stop_message}"),
                    &detection,
                )
                .await,
                true,
                false,
            )
        } else {
            self.run_tools(&mut message, &calls).await
        };

        if terminal || is_aborted(&self.control.signal) {
            self.flush_pending().await;
        }
        let decision = self.finish_turn(message, tool_results).await;
        if terminal || decision == Some(AgentTurnDecision::End) || is_aborted(&self.control.signal)
        {
            return Ok(NextTurn::End);
        }
        if self.pending_messages.is_empty() {
            self.pending_messages = poll_steering(&self.config).await;
        }
        Ok(NextTurn::Continue {
            after_tools_or_steering: more_tools || !self.pending_messages.is_empty(),
            explicit: decision == Some(AgentTurnDecision::Continue),
        })
    }

    async fn begin_turn(
        &mut self,
        reminders: &mut Vec<String>,
    ) -> Result<Option<BudgetStopReason>, ()> {
        if self.last_turn.is_some() && is_aborted(&self.control.signal) {
            return Err(());
        }
        let Some(budget) = &self.config.budget else {
            return Ok(None);
        };
        let decision = lock(budget).begin_turn();
        let stop = decision.stop.or_else(|| {
            self.control
                .deadline_elapsed()
                .then_some(BudgetStopReason::TimeCapped)
        });
        if let Some(reason) = stop {
            lock(budget).mark_capped(reason);
            self.flush_pending().await;
            if self.last_turn.is_none() {
                self.emit(AgentEvent::TurnEnd {
                    message: AgentMessage::Standard(Message::Assistant(
                        self.unstarted_message(reason.stop_reason(), Some(reason.as_str())),
                    )),
                    tool_results: Vec::new(),
                })
                .await;
            }
            return Err(());
        }
        reminders.extend(decision.warnings.iter().map(BudgetWarning::reminder));
        if let Some(reason) = decision.force_final {
            reminders.push(final_turn_instruction(reason));
        }
        Ok(decision.force_final)
    }

    async fn prepare_turn(&mut self, reminders: &mut Vec<String>) -> bool {
        let mut prepared_messages = Vec::new();
        if let Some(turn) = self.last_turn.take() {
            if let Some(prepare) = &self.config.prepare_next_turn
                && let Some(update) = prepare(turn).await
            {
                if let Some(context) = update.context {
                    self.context = context;
                }
                prepared_messages = update.messages.unwrap_or_default();
                if let Some(model) = update.model {
                    self.set_model(model);
                }
                if let Some(level) = update.thinking_level {
                    self.config.options.reasoning = model_level_to_ai(level);
                }
            }
            // Steering that arrived during preparation goes after prepared messages. A previously
            // dequeued steering message keeps its place when the queue is in one-at-a-time mode.
            if self.pending_messages.is_empty() {
                self.pending_messages = poll_steering(&self.config).await;
            }
            if is_aborted(&self.control.signal) {
                return false;
            }
            if self.control.deadline_elapsed() {
                self.mark_time_capped();
                return false;
            }
            self.emit(AgentEvent::TurnStart).await;
        }

        if prepared_messages
            .iter()
            .chain(&self.pending_messages)
            .any(|message| message.role() == "user")
        {
            self.cross_parameter_failures.reset();
        }
        prepared_messages.append(&mut self.pending_messages);
        self.append_messages(declare_tool_changes(&self.context, &prepared_messages))
            .await;
        if let Some(prepare) = &self.config.prepare_request
            && let Some(update) = prepare(
                PrepareRequestContext {
                    context: self.context.clone(),
                    model: self.config.model.clone(),
                    thinking_level: reasoning_or_off(&self.config),
                },
                self.control.signal.clone(),
            )
            .await
        {
            if let Some(context) = update.context {
                self.context = context;
            }
            if let Some(model) = update.model {
                self.set_model(model);
            }
            if let Some(level) = update.thinking_level {
                self.config.options.reasoning = model_level_to_ai(level);
            }
        }
        self.collect_reminders(reminders);
        // 提醒进入历史而不是只塞进这一次请求，后续请求在前一次后面纯追加。
        if !reminders.is_empty() {
            self.append_messages(vec![reminder_message(std::mem::take(reminders))])
                .await;
        }
        true
    }

    fn set_model(&mut self, model: Model) {
        if let Some(budget) = &self.config.budget {
            let previous = &self.config.model;
            if (
                previous.api.as_str(),
                previous.provider.as_str(),
                previous.id.as_str(),
                &previous.cost,
            ) != (
                model.api.as_str(),
                model.provider.as_str(),
                model.id.as_str(),
                &model.cost,
            ) {
                lock(budget).on_model_changed(&model);
            }
        }
        self.config.model = model;
    }

    fn collect_reminders(&mut self, reminders: &mut Vec<String>) {
        let unknown_cost = self
            .config
            .budget
            .as_ref()
            .is_some_and(|budget| lock(budget).cost_unknown());
        if unknown_cost && !self.warned_unknown_cost {
            reminders.push("<budget-warning kind=\"cost\">Model pricing is unavailable. The cost budget cannot account for unpriced usage.</budget-warning>".into());
        }
        self.warned_unknown_cost = unknown_cost;
        if let Some(reminder) = self
            .config
            .loop_guard
            .as_ref()
            .and_then(|guard| lock(guard).take_reminder())
        {
            reminders.push(reminder);
        }
        if let Some(reminder) = self.cross_parameter_failures.take_reminder() {
            reminders.push(reminder);
        }
        if self.edit_reminder.take() {
            reminders.push("<post-edit-verification>When tool calls are available, run a focused check and verify the resulting output before summarizing.</post-edit-verification>".into());
        }
    }

    fn unstarted_message(&self, reason: StopReason, raw: Option<&str>) -> AssistantMessage {
        AssistantMessage {
            api: self.config.model.api.clone(),
            provider: self.config.model.provider.clone(),
            model: self.config.model.id.clone(),
            stop_reason: reason,
            raw_stop_reason: raw.map(str::to_owned),
            timestamp: now_unix_ms(),
            ..Default::default()
        }
    }

    fn mark_time_capped(&self) {
        if let Some(budget) = &self.config.budget {
            lock(budget).mark_capped(BudgetStopReason::TimeCapped);
        }
    }

    async fn flush_pending(&mut self) {
        let pending = std::mem::take(&mut self.pending_messages);
        self.append_messages(pending).await;
    }

    async fn append_messages(&mut self, messages: Vec<AgentMessage>) {
        for message in messages {
            self.emit(AgentEvent::MessageStart {
                message: message.clone(),
            })
            .await;
            self.emit(AgentEvent::MessageEnd {
                message: message.clone(),
            })
            .await;
            self.context.messages.push(message.clone());
            self.new_messages.push(message);
        }
    }

    async fn finish_turn(
        &mut self,
        message: AssistantMessage,
        tool_results: Vec<ToolResultMessage>,
    ) -> Option<AgentTurnDecision> {
        let turn = AgentTurnContext {
            message: message.clone(),
            tool_results: tool_results.clone(),
            context: self.context.clone(),
            new_messages: self.new_messages.clone(),
        };
        self.last_turn = Some(turn.clone());
        let decision = match &self.config.finish_turn {
            Some(finish) => finish(turn, self.control.signal.clone()).await,
            None => None,
        };
        self.emit(AgentEvent::TurnEnd {
            message: AgentMessage::Standard(Message::Assistant(message)),
            tool_results,
        })
        .await;
        decision
    }

    async fn skip_calls(
        &mut self,
        calls: &[AgentToolCall],
        explanation: &str,
    ) -> Vec<ToolResultMessage> {
        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            let result =
                emit_skipped_tool_result(call.clone(), explanation.to_owned(), true, &self.emit)
                    .await;
            self.append_result(&result);
            results.push(result);
        }
        results
    }

    async fn run_tools(
        &mut self,
        message: &mut AssistantMessage,
        calls: &[AgentToolCall],
    ) -> (Vec<ToolResultMessage>, bool, bool) {
        if calls.is_empty() {
            return (Vec::new(), false, false);
        }
        let (batch, timed_out) = if message.stop_reason == StopReason::Length {
            (
                fail_tool_calls_from_truncated_message(calls, &self.emit).await,
                false,
            )
        } else {
            self.control
                .drain_at_deadline(execute_tool_calls(
                    &self.context,
                    message,
                    &self.config,
                    self.control.signal.clone(),
                    &self.emit,
                ))
                .await
        };
        if let Some(budget) = &self.config.budget {
            let mut budget = lock(budget);
            for (index, result) in batch.messages.iter().enumerate() {
                if let Some(usage) = &result.usage {
                    let prepaid = batch.prepaid.get(index).copied().unwrap_or_default();
                    budget.record_usage(&prepaid.deduct(usage));
                }
            }
        }
        let stopped = self.observe_results(calls, &batch.messages, batch.skipped_by_steering_from);
        if !timed_out
            && !is_aborted(&self.control.signal)
            && self
                .config
                .loop_guard
                .as_ref()
                .is_some_and(|guard| lock(guard).config().enabled)
        {
            self.cross_parameter_failures.observe_batch(
                calls,
                &batch.messages,
                batch.skipped_by_steering_from,
            );
        }
        if timed_out {
            self.mark_time_capped();
            message.stop_reason = StopReason::TimeCapped;
            message.raw_stop_reason = Some(BudgetStopReason::TimeCapped.as_str().into());
        } else if let Some(detection) = &stopped {
            message.raw_stop_reason = Some(LOOP_STOP_REASON.into());
            message.stop_reason = StopReason::Error;
            message.error_message = Some(detection.stop_message());
            record_loop_diagnostic(message, detection);
        }
        sync_assistant_message(&mut self.context, self.new_messages, message);
        for result in &batch.messages {
            self.append_result(result);
        }
        self.edit_reminder
            .observe(self.config.post_edit_reminder_threshold, &batch.messages);
        self.pending_messages = batch.steering_messages;
        (
            batch.messages,
            timed_out || stopped.is_some() || batch.stop_turn,
            !batch.terminate,
        )
    }

    fn append_result(&mut self, result: &ToolResultMessage) {
        let message = AgentMessage::Standard(Message::ToolResult(result.clone()));
        self.context.messages.push(message.clone());
        self.new_messages.push(message);
    }

    fn observe_assistant(&self, message: &AssistantMessage) -> Option<LoopDetection> {
        let guard = self.config.loop_guard.as_ref()?;
        if is_aborted(&self.control.signal) {
            return None;
        }
        let mut guard = lock(guard);
        let LoopGuardOutcome::Stop(detection) = guard.observe_assistant(message) else {
            return None;
        };
        for content in &message.content {
            if let AssistantContentBlock::ToolCall(call) = content {
                guard.discard_pending_result(&call.id, &call.name, &call.arguments);
            }
        }
        Some(detection)
    }

    fn observe_results(
        &self,
        calls: &[AgentToolCall],
        results: &[ToolResultMessage],
        skipped_from: Option<usize>,
    ) -> Option<LoopDetection> {
        let guard = self.config.loop_guard.as_ref()?;
        let mut guard = lock(guard);
        if is_aborted(&self.control.signal) {
            for call in calls {
                guard.discard_pending_result(&call.id, &call.name, &call.arguments);
            }
            return None;
        }
        let mut outcome = LoopGuardOutcome::Continue;
        for (index, (call, result)) in calls.iter().zip(results).enumerate() {
            debug_assert_eq!(call.id, result.tool_call_id);
            if skipped_from.is_some_and(|first_skipped| index >= first_skipped) {
                guard.discard_pending_result(&call.id, &call.name, &call.arguments);
                continue;
            }
            outcome = outcome.merge(guard.observe_tool_result_for_call(
                &call.id,
                &call.name,
                &call.arguments,
                &tool_result_text(result),
                result.is_error,
            ));
        }
        match outcome {
            LoopGuardOutcome::Stop(detection) => Some(detection),
            _ => None,
        }
    }
}
