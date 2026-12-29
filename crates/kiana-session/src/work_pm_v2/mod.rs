//! Governance and authority used by the Work workflow host.

pub mod host_authority;
pub mod notes;
pub mod peek;
pub mod roles;
pub mod skill_card;
pub mod skill_trust;
pub mod terminal_compare;

mod budget;
mod change_control;
mod dispatch;
mod native_budget;
mod project;
mod snapshot;
mod ultra_work;
mod workflow_dispatch;

pub use crate::work_d0::PlanRevision;
pub use budget::WorkBudgetStatus;
pub use change_control::{
    ChangeApproval, ChangeOrigin, ChangeProposal, ChangeRecord, ChangeRequest, ChangeStatus,
};
#[doc(hidden)]
pub use dispatch::ActiveFleetAgents;
pub use dispatch::WorkPackage;
pub(crate) use project::WeakWorkProject;
pub use project::{
    EarsAcceptance, FrozenInterface, FrozenPlan, WorkActor, WorkInitiation, WorkPhase, WorkProject,
    WorkProjectError,
};
pub use ultra_work::WorkStrategy;
#[doc(hidden)]
pub use ultra_work::{DecisionCard, Exploration, ExplorationEvidence, ReviewedExplorations};
#[cfg(feature = "eval-review")]
pub use ultra_work::{ReviewFixture, ReviewTrialFailure};
#[doc(hidden)]
pub use workflow_dispatch::WorkWorkflowHost;
pub use workflow_dispatch::WorkWorkflowRequest;
