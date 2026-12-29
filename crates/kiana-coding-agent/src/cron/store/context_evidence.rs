//! Versioned, metadata-only evidence of selected session material.

use serde::{Deserialize, Serialize};

/// Versioned evidence of session material used by one execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextEvidence {
    /// Evidence schema version.
    pub version: u8,
    /// Metadata only; never session contents or local paths.
    pub report: serde_json::Value,
}
