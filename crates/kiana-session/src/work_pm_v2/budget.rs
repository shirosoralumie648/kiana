//! Aggregate Work budget reservations over shared Fleet execution.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::background::closeout::PermissionWindow;
use crate::fleet::{AgentId, Fleet};

use super::{WorkProject, WorkProjectError};

const WARNING_RATIO: f64 = 0.8;

/// Current spending, reservations, limit, and warning state for governed Work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkBudgetStatus {
    pub limit_usd: f64,
    pub spent_usd: f64,
    pub reserved_usd: f64,
    /// Latched at 80% of reported spend or committed exposure.
    pub warning: bool,
}

impl WorkBudgetStatus {
    /// Remaining usable budget in USD. Floating-point noise is suppressed so a
    /// fully committed budget reports `0.0` instead of a tiny positive value.
    pub fn remaining_usd(&self) -> f64 {
        let raw = self.limit_usd - self.spent_usd - self.reserved_usd;
        let scale = self
            .limit_usd
            .abs()
            .max(self.spent_usd.abs())
            .max(self.reserved_usd.abs());
        if !raw.is_finite() || raw <= scale * f64::EPSILON * 8.0 {
            0.0
        } else {
            raw
        }
    }

    /// Whether the remaining budget permits starting a new paid call.
    pub fn allows_new_paid_call(&self) -> bool {
        self.remaining_usd() > 0.0
    }

    /// User-facing remaining budget description.
    pub fn describe_remaining(&self) -> String {
        format!(
            "剩余额度：{:.4} USD（上限 {:.4}，已花 {:.4}，已预留 {:.4}）",
            self.remaining_usd(),
            self.limit_usd,
            self.spent_usd,
            self.reserved_usd
        )
    }

