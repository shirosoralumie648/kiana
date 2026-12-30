//! Local execution and live editing of declarative workflow graphs.

pub(crate) mod batch;
mod definition;
mod execute;
mod expression;
mod fleet_host;
mod graph;
mod host;
mod patch;
mod run;
mod run_state;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointError;
use thiserror::Error;

pub use definition::{Outcome, WorkflowDefinition};
pub use fleet_host::FleetWorkflowHost;
pub use host::{
    AgentInvocation, AgentRecovery, CommandInvocation, CommandOutput, CommandStep, FleetReview,
    FleetStep, WorkflowHost, current_workflow_operation_id,
};
pub(crate) use host::{CommandProof, check_schema, mark_workflow_may_write, with_cancel};
pub use patch::{GraphEdit, NodePatch};
pub(crate) use run::WeakWorkflowRun;
pub use run::{
    GateDecision, GateRequest, GateTarget, WorkflowEvent, WorkflowRun, WorkflowSnapshot,
    WorkflowStatus,
};

/// Invalid definitions, execution or state failures, and persistence errors.
#[derive(Debug, Error)]
pub enum WorkflowError {
    #[error("invalid workflow: {0}")]
    Definition(String),
    #[error("workflow boundary: {0}")]
    Boundary(String),
    #[error("workflow state: {0}")]
    State(String),
    #[error("workflow expression: {0}")]
    Expression(String),
    #[error("node {node_id}: {message}")]
    Execution { node_id: String, message: String },
    #[error("workflow checkpoint: {0}")]
    Checkpoint(#[from] WorkflowCheckpointError),
    #[error("cannot read workflow: {0}")]
    Io(#[from] std::io::Error),
}
