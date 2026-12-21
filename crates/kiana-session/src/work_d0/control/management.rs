//! Host-authored records for the Work ledger. No planning text is treated
//! as evidence. Keep project accounting separate from monetary approvals.
use crate::subagent::work_store::WorkHeader;
use crate::work_d0::CommitError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Management {
    risk_register: [Risk; 3],
    pub(crate) turn_limit: u32,
    pub(crate) token_limit: u64,
    planner_turns: u32,
    planner_tokens: u64,
    worker_turns: u32,
    worker_tokens: u64,
    #[serde(default)]
    recent: Vec<Lesson>,
    #[serde(default)]
    retrospective: Vec<Lesson>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Trigger {
    MissingChecks,
    FailedRun,
    MissingEvidence,
    BudgetReached,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Risk {
    trigger: Trigger,
    active: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Lesson {
    receipt: String,
    accepted: bool,
}

impl Trigger {
    fn response(&self) -> &'static str {
        match self {
            Self::MissingChecks => "未约定验收条件时，先核对交付要求",
            Self::FailedRun => "执行失败时，定位首次失败并暂停依赖步骤",
            Self::MissingEvidence => "缺少独立证据时，核对当前版本并补测",
            Self::BudgetReached => "达到轮次或 token 上限时，暂停并询问用户",
        }
    }
}
pub(crate) enum Update {
    Limits { turns: u32, tokens: u64 },
    Planner { tokens: u64 },
}
pub(crate) const WAIT: &str = "Work 预算已用完。请询问用户是否调整总轮次和 token 上限，再继续原任务。Do not dispatch another agent or open a replacement Work.";

impl Management {
    // Use the user's project PM package size. A long project begins with
    // room for four packages. A direct assignment starts with one.
    pub(crate) fn initial(goal: &str, checks: &[String], package: u64) -> Self {
        let packages = if crate::subagent::task_tool::project_route(goal, checks) {
            4
        } else {
            1
        };
        let first = if checks.is_empty() {
            Trigger::MissingChecks
        } else {
            Trigger::FailedRun
        };
        Self {
            risk_register: [
                Risk {
                    trigger: first,
                    active: checks.is_empty(),
                },
                Risk {
                    trigger: Trigger::MissingEvidence,
                    active: false,
                },
                Risk {
                    trigger: Trigger::BudgetReached,
                    active: false,
                },
            ],
            turn_limit: packages * 10,
            token_limit: package.saturating_mul(u64::from(packages)),
            planner_tokens: 0,
            planner_turns: 0,
            worker_tokens: 0,
            worker_turns: 0,
            recent: vec![],
            retrospective: vec![],
        }
    }
    fn turns(&self) -> u32 {
        self.planner_turns.saturating_add(self.worker_turns)
    }
    fn tokens(&self) -> u64 {
        self.planner_tokens.saturating_add(self.worker_tokens)
    }
    /// Each charged planning pass advances the ledger by exactly one revision.
    /// Other changes (including an explicit budget edit) must start a new
    /// clarification sequence and must never inherit an earlier answer.
    pub(crate) fn clarification_revision(&self, revision: u64) -> Option<u64> {
        revision.checked_sub(u64::from(self.planner_turns))
    }

    pub(crate) fn remaining(&self) -> (u32, u64) {
        (
            self.turn_limit.saturating_sub(self.turns()),
            self.token_limit.saturating_sub(self.tokens()),
        )
    }
    pub(crate) fn exhausted(&self) -> bool {
        let (turns, tokens) = self.remaining();
        turns == 0 || tokens == 0
    }
    fn refresh_budget(&mut self) {
        self.risk_register[2].active = self.exhausted();
    }
    pub(crate) fn change(&mut self, update: &Update) -> Result<(), CommitError> {
        match *update {
            Update::Limits { turns, tokens } => {
                if turns == 0 || tokens == 0 || tokens > (1u64 << 53) - 1 {
                    return Err(CommitError::InvalidTransition(
                        "Enter a positive Work budget.".into(),
                    ));
                }
                self.turn_limit = turns;
                self.token_limit = tokens;
            }
            Update::Planner { tokens } => {
                self.planner_turns = self.planner_turns.saturating_add(1);
                self.planner_tokens = self.planner_tokens.saturating_add(tokens);
            }
        }
        self.refresh_budget();
        Ok(())
    }
    pub(crate) fn verdict(&mut self, accepted: bool, receipt: Option<&str>) {
        self.risk_register[1].active = !accepted || receipt.is_none();
        let Some(receipt) = receipt else {
            return;
        };
        if self.recent.iter().any(|item| item.receipt == receipt) {
            return;
        }
        self.recent.push(Lesson {
            receipt: receipt.to_owned(),
            accepted,
        });
        if self.recent.len() > 3 {
            self.recent.remove(0);
        }
    }
    pub(crate) fn close(&mut self) {
        self.retrospective.clone_from(&self.recent);
    }
    pub(crate) fn summary(&self) -> String {
        let mut text = format!(
            "预算　{}/{} 轮，{}/{} token",
            self.turns(),
            self.turn_limit,
            self.tokens(),
            self.token_limit
        );
        if self.exhausted() {
            text.push_str(" · 已暂停，请用户决定是否增加预算");
        }
        for risk in &self.risk_register {
            let state = if risk.active {
                "已触发"
            } else {
                "监测中"
            };
            text.push_str(&format!("\n风险 · {state}　{}", risk.trigger.response()));
        }
        for lesson in &self.retrospective {
            let advice = if lesson.accepted {
                "独立验收通过，复用前核对交付版本"
            } else {
                "验收失败，返工先复现该检查"
            };
            text.push_str(&format!("\n复盘　{advice} · 回执 {}", lesson.receipt));
        }
        text
    }
}

/// Derive the worker totals from terminal records inside the same ledger
/// transaction. Reopening a Work or replaying a terminal event cannot charge twice.
pub(crate) fn refresh(header: &mut WorkHeader) {
    let Some(m) = header.control.management.as_mut() else {
        return;
    };
    let mut turns = 0u32;
    let mut tokens = 0u64;
    let mut failed = false;
    let mut unverified = false;
    for run in header.runs.values() {
        let Some(result) = run.terminal_result() else {
            continue;
        };
        let n = result.usage.turns.unwrap_or(1).max(1);
        turns = turns.saturating_add(u32::try_from(n).unwrap_or(u32::MAX));
        tokens = tokens.saturating_add(result.usage.total_tokens);
        failed |= !matches!(
            result.terminal,
            crate::subagent::WorkTerminal::Success { .. }
        );
        unverified |= result.evidence.is_empty();
    }
    m.worker_turns = turns;
    m.worker_tokens = tokens;
    if matches!(m.risk_register[0].trigger, Trigger::FailedRun) {
        m.risk_register[0].active = failed;
    }
    m.risk_register[1].active = unverified;
    m.refresh_budget();
}