    /// Gate a new paid call by both the closeout permission window and the
    /// remaining budget. Unknown/expired permission is rejected before budget.
    pub fn ensure_new_paid_call(
        &self,
        permission: PermissionWindow,
        now_ms: u64,
    ) -> Result<(), WorkProjectError> {
        if !permission.allows_new_paid_calls(now_ms) {
            return Err(budget_error(&format!(
                "closeout policy does not allow new paid calls: {}",
                permission.describe(now_ms)
            )));
        }
        if !self.allows_new_paid_call() {
            return Err(budget_error(
                "remaining budget does not allow a new paid call",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct BudgetLedger {
    limit: f64,
    // Keep settled agents as well: their retained spend belongs to this Work.
    #[serde(with = "super::snapshot::uuid_keys")]
    agents: BTreeMap<AgentId, Charge>,
    #[serde(with = "super::snapshot::uuid_keys")]
    holds: BTreeMap<uuid::Uuid, Charge>,
    warning: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Charge {
    limit: f64,
    spent: f64,
    active: bool,
}

impl BudgetLedger {
    pub(super) fn limit(&self) -> f64 {
        self.limit
    }

    pub(super) fn update_limit(
        &mut self,
        limit: f64,
        ceiling: Option<f64>,
    ) -> Result<(), WorkProjectError> {
        validate_amount(limit)?;
        if ceiling.is_some_and(|ceiling| limit > ceiling) || self.exposure() > limit {
            return Err(budget_error("budget is outside the Work's allowed limits"));
        }
        self.limit = limit;
        self.warn();
        Ok(())
    }

    pub(super) fn new(limit: f64, ceiling: Option<f64>) -> Result<Self, WorkProjectError> {
        validate_amount(limit)?;
        if ceiling.is_some_and(|ceiling| limit > ceiling) {
            return Err(budget_error("requested limit exceeds the session ceiling"));
        }
        Ok(Self {
            limit,
            agents: BTreeMap::new(),
            holds: BTreeMap::new(),
            warning: false,
        })
    }

    pub(super) fn refresh(&mut self, fleet: &Fleet) -> Result<(), WorkProjectError> {
        for (&id, charge) in &mut self.agents {
            let snapshot = fleet.inspect(id)?;
            charge.spent = charge.spent.max(snapshot.cost_usd);
            charge.active = !snapshot.status.is_terminal();
            if !charge.active
                && let Some(committed) = fleet.sealed_request_exposure(id)
                && committed.is_finite()
                && committed >= 0.0
            {
                // Only release the unused part of a worker allocation. The
                // committed amount covers every request, even after cancellation.
                charge.limit = charge.limit.min(committed);
            }
        }
        self.warn();
        Ok(())
    }

    pub(super) fn ensure_available(&self, limits: &[f64]) -> Result<(), WorkProjectError> {
        for &limit in limits {
            validate_amount(limit)?;
        }
        let requested = limits.iter().sum::<f64>();
        if self.exposure() + requested > self.limit {
            return Err(budget_error("dispatch would exceed the Work's hard cap"));
        }
        Ok(())
    }

    fn hold(&mut self, limit: f64) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        self.holds.insert(
            id,
            Charge {
                limit,
                spent: 0.0,
                active: true,
            },
        );
        self.warn();
        id
    }

    pub(super) fn active_ids(&self) -> Vec<AgentId> {
        self.agents
            .iter()
            .filter(|(_, charge)| charge.active)
            .map(|(&id, _)| id)
            .collect()
    }

    pub(super) fn owns(&self, id: AgentId) -> bool {
        self.agents.contains_key(&id)
    }

    fn exposure(&self) -> f64 {
        self.agents
            .values()
            .chain(self.holds.values())
            .map(Charge::exposure)
            .sum()
    }

    fn warn(&mut self) {
        self.warning |= self.limit > 0.0 && self.exposure() >= self.limit * WARNING_RATIO;
    }

    fn status(&self) -> WorkBudgetStatus {
        let spent_usd: f64 = self.agents.values().map(|charge| charge.spent).sum();
        let reserved = self.exposure() - spent_usd;
        // The admission check uses the ledger directly. Only suppress
        // floating-point noise in the projected remainder.
        let reserved_usd = if reserved.abs() <= spent_usd * f64::EPSILON * 8.0 {
            0.0
        } else {
            reserved.max(0.0)
        };
        WorkBudgetStatus {
            limit_usd: self.limit,
            spent_usd,
            reserved_usd,
            warning: self.warning,
        }
    }
}

impl Charge {
    fn exposure(&self) -> f64 {
        // Never discount reported spend. If admission cannot certify which
        // calls were made, the entire original allocation stays committed.
        self.limit.max(self.spent)
    }
}

impl WorkProject {
    /// Read a frozen budget for an offline view without acquiring the project
    /// writer lease or reattaching workers.
    pub(crate) fn saved_budget(
        path: &std::path::Path,
        work: &crate::work_d0::WorkUid,
        issuer: &str,
    ) -> Result<WorkBudgetStatus, WorkProjectError> {
        Ok(super::snapshot::load(path, work, issuer)?
            .state
            .budget
            .status())
    }

    /// Returns the budget after refreshing usage from Fleet workers.
    pub fn budget(&self) -> Result<WorkBudgetStatus, WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        state.budget.refresh(&self.0.fleet)?;
        Ok(state.budget.status())
    }

    pub(super) fn save_worker_budget(&self) -> Result<(), WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        state.budget.refresh(&self.0.fleet)?;
        self.persist(&state)
    }

    pub(super) fn hold_budget(
        &self,
        revision: super::PlanRevision,
        limits: &[f64],
    ) -> Result<BudgetHold, WorkProjectError> {
        if self.dispatch_revision()? != revision {
            return Err(super::project::blocked("Work plan revision is stale"));
        }
        let mut state = self.0.state.borrow_mut();
        let mut draft = state.clone();
        draft.budget.refresh(&self.0.fleet)?;
        draft.budget.ensure_available(limits)?;
        let ids = limits
            .iter()
            .map(|&limit| draft.budget.hold(limit))
            .collect();
        self.persist(&draft)?;
        *state = draft;
        self.0.pending_dispatches.update(|count| count + 1);
        Ok(BudgetHold {
            project: self.clone(),
            ids,
        })
    }
}

pub(super) struct BudgetHold {
    project: WorkProject,
    ids: Vec<uuid::Uuid>,
}

impl BudgetHold {
    pub(super) fn commit(
        mut self,
        agents: impl IntoIterator<Item = (AgentId, crate::role_charter::RoleCharter)>,
    ) -> Result<(), WorkProjectError> {
        let mut state = self.project.0.state.borrow_mut();
        for (held, (agent, charter)) in self.ids.drain(..).zip(agents) {
            let hold = state
                .budget
                .holds
                .remove(&held)
                .expect("budget hold is registered");
            state.budget.agents.insert(agent, hold);
            state.agent_charters.insert(agent, charter);
        }
        if state.phase != super::WorkPhase::ChangeControl {
            state.phase = super::WorkPhase::Executing;
        }
        self.project.persist(&state)
    }
}

impl Drop for BudgetHold {
    fn drop(&mut self) {
        self.project.0.pending_dispatches.update(|count| count - 1);
        if self.ids.is_empty() {
            return;
        }
        let mut state = self.project.0.state.borrow_mut();
        let mut draft = state.clone();
        for id in &self.ids {
            draft.budget.holds.remove(id);
        }
        if self.project.persist(&draft).is_ok() {
            *state = draft;
        }
    }
}

pub(super) fn validate_amount(value: f64) -> Result<(), WorkProjectError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(budget_error("amount must be finite and positive"))
    }
}

fn budget_error(message: &str) -> WorkProjectError {
    WorkProjectError::Budget(message.to_owned())
}

#[cfg(test)]
mod tests;
