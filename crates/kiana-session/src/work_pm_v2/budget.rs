//! Aggregate Work budget reservations over shared Fleet execution.

use std::collections::BTreeMap;

use crate::fleet::{AgentId, Fleet};

use super::{WorkProject, WorkProjectError};

const WARNING_RATIO: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkBudgetStatus {
    pub limit_usd: f64,
    pub spent_usd: f64,
    pub reserved_usd: f64,
    /// Latched at 80% of reported spend or committed exposure.
    pub warning: bool,
}

pub(super) struct BudgetLedger {
    limit: f64,
    // Keep settled agents as well: their retained spend belongs to this Work.
    agents: BTreeMap<AgentId, Charge>,
    holds: BTreeMap<uuid::Uuid, Charge>,
    warning: bool,
}

struct Charge {
    limit: f64,
    spent: f64,
    active: bool,
}

impl BudgetLedger {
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
            charge.spent = snapshot.cost_usd;
            charge.active = !snapshot.status.is_terminal();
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

    pub(super) fn register(&mut self, id: AgentId, limit: f64) {
        self.agents.insert(
            id,
            Charge {
                limit,
                spent: 0.0,
                active: true,
            },
        );
        self.warn();
    }

    fn hold(&mut self, limit: f64) -> Result<uuid::Uuid, WorkProjectError> {
        self.ensure_available(&[limit])?;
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
        Ok(id)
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
        let spent_usd = self.agents.values().map(|charge| charge.spent).sum();
        WorkBudgetStatus {
            limit_usd: self.limit,
            spent_usd,
            reserved_usd: self.exposure() - spent_usd,
            warning: self.warning,
        }
    }
}

impl Charge {
    fn exposure(&self) -> f64 {
        // Keep the commitment after terminal states. Cancelled calls may have
        // consumed provider budget without returning usage for settlement.
        self.limit.max(self.spent)
    }
}

impl WorkProject {
    pub fn budget(&self) -> Result<WorkBudgetStatus, WorkProjectError> {
        let mut state = self.0.state.borrow_mut();
        state.budget.refresh(&self.0.fleet)?;
        Ok(state.budget.status())
    }

    pub(super) fn hold_budget(&self, limit: f64) -> Result<BudgetHold, WorkProjectError> {
        self.dispatch_revision()?;
        let mut state = self.0.state.borrow_mut();
        state.budget.refresh(&self.0.fleet)?;
        Ok(BudgetHold {
            project: self.clone(),
            id: state.budget.hold(limit)?,
        })
    }
}

pub(super) struct BudgetHold {
    project: WorkProject,
    id: uuid::Uuid,
}

impl BudgetHold {
    pub(super) fn commit(self, id: AgentId) {
        let mut state = self.project.0.state.borrow_mut();
        if let Some(hold) = state.budget.holds.remove(&self.id) {
            state.budget.agents.insert(id, hold);
        }
    }
}

impl Drop for BudgetHold {
    fn drop(&mut self) {
        self.project
            .0
            .state
            .borrow_mut()
            .budget
            .holds
            .remove(&self.id);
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
