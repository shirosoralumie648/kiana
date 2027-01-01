//! 子助手轮数上限与带停止原因的失败终态。

use super::super::result::SubagentStopReason;
use super::super::work::WorkExecutionEvidence;
use super::{DEFAULT_MAX_TURNS, Ordering, SubagentRuntime, SubagentTerminalState};

impl SubagentRuntime {
    /// 只有独立额度先写入终态时才保存这次执行的计数。会话共享额度另行判断。
    pub(super) fn sync_budget(&self) -> bool {
        let mut evidence = self
            .token_budget_stop
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (total, snapshot) = {
            let usage = self.usage.lock().unwrap_or_else(|p| p.into_inner());
            (usage.billable_tokens(), usage.snapshot())
        };
        let current = self.budget.used();
        if total > current {
            self.budget.consume(total - current);
        }
        if !self.budget.is_exhausted() {
            return false;
        }
        let used = self.budget.used();
        let step = self.turns_used();
        let state = SubagentTerminalState::failed("token budget exhausted")
            .with_stop_reason(SubagentStopReason::TokenCapped)
            .with_usage(snapshot);
        if !self.try_set_terminal(state) {
            return false;
        }
        if step > 0
            && let Some(limit) = self.budget.limit().filter(|limit| *limit > 0)
        {
            *evidence = Some(WorkExecutionEvidence::TokenBudget { limit, used, step });
        }
        true
    }

    pub(crate) fn token_budget_stop(&self) -> Option<WorkExecutionEvidence> {
        *self
            .token_budget_stop
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// 有效 `maxTurns` 上限：定义里没写时用默认 30 轮。
    pub fn max_turns(&self) -> Option<u32> {
        Some(self.definition.max_turns.unwrap_or(DEFAULT_MAX_TURNS))
    }

    /// 已开始的 turn 数。
    pub(crate) fn turns_used(&self) -> u64 {
        self.turns.load(Ordering::SeqCst)
    }

    /// 在每轮开始时调用；超过 `maxTurns` 时写入 `failed + turn_capped` 并返回 `true`。
    pub fn record_turn(&self) -> bool {
        let turns = self.turns.fetch_add(1, Ordering::SeqCst) + 1;
        let max_turns = self.definition.max_turns.unwrap_or(DEFAULT_MAX_TURNS);
        if turns > u64::from(max_turns) {
            let conclusion = self.messages().iter().rev().find_map(|message| {
                let assistant = message.as_assistant()?;
                super::super::runner::assistant_text(Some(assistant))
                    .map(|text| text.trim().to_string())
                    .filter(|text| !text.is_empty())
            });
            let suffix = match conclusion {
                Some(text) => format!("; last assistant conclusion: {text}"),
                None => "; no assistant text was left".to_string(),
            };
            let state = SubagentTerminalState::failed(format!(
                "maxTurns limit ({max_turns}) exceeded{suffix}"
            ))
            .with_stop_reason(SubagentStopReason::TurnCapped)
            .with_usage(self.usage_snapshot());
            return self.terminal.try_set_terminal(state);
        }
        false
    }

    /// 带 `stop_reason` 的失败（例如防死循环硬停写 `loop_capped`）。
    pub(crate) fn fail_with_stop_reason(
        &self,
        error: impl Into<String>,
        stop_reason: SubagentStopReason,
    ) -> bool {
        self.try_set_terminal(
            SubagentTerminalState::failed(error)
                .with_stop_reason(stop_reason)
                .with_usage(self.usage_snapshot()),
        )
    }
}
