//! Batch item worker contract and output types.

use std::path::PathBuf;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::store::{BatchCitation, BatchReceipt};

/// One manifest row handed to a worker.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchItem {
    pub index: usize,
    pub id: String,
    pub source: String,
    pub source_path: PathBuf,
    pub task: String,
    pub source_version: String,
    pub task_version: String,
    pub input_version: String,
}

/// Result of one successful worker attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchWorkOutput {
    pub result: Value,
    pub citations: Vec<BatchCitation>,
    pub receipt: BatchReceipt,
    /// SHA of a single verified source version sent to the model, if known.
    pub observed_source_version: Option<String>,
}

/// Failure of one worker attempt, optionally with a receipt for accounting.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchWorkerError {
    pub message: String,
    pub receipt: Option<BatchReceipt>,
    pub external_write: bool,
    /// The attempt ended without a usable delivery and requires human review.
    pub delivery_uncertain: bool,
    /// Citations returned alongside an incomplete delivery.
    pub citations: Vec<BatchCitation>,
    /// Trusted in-process accounting snapshot for an unfinished attempt.
    pub partial_accounting: Option<super::store::BatchPartialAccounting>,
    /// Proven host failure before dispatch; never use for uncertain outcomes.
    pub no_dispatch: Option<super::store::BatchNoDispatchSource>,
}

impl BatchWorkerError {
    /// Creates a failure without an external write or receipt.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            receipt: None,
            external_write: false,
            delivery_uncertain: false,
            citations: Vec::new(),
            partial_accounting: None,
            no_dispatch: None,
        }
    }

    pub(super) fn before_dispatch(
        message: impl Into<String>,
        source: super::store::BatchNoDispatchSource,
    ) -> Self {
        let mut error = Self::new(message);
        error.no_dispatch = Some(source);
        error
    }
}

/// Runs one read-only batch item. Implementations must not write files.
#[allow(clippy::double_must_use)] // async_trait adds must_use to the boxed future.
#[async_trait::async_trait(?Send)]
pub trait BatchWorker {
    async fn run(
        &self,
        item: &BatchItem,
        cancel: &CancellationToken,
    ) -> Result<BatchWorkOutput, BatchWorkerError>;
}
