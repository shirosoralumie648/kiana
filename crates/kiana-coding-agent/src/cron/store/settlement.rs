use serde::{Deserialize, Serialize};

/// Versioned evidence needed to apply a terminal dispatch to its original job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionSettlement {
    /// Settlement schema version; unknown versions must not be applied.
    #[serde(default)]
    pub version: Option<u8>,
    /// Job version fenced when execution started.
    #[serde(default)]
    pub job_version: Option<u64>,
    /// Time at which dispatch was claimed.
    #[serde(default)]
    pub dispatched_at: Option<i64>,
    /// Whether the claimed schedule was a one-shot.
    #[serde(default)]
    pub one_shot: Option<bool>,
    /// Explicit script finish decision (not inferred from outcome text).
    #[serde(default)]
    pub finish: Option<bool>,
}
