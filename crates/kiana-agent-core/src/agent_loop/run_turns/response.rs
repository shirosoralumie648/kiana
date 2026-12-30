//! Preflight, collect and account for each provider response.
use super::super::continuation::eligible;
use super::*;
use crate::budget::BudgetHandle;

fn can_continue_text(
    control: &RunControl,
    budget: Option<&BudgetHandle>,
    had_steering: bool,
) -> bool {
    if had_steering || control.deadline_elapsed() || is_aborted(&control.signal) {
        return false;
    }
    budget.is_none_or(|handle| {
        let budget = lock(handle);
        budget.additional_call_stop_reason().is_none()
            && !budget.cost_unknown()
            && budget
                .config()
                .max_turns
                .is_none_or(|max| budget.turns() < max)
    })
}

impl Run<'_> {
    pub(super) async fn turns(&mut self) -> Result<(), AgentLoopError> {
        self.pending_messages = self.queues.poll_steering().await;
        let mut continuation = None;
        loop {
            // Only the initial assistant can qualify. Never follow a tool round, a
            // retry, or a queued user message with an unsolicited request.
            // The fixed input was validated before the loop. Inspect the actual queue
            // here, before budget reminders are appended with the same user role.
            let had_steering = !self.pending_messages.is_empty();
            let allowance = self.queues.continuation.take();
            let NextTurn::Continue {
                after_tools_or_steering,
                explicit,
            } = self.turn(continuation.take()).await?
            else {
                break;
            };
            if after_tools_or_steering {
                continue;
            }
            // A queued follow-up satisfies an explicit continuation if both are present.
            self.pending_messages = self.queues.poll_follow_up().await;
            if self.pending_messages.is_empty() && !explicit {
                let Some(allowance) = allowance else { break };
                if !can_continue_text(&self.control, self.config.budget.as_ref(), had_steering) {
                    break;
                }
                let Some(turn) = self.last_turn.as_ref() else {
                    break;
                };
                if !turn.tool_results.is_empty() || !eligible(&turn.message, &self.config.model) {
                    break;
                }
                let Some(guard) = allowance.start() else {
                    break;
                };
                continuation = Some((turn.message.clone(), guard));
            }
        }
        self.flush_pending().await;
        Ok(())
    }

    pub(super) async fn next_response(
        &mut self,
        continuation: &mut Option<Continuation>,
    ) -> Result<Option<(AssistantMessage, Option<BudgetStopReason>)>, AgentLoopError> {
        let mut reminders = Vec::new();
        let final_turn = match self.begin_turn(&mut reminders).await {
            Ok(final_turn) => final_turn,
            Err(()) => return Ok(None),
        };
        if !self.prepare_turn(&mut reminders, continuation).await {
            return Ok(None);
        }
        let mode = if let Some((previous, _)) = continuation.as_ref() {
            ResponseMode::Continue(previous)
        } else {
            ResponseMode::Regular(final_turn)
        };
        let message = stream_assistant_response(
            &mut self.context,
            &self.config,
            &self.control,
            &self.emit.event,
            &self.stream_fn,
            mode,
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
        Ok(Some((message, final_turn)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_loop::request::reminder_message;
    use crate::budget::{BudgetConfig, budget_handle};

    #[test]
    fn budget_reminders_are_not_steering_but_real_input_and_caps_win() {
        let token = CancellationToken::new();
        let control = RunControl::new(None, Some(token.clone()));
        let budget = budget_handle(BudgetConfig::new().with_max_turns(2), &Model::default());
        let first = lock(&budget).begin_turn();
        assert_eq!(first.warnings.len(), 1);
        let reminder =
            reminder_message(first.warnings.iter().map(BudgetWarning::reminder).collect());
        assert_eq!(reminder.role(), "user");
        assert!(can_continue_text(&control, Some(&budget), false));
        assert!(!can_continue_text(&control, Some(&budget), true));
        assert!(lock(&budget).begin_turn().stop.is_none());
        assert!(!can_continue_text(&control, Some(&budget), false));
        let single = budget_handle(BudgetConfig::new().with_max_turns(1), &Model::default());
        assert!(lock(&single).begin_turn().stop.is_none());
        assert!(!can_continue_text(&control, Some(&single), false));
        token.cancel();
        assert!(!can_continue_text(&control, None, false));
    }
}
