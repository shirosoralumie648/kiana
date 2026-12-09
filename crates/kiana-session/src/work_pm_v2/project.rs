//! Initiation and frozen planning of a governed Work.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::fleet::{AgentId, Fleet, FleetAuthority, FleetError, scope};
use crate::role_charter::{RoleCharter, RoleCharterError};
use crate::work_d0::intent::GoalContract;
use crate::work_d0::types::{ClauseId, WorkUid};
use crate::workflow::WorkflowError;
use serde::{Deserialize, Serialize};

use super::budget::BudgetLedger;
use super::change_control::WorkerChange;
use super::{PlanRevision, WorkStrategy};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarsAcceptance {
    pub id: ClauseId,
    pub statement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenInterface {
    pub signature: String,
    /// Entire files or subtrees reserved from ordinary work package writes.
    pub protected_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenPlan {
    pub revision: PlanRevision,
    pub interfaces: BTreeMap<String, FrozenInterface>,
}

pub struct WorkInitiation {
    pub work: WorkUid,
    pub goal: GoalContract,
    pub acceptance: Vec<EarsAcceptance>,
    pub max_budget_usd: f64,
    pub strategy: WorkStrategy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkPhase {
    Initiated,
    Planned,
    Executing,
    ChangeControl,
}

#[derive(Debug, thiserror::Error)]
pub enum WorkProjectError {
    #[error("invalid Work: {0}")]
    Invalid(String),
    #[error("Work operation is blocked: {0}")]
    Blocked(String),
    #[error("Work budget: {0}")]
    Budget(String),
    #[error(transparent)]
    Charter(#[from] RoleCharterError),
    #[error(transparent)]
    Fleet(#[from] FleetError),
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
}

/// The caller binds this actor to its authenticated principal before invoking a Work operation.
#[derive(Clone, Copy)]
pub enum WorkActor {
    MasterPm,
}

#[derive(Clone)]
pub struct WorkProject(pub(super) Rc<Project>);

pub(super) struct Project {
    pub(super) work: WorkUid,
    pub(super) fleet: Fleet,
    pub(super) authority: FleetAuthority,
    pub(super) strategy: WorkStrategy,
    pub(super) state: RefCell<ProjectState>,
}

pub(super) struct ProjectState {
    pub(super) goal: GoalContract,
    pub(super) acceptance: Vec<EarsAcceptance>,
    pub(super) phase: WorkPhase,
    pub(super) plan: Option<FrozenPlan>,
    pub(super) budget: BudgetLedger,
    pub(super) agent_charters: BTreeMap<AgentId, RoleCharter>,
    pub(super) changes: BTreeMap<String, WorkerChange>,
}

impl WorkProject {
    /// Bind the existing Fleet and its authenticated root authority to the Work governance layer.
    pub fn new(
        fleet: Fleet,
        authority: FleetAuthority,
        initiation: WorkInitiation,
    ) -> Result<Self, WorkProjectError> {
        validate_initiation(&initiation, &authority)?;
        let budget = BudgetLedger::new(initiation.max_budget_usd, authority.rules.max_budget_usd)?;
        Ok(Self(Rc::new(Project {
            work: initiation.work,
            fleet,
            authority,
            strategy: initiation.strategy,
            state: RefCell::new(ProjectState {
                goal: initiation.goal,
                acceptance: initiation.acceptance,
                phase: WorkPhase::Initiated,
                plan: None,
                budget,
                agent_charters: BTreeMap::new(),
                changes: BTreeMap::new(),
            }),
        })))
    }

    pub(crate) fn work_uid(&self) -> &WorkUid {
        &self.0.work
    }

    pub fn fleet(&self) -> Fleet {
        self.0.fleet.clone()
    }

    pub fn strategy(&self) -> WorkStrategy {
        self.0.strategy
    }

    pub fn phase(&self) -> WorkPhase {
        self.0.state.borrow().phase
    }

    pub fn goal(&self) -> GoalContract {
        self.0.state.borrow().goal.clone()
    }

    pub fn acceptance(&self) -> Vec<EarsAcceptance> {
        self.0.state.borrow().acceptance.clone()
    }

    pub fn plan(&self) -> Option<FrozenPlan> {
        self.0.state.borrow().plan.clone()
    }

    pub fn freeze_plan(
        &self,
        interfaces: BTreeMap<String, FrozenInterface>,
    ) -> Result<FrozenPlan, WorkProjectError> {
        for (id, interface) in &interfaces {
            validate_interface(id, interface)?;
        }
        let mut state = self.0.state.borrow_mut();
        if state.phase != WorkPhase::Initiated {
            return Err(blocked(
                "a frozen plan can only change through Change Control",
            ));
        }
        let plan = FrozenPlan {
            revision: PlanRevision(1),
            interfaces,
        };
        state.plan = Some(plan.clone());
        state.phase = WorkPhase::Planned;
        Ok(plan)
    }

    pub fn agent_charters(&self) -> Vec<(AgentId, RoleCharter)> {
        self.0
            .state
            .borrow()
            .agent_charters
            .iter()
            .map(|(&agent, charter)| (agent, charter.clone()))
            .collect()
    }

    pub(super) fn dispatch_revision(&self) -> Result<PlanRevision, WorkProjectError> {
        if !matches!(self.phase(), WorkPhase::Planned | WorkPhase::Executing) {
            return Err(blocked("an executable frozen plan is required"));
        }
        self.0
            .state
            .borrow()
            .plan
            .as_ref()
            .map(|plan| plan.revision)
            .ok_or_else(|| blocked("plan missing"))
    }
}

pub(super) fn validate_interface(
    id: &str,
    value: &FrozenInterface,
) -> Result<(), WorkProjectError> {
    if id.trim().is_empty() || value.signature.trim().is_empty() {
        return Err(invalid(
            "frozen interface requires an identity and signature",
        ));
    }
    scope::validate_scope(&value.protected_paths)?;
    Ok(())
}

pub(super) fn invalid(message: impl Into<String>) -> WorkProjectError {
    WorkProjectError::Invalid(message.into())
}

pub(super) fn blocked(message: impl Into<String>) -> WorkProjectError {
    WorkProjectError::Blocked(message.into())
}

fn validate_initiation(
    initiation: &WorkInitiation,
    authority: &FleetAuthority,
) -> Result<(), WorkProjectError> {
    if initiation.work.as_str().trim().is_empty() || initiation.goal.clauses().is_empty() {
        return Err(invalid(
            "a Work requires an identity and confirmed GoalContract",
        ));
    }
    let mut ids = BTreeSet::new();
    if initiation.acceptance.is_empty()
        || initiation.acceptance.iter().any(|check| {
            let statement = check.statement.to_ascii_lowercase();
            !statement
                .split_once(" shall ")
                .is_some_and(|(condition, response)| {
                    !condition.trim().is_empty() && !response.trim().is_empty()
                })
                || ClauseId::new(check.id.as_str()).is_err()
                || !ids.insert(&check.id)
                || !authority
                    .rules
                    .verification_checks
                    .contains(check.id.as_str())
        })
    {
        return Err(invalid(
            "acceptance requires distinct authorized EARS clauses using 'shall'",
        ));
    }
    Ok(())
}
