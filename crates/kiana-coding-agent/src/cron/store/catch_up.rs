//! Versioned opt-in recovery state for calendar and fixed-grid schedules.
use serde::{Deserialize, Serialize};

use crate::cron::schedule::ScheduleSpec;

/// Action selected for a missed grid slot, retaining unfamiliar modes verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatchUpMode {
    /// Record the miss and resume at the next grid slot.
    Skip,
    /// Run one missed slot with the user's stated reason.
    Once,
    /// A newer writer supplied an unrecognized mode.
    Unknown(String),
}

impl Serialize for CatchUpMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Skip => "skip",
            Self::Once => "once",
            Self::Unknown(value) => value,
        })
    }
}

impl<'de> Deserialize<'de> for CatchUpMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Ok(match value.as_str() {
            "skip" => Self::Skip,
            "once" => Self::Once,
            _ => Self::Unknown(value),
        })
    }
}

/// Policy and provenance persisted with the job and its pending reservation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpV1 {
    /// Format version; unrecognized versions must not dispatch.
    pub version: u8,
    /// Rule and timezone used to establish the trusted anchor.
    pub schedule: ScheduleSpec,
    /// Configured timezone at anchor creation.
    pub timezone: String,
    /// User-selected handling of missed slots.
    pub mode: CatchUpMode,
    /// User's reason for choosing a catch-up run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Proven original grid slot corresponding to next_run_at.
    pub next_original: Option<i64>,
    /// Proven original slot held by pending_slot.
    pub pending_original: Option<i64>,
    /// Pending reservation explicitly authorized to run after grace.
    #[serde(default)]
    pub pending_catch_up: bool,
    /// Unrecognized fields are retained when older code saves the record.
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Auditable schedule identity attached to an execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledOriginV1 {
    /// Format version.
    pub version: u8,
    /// Original scheduled Unix second.
    pub slot: i64,
    /// Whether this is an explicitly authorized catch-up.
    pub catch_up: bool,
    /// User's reason for catch-up, if applicable.
    pub reason: Option<String>,
}

pub(super) fn is_unknown(job: Option<&super::CronJob>) -> bool {
    job.and_then(|job| job.catch_up.as_ref())
        .is_some_and(|policy| {
            policy.version != 1
                || matches!(&policy.mode, CatchUpMode::Unknown(_))
                || !policy.extra.is_empty()
        })
}

pub(super) fn reanchor(job: &mut super::CronJob, schedule: &super::CompiledSchedule) {
    if !matches!(
        schedule,
        super::CompiledSchedule::Cron { .. } | super::CompiledSchedule::Every { .. }
    ) {
        job.catch_up = None;
        return;
    }
    if let Some(policy) = &mut job.catch_up {
        policy.schedule = job.schedule.clone();
        policy.timezone = job.timezone.clone();
        policy.next_original = job.next_run_at;
        policy.pending_original = None;
        policy.pending_catch_up = false;
    }
}

/// Establish a new, future grid anchor after the user reviews a specific job version.
pub(super) fn configure<S: super::CronStore + ?Sized>(
    store: &S,
    id: &str,
    expected: u64,
    mode: CatchUpMode,
    reason: Option<String>,
    now: i64,
) -> Result<bool, super::CronError> {
    use super::CronError;
    use crate::cron::schedule::CompiledSchedule;
    let Some(mut job) = store.get_job(id)? else {
        return Err(CronError::JobNotFound(id.to_string()));
    };
    if job.version != expected {
        return Ok(false);
    }
    if job.catch_up.as_ref().is_some_and(|policy| {
        policy.version != 1
            || matches!(&policy.mode, CatchUpMode::Unknown(_))
            || !policy.extra.is_empty()
    }) {
        return Err(CronError::InvalidJob(
            "unknown policy format; review with a compatible version".into(),
        ));
    }
    if !store.supports_fenced_execution_start() || !job.enabled || job.pending_slot.is_some() {
        return Err(CronError::InvalidJob(
            "job must be enabled and have no pending reservation; store must support fencing"
                .into(),
        ));
    }
    if store
        .list_executions()?
        .iter()
        .any(|e| e.job_id == id && e.status.is_active())
    {
        return Err(CronError::InvalidJob("job has an active execution".into()));
    }
    if matches!(&mode, CatchUpMode::Unknown(_)) {
        return Err(CronError::InvalidJob("unknown catch-up mode".into()));
    }
    if mode == CatchUpMode::Once && reason.as_ref().is_none_or(|r| r.trim().is_empty()) {
        return Err(CronError::InvalidJob("catch-up requires a reason".into()));
    }
    let compiled = job.compile()?;
    if !matches!(
        compiled,
        CompiledSchedule::Cron { .. } | CompiledSchedule::Every { .. }
    ) {
        return Err(CronError::InvalidJob(
            "policy only supports cron and every schedules".into(),
        ));
    }
    let Some(next) = compiled.initial_next(now) else {
        return Err(CronError::InvalidJob("no future grid slot".into()));
    };
    job.next_run_at = Some(next);
    job.local_schedule = job.local_snapshot(&compiled);
    job.catch_up = Some(CatchUpV1 {
        version: 1,
        schedule: job.schedule.clone(),
        timezone: job.timezone.clone(),
        mode,
        reason,
        next_original: Some(next),
        pending_original: None,
        pending_catch_up: false,
        extra: Default::default(),
    });
    Ok(store.compare_and_swap_job(expected, &job)?)
}
