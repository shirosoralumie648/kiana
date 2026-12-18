//! Initiation and frozen planning of a governed Work.

use crate::work_engine::storage::WorkLease;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use crate::fleet::{AgentId, Fleet, FleetAuthority, FleetError, scope};
use crate::role_charter::{RoleCharter, RoleCharterError};
use crate::work_d0::intent::GoalContract;
use crate::work_d0::types::{ClauseId, WorkUid};
use crate::workflow::WorkflowError;
use serde::{Deserialize, Serialize};

use super::budget::BudgetLedger;
use super::change_control::ChangeRecord;
use super::{PlanRevision, WorkStrategy};

/// An acceptance criterion identified and tracked with the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EarsAcceptance {
    pub id: ClauseId,
    pub statement: String,
}

/// Approved interface signature and paths reserved from ordinary Work package writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenInterface {
    pub signature: String,
    /// Entire files or subtrees reserved from ordinary work package writes.
    pub protected_paths: Vec<String>,
}

/// Approved role interfaces tied to a specific plan revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenPlan {
    pub revision: PlanRevision,
    pub interfaces: BTreeMap<String, FrozenInterface>,
}

/// Goal, acceptance criteria, budget, and strategy for starting governed Work.
pub struct WorkInitiation {
    pub work: WorkUid,
    pub goal: GoalContract,
    pub acceptance: Vec<EarsAcceptance>,
    pub max_budget_usd: f64,
    pub strategy: WorkStrategy,
}

/// Governance phase that controls which Work operations are available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkPhase {
    Initiated,
    Planned,
    Executing,
    ChangeControl,
}

/// Work governance, authority, budget, or execution error.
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
    #[error("Work project storage: {0}")]
    Storage(#[from] std::io::Error),
}

/// The caller binds this actor to its authenticated principal before invoking a Work operation.
#[derive(Clone, Copy)]
pub enum WorkActor {
    MasterPm,
}

/// Shared state for governing a Work project and its Fleet.
#[derive(Clone)]
pub struct WorkProject(pub(super) Rc<Project>, Option<WorkStrategy>);

pub(crate) struct WeakWorkProject(Weak<Project>);

impl WeakWorkProject {
    pub(crate) fn upgrade(&self) -> Option<WorkProject> {
        self.0.upgrade().map(|project| WorkProject(project, None))
    }
}

pub(super) struct Project {
    pub(super) work: WorkUid,
    pub(super) fleet: Fleet,
    pub(super) authority: FleetAuthority,
    pub(super) strategy: WorkStrategy,
    pub(super) state: RefCell<ProjectState>,
    pub(super) pending_dispatches: Cell<usize>,
    persistence: RefCell<Option<ProjectPersistence>>,
}

struct ProjectPersistence {
    path: PathBuf,
    _lease: WorkLease,
}

