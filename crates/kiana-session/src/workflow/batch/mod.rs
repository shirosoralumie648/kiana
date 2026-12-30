//! Batch read-only document processing with per-item persistence and recovery.

mod accounting;
mod claim;
mod command;
mod fleet_worker;
mod manifest;
mod run;
mod store;
mod store_confirmation;
mod store_export;
mod store_migration;
mod store_review;
mod worker;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

use thiserror::Error;

pub use claim::BatchClaim;
pub use command::{
    export_to_path, format_preview, format_recheck, format_run_report, format_status, parse_limits,
    parse_run_options,
};
pub use fleet_worker::FleetBatchWorker;
pub use manifest::import_manifest;
pub use run::{BatchControl, BatchRun, RunMode};
pub use store::BatchStore;
pub(crate) use store_review::VerifiedBill;

/// Invalid manifests, inconsistent stored state, and storage failures.
#[derive(Debug, Error)]
pub enum BatchError {
    #[error("invalid batch manifest: {0}")]
    Manifest(String),
    #[error("invalid batch state: {0}")]
    State(String),
    #[error("batch storage: {0}")]
    Io(#[from] std::io::Error),
}
