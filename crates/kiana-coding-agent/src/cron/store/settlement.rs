use serde::{Deserialize, Serialize};

/// Version 1 settles a dispatched job. Version 2 records an undispatched return.
/// Read existing records in place: never convert a legacy cancellation into a return.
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

impl ExecutionSettlement {
    pub(in crate::cron) fn undispatched(job_version: u64) -> Self {
        Self {
            version: Some(2),
            job_version: Some(job_version),
            dispatched_at: None,
            one_shot: None,
            finish: None,
        }
    }

    pub(in crate::cron) fn is_undispatched(&self, current_version: u64) -> bool {
        self.job_version.is_some_and(|version| {
            version <= current_version && *self == Self::undispatched(version)
        })
    }
}