impl ProjectPersistence {
    fn acquire(path: &Path) -> Result<Self, WorkProjectError> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let lease = crate::work_engine::storage::try_lease(&path.with_extension("lease"))?;
        Ok(Self {
            path: path.to_owned(),
            _lease: lease,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ProjectState {
    pub(super) goal: GoalContract,
    pub(super) acceptance: Vec<EarsAcceptance>,
    pub(super) phase: WorkPhase,
    pub(super) plan: Option<FrozenPlan>,
    pub(super) budget: BudgetLedger,
    #[serde(with = "super::snapshot::uuid_keys")]
    pub(super) agent_charters: BTreeMap<AgentId, RoleCharter>,
    pub(super) changes: BTreeMap<String, ChangeRecord>,
}

impl WorkProject {
    pub(crate) fn downgrade(&self) -> WeakWorkProject {
        WeakWorkProject(Rc::downgrade(&self.0))
    }

    /// Bind the existing Fleet and its authenticated root authority to the Work governance layer.
    pub fn new(
        fleet: Fleet,
        authority: FleetAuthority,
        initiation: WorkInitiation,
    ) -> Result<Self, WorkProjectError> {
        validate_initiation(&initiation, &authority)?;
        let budget = BudgetLedger::new(initiation.max_budget_usd, authority.rules.max_budget_usd)?;
        Ok(Self(
            Rc::new(Project {
                work: initiation.work,
                fleet,
                authority,
                strategy: initiation.strategy,
                persistence: RefCell::default(),
                pending_dispatches: Cell::default(),
                state: RefCell::new(ProjectState {
                    goal: initiation.goal,
                    acceptance: initiation.acceptance,
                    phase: WorkPhase::Initiated,
                    plan: None,
                    budget,
                    agent_charters: BTreeMap::new(),
                    changes: BTreeMap::new(),
                }),
            }),
            None,
        ))
    }

    pub(crate) fn work_uid(&self) -> &WorkUid {
        &self.0.work
    }

    /// Returns the Fleet used to execute Work packages.
    pub fn fleet(&self) -> Fleet {
        self.0.fleet.clone()
    }

    /// The workflow strategy is pinned to a run. All runs still share the
    /// project's original budget, plan, persistence lease and worker registry.
    pub(crate) fn for_workflow(mut self, strategy: WorkStrategy) -> Self {
        self.1 = Some(strategy);
        self
    }

    /// Returns the current run's strategy, or the project's initial strategy.
    pub fn strategy(&self) -> WorkStrategy {
        self.1.unwrap_or(self.0.strategy)
    }

    /// Returns the current phase of the Work.
    pub fn phase(&self) -> WorkPhase {
        self.0.state.borrow().phase
    }

    /// Returns the current goal contract.
    pub fn goal(&self) -> GoalContract {
        self.0.state.borrow().goal.clone()
    }

    /// Returns the acceptance criteria for the current plan.
    pub fn acceptance(&self) -> Vec<EarsAcceptance> {
        self.0.state.borrow().acceptance.clone()
    }

    /// Returns the frozen plan, when one is in effect.
    pub fn plan(&self) -> Option<FrozenPlan> {
        self.0.state.borrow().plan.clone()
    }

    /// Validates the proposed role interfaces and freezes them as a new plan revision.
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
        let mut draft = state.clone();
        draft.plan = Some(plan.clone());
        draft.phase = WorkPhase::Planned;
        self.persist(&draft)?;
        *state = draft;
        Ok(plan)
    }

    /// Returns the role charters bound to dispatched Fleet agents.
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

    pub(crate) fn bind_snapshot(&self, path: &Path) -> Result<(), WorkProjectError> {
        let mut persistence = self.0.persistence.borrow_mut();
        if persistence.as_ref().is_some_and(|bound| bound.path == path) {
            return Ok(());
        }
        if persistence.is_some() {
            return Err(blocked("Work already has a governed project snapshot"));
        }
        let lease = ProjectPersistence::acquire(path)?;
        if path.try_exists()? {
            return Err(blocked("Work already has a governed project snapshot"));
        }
        self.save(path, &self.0.state.borrow())?;
        *persistence = Some(lease);
        Ok(())
    }

    pub(crate) fn restore_snapshot(
        path: &Path,
        work: &WorkUid,
        fleet: Fleet,
        mut authority: FleetAuthority,
    ) -> Result<Self, WorkProjectError> {
        let lease = ProjectPersistence::acquire(path)?;
        let snapshot = super::snapshot::load(path, work, &authority.issuer)?;
        authority.rules.verification_checks.extend(
            snapshot
                .state
                .acceptance
                .iter()
                .map(|clause| clause.id.as_str().to_owned()),
        );
        let initiation = WorkInitiation {
            work: work.clone(),
            goal: snapshot.state.goal.clone(),
            acceptance: snapshot.state.acceptance.clone(),
            max_budget_usd: snapshot.state.budget.limit(),
            strategy: snapshot.strategy,
        };
        let project = Self::new(fleet, authority, initiation)?;
        *project.0.state.borrow_mut() = snapshot.state;
        *project.0.persistence.borrow_mut() = Some(lease);
        Ok(project)
    }

    pub(super) fn persist(&self, state: &ProjectState) -> Result<(), WorkProjectError> {
        if let Some(bound) = self.0.persistence.borrow().as_ref() {
            self.save(&bound.path, state)?;
        }
        Ok(())
    }

    fn save(&self, path: &Path, state: &ProjectState) -> Result<(), WorkProjectError> {
        super::snapshot::save(
            path,
            &self.0.work,
            &self.0.authority.issuer,
            self.0.strategy,
            state,
        )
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
