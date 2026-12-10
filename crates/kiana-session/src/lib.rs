//! Session orchestration for Kiana hosts, the CLI, and interactive clients.
//!
//! [`AgentSession`] drives prompts and tool calls, dispatches extension events,
//! and coordinates persistence, compaction, and retries. [`AgentSessionRuntime`]
//! creates, replaces, forks, and imports active sessions. [`sdk`] builds sessions
//! from the workspace-bound services in [`agent_session_services`].
//!
//! [`work_engine::WorkEngine`] exposes session-scoped Work operations, including
//! ledger access, Work focus, and delegation. [`fleet`] executes delegated roles
//! with scoped authority and shared task state. [`workflow`] runs declarative
//! graphs with checkpoints and human gates. [`work_pm_v2`] adds planning,
//! budgets, change control, and recovery state for governed Work.
//!
//! [`memory_wiring`] connects session activity to Memory and [`memory_admin`]
//! supplies administrative operations. [`approval_broker`] records approval
//! requests and decisions and connects them to waiting tool calls.
//! [`verification`] supports independent verification of completed changes.
//! [`doctor`] reports runtime, configuration, and environment diagnostics.
//!
//! The agent core provides the model and tool loop. The session core owns the
//! storage format and writer leases. Hosts supply presentation and transport.
//! Extension loading and local orchestration use a Tokio `LocalSet`.
pub mod acceptance;
pub mod agent_definition;
pub mod agent_session;
pub mod agent_session_runtime;
pub mod agent_session_services;
pub mod approval_broker;
pub mod background;
pub mod checkpoint;
pub mod cockpit_projection;
pub mod command_registry;
pub mod context_command;
pub mod context_shadow;
pub mod continuity;
pub mod doctor;
pub(crate) mod durable_store;
pub mod execution;
#[cfg(feature = "tui")]
pub mod export_adapter;
pub mod fleet;
pub mod index;
pub mod integrations;
pub mod logging_bridge;
pub mod memory_admin;
pub mod memory_config;
pub use agent_session::memory_dream;
pub mod memory_wiring;
pub mod panel_commands;
mod permission_audit;
mod process_identity;
pub mod readonly_commands;
pub mod receipt;
pub mod role_charter;
pub mod sdk;
pub mod subagent;
pub mod verification;
pub mod work_context;
pub mod work_d0;
pub mod work_engine;
pub mod work_ops;
pub mod work_pm_v2;
pub mod workflow;
mod workspace_confinement;

// crate 根再导出面（`core/index.ts` 的会话层符号）。
pub use index::*;
pub use memory_admin::{AuditRecord, MemoryScope};

pub use agent_session::PendingMessageKind as QueuedDeliveryMode;

/// A drained user message with the content needed to restore it in an editor.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedUserEntry {
    pub id: String,
    pub text: String,
    pub images: Vec<kiana_ai::types::ImageContent>,
    pub mode: QueuedDeliveryMode,
}

pub type QueuedUserMessageSnapshot = QueuedUserEntry;

pub use agent_session::recovery_protocol::{
    AppliedRecovery, RecoveryEngine, RecoveryError, RecoveryReport, RecoveryTrigger,
};
pub use subagent::work_store::{ReconciliationFact, ReconciliationResolution};
