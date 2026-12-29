//! Versioned schedule history, committed together with the job under the same CAS.
use super::*;

/// Keep a bounded number of revisions per task.
pub(super) const MAX_HISTORY_REVISIONS: usize = 4096;

/// Versioned schedule history; absent on an unconverted legacy job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleHistoryV1 {
    /// Format version.
    pub version: u8,
    /// First revision of the current continuous coverage.
    #[serde(default)]
    pub coverage_start: usize,
    /// Earliest timestamp after a clock regression at which coverage is reliable.
    #[serde(default)]
    pub coverage_floor: Option<i64>,
    /// Latest wall-clock value observed while saving the job.
    #[serde(default)]
    pub last_observed_at: Option<i64>,
    /// Sequence of the first retained revision.
    #[serde(default)]
    pub base_sequence: u64,
    /// Job version most recently observed by this writer.
    #[serde(default)]
    pub observed_job_version: u64,
    /// Next revision sequence; detects partial history removal.
    #[serde(default)]
    pub next_sequence: u64,
    /// Ordered effective revisions, beginning at the first observed write.
    pub revisions: Vec<ScheduleRevision>,
}

/// Minimal state needed to explain the arrangement after a successful write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRevision {
    /// Contiguous revision sequence.
    pub sequence: u64,
    /// Effective Unix time in seconds.
    pub effective_at: i64,
    /// Upper bound observed after the commit; absent when confirmation failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<i64>,
    /// Persisted job version.
    pub job_version: u64,
    /// Rule in effect.
    pub schedule: ScheduleSpec,
    /// User-configured timezone.
    pub timezone: String,
    /// Whether the arrangement was enabled.
    pub enabled: bool,
    /// Lifecycle state distinguishes completed and failed jobs from pauses.
    #[serde(default)]
    pub status: CronJobStatus,
    /// Deadline attached to the arrangement.
    #[serde(default)]
    pub deadline: Option<i64>,
    /// Run limit; historical consumption may be unknown.
    #[serde(default)]
    pub max_runs: Option<u64>,
    /// First slot where the scheduler has a known anchor.
    pub first_slot: Option<i64>,
}

pub(super) fn valid_history(history: &ScheduleHistoryV1) -> bool {
    history.version == 1
        && history.revisions.len() <= MAX_HISTORY_REVISIONS
        && history.coverage_start <= history.revisions.len()
        && history
            .base_sequence
            .checked_add(history.revisions.len() as u64)
            == Some(history.next_sequence)
        && history.revisions.iter().enumerate().all(|(i, r)| {
            history.base_sequence.checked_add(i as u64) == Some(r.sequence)
                && r.confirmed_at.is_none_or(|upper| upper >= r.effective_at)
        })
}

fn current_matches(job: &CronJob, history: &ScheduleHistoryV1) -> bool {
    let Some(last) = history.revisions.last() else {
        return false;
    };
    history.observed_job_version == job.version
        && last.schedule == job.schedule
        && last.timezone == job.timezone
        && last.enabled == job.enabled
        && last.status == job.status
        && last.deadline == job.deadline
        && last.max_runs == job.max_runs
        && last.first_slot == job.next_run_at
}

fn trim_history(history: &mut ScheduleHistoryV1) {
    let excess = history
        .revisions
        .len()
        .saturating_sub(MAX_HISTORY_REVISIONS);
    if excess > 0 {
        history.revisions.drain(..excess);
        history.coverage_start = history.coverage_start.saturating_sub(excess);
        history.base_sequence += excess as u64;
    }
}

fn confirm_history(history: &mut ScheduleHistoryV1, now: i64) -> bool {
    if !valid_history(history) || history.last_observed_at.is_some_and(|last| now < last) {
        return false;
    }
    let mut changed = false;
    for revision in &mut history.revisions[history.coverage_start..] {
        if revision.confirmed_at.is_none() && now >= revision.effective_at {
            revision.confirmed_at = Some(now);
            changed = true;
        }
    }
    if changed {
        history.last_observed_at = Some(now);
    }
    changed
}

/// Called only after a prior atomic job write has completed.
pub(super) fn confirm_revisions(job: &mut CronJob, now: i64) -> bool {
    job.schedule_history
        .as_mut()
        .is_some_and(|history| confirm_history(history, now))
}

pub(super) fn record_revision(saved: &mut CronJob, previous: Option<&CronJob>, now: i64) {
    // The stored copy, not the caller's possibly stale or modified copy, owns history.
    let mut history = previous.and_then(|old| old.schedule_history.clone());
    let changed = previous.is_none_or(|old| {
        old.schedule != saved.schedule
            || old.timezone != saved.timezone
            || old.enabled != saved.enabled
            || old.status != saved.status
            || old.deadline != saved.deadline
            || old.max_runs != saved.max_runs
            || old.next_run_at != saved.next_run_at
    });
    // A future or unknown-format ledger is retained verbatim, never rewritten as v1.
    if history.as_ref().is_some_and(|h| h.version != 1) {
        saved.schedule_history = history;
        return;
    }
    // A writer that does not maintain this history may have changed the job
    // without recording when it happened. Start a new coverage segment.
    if let (Some(old), Some(existing)) = (previous, &mut history)
        && !current_matches(old, existing)
    {
        existing.coverage_start = existing.revisions.len();
        existing.coverage_floor = Some(now).max(existing.coverage_floor);
    }
    if history
        .as_ref()
        .and_then(|h| {
            h.last_observed_at
                .or_else(|| h.revisions.last().map(|r| r.effective_at))
        })
        .is_some_and(|last| last > now)
    {
        // Clock went backwards: do not imply that the intervening history is reliable.
        if let Some(existing) = &mut history {
            existing.coverage_floor = existing
                .last_observed_at
                .or_else(|| existing.revisions.last().map(|r| r.effective_at))
                .max(existing.coverage_floor);
            existing.coverage_start = existing.revisions.len();
        }
    }
    if let Some(existing) = &mut history {
        confirm_history(existing, now);
    }
    let needs_revision = changed
        || history
            .as_ref()
            .is_none_or(|h| h.revisions.len() == h.coverage_start);
    if needs_revision {
        let revision = ScheduleRevision {
            sequence: history.as_ref().map_or(0, |h| h.next_sequence),
            effective_at: now,
            confirmed_at: None,
            job_version: saved.version,
            schedule: saved.schedule.clone(),
            timezone: saved.timezone.clone(),
            enabled: saved.enabled,
            status: saved.status,
            deadline: saved.deadline,
            max_runs: saved.max_runs,
            first_slot: saved.next_run_at,
        };
        history
            .get_or_insert_with(|| ScheduleHistoryV1 {
                version: 1,
                coverage_start: 0,
                coverage_floor: None,
                last_observed_at: None,
                base_sequence: 0,
                observed_job_version: saved.version,
                next_sequence: 0,
                revisions: Vec::new(),
            })
            .revisions
            .push(revision);
        if let Some(history) = &mut history {
            history.next_sequence += 1;
            trim_history(history);
        }
    }
    if let Some(history) = &mut history {
        history.observed_job_version = saved.version;
        history.last_observed_at = Some(now);
    }
    saved.schedule_history = history;
}

/// A read-only comparison over one half-open interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryInterval {
    /// Inclusive interval start.
    pub start: i64,
    /// Exclusive interval end.
    pub end: i64,
    /// The arrangement, when known.
    pub revision: Option<ScheduleRevision>,
    /// Whether slots can be reliably enumerated.
    pub reliable: bool,
    /// Planned slots with any execution records observed for the slot.
    pub slots: Vec<(i64, Vec<CronExecution>)>,
}

/// Invalid query or unsupported historical data.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    /// The requested range is empty or reversed.
    #[error("invalid history interval")]
    InvalidInterval,
    /// History cannot be interpreted safely.
    #[error("schedule history is out of order")]
    OutOfOrder,
    /// Stored rule cannot be compiled.
    #[error("invalid stored schedule")]
    InvalidSchedule,
    /// Requested range exceeds the query limit.
    #[error("history interval exceeds slot limit")]
    TooManySlots,
}

/// Compare stored rules and execution records without modifying either ledger.
/// Local time is deliberately unknown because a fixed-offset snapshot cannot
/// prove that the machine's timezone remained unchanged between observations.
pub fn query_history(
    job: &CronJob,
    executions: &[CronExecution],
    start: i64,
    end: i64,
    observed_now: i64,
) -> Result<Vec<HistoryInterval>, HistoryError> {
    if start >= end || end > observed_now {
        return Err(HistoryError::InvalidInterval);
    }
    let Some(history) = &job.schedule_history else {
        return Ok(vec![HistoryInterval {
            start,
            end,
            revision: None,
            reliable: false,
            slots: Vec::new(),
        }]);
    };
    if !valid_history(history)
        || !current_matches(job, history)
        || history.coverage_start >= history.revisions.len()
        || history
            .last_observed_at
            .is_some_and(|last| last > observed_now)
    {
        return Ok(vec![HistoryInterval {
            start,
            end,
            revision: None,
            reliable: false,
            slots: Vec::new(),
        }]);
    }
    let revisions = &history.revisions[history.coverage_start..];
    if revisions
        .windows(2)
        .any(|w| w[0].effective_at > w[1].effective_at)
    {
        return Err(HistoryError::OutOfOrder);
    }
    let mut executions_by_slot: std::collections::BTreeMap<i64, Vec<CronExecution>> =
        std::collections::BTreeMap::new();
    for execution in executions.iter().filter(|execution| {
        execution.job_id == job.id && execution.slot >= start && execution.slot < end
    }) {
        executions_by_slot
            .entry(execution.slot)
            .or_default()
            .push(execution.clone());
    }
    let mut output = Vec::new();
    let coverage = revisions[0]
        .effective_at
        .max(history.coverage_floor.unwrap_or(i64::MIN));
    if start < coverage {
        output.push(HistoryInterval {
            start,
            end: end.min(coverage),
            revision: None,
            reliable: false,
            slots: Vec::new(),
        });
    }
    for (index, revision) in revisions.iter().enumerate() {
        let mut from = start.max(coverage).max(revision.effective_at);
        let until = end.min(
            revisions
                .get(index + 1)
                .map_or(end, |next| next.effective_at),
        );
        if from >= until {
            continue;
        }
        // The lower bound was sampled before commit; confirmation is sampled
        // only after that commit. Every intersecting second is uncertain.
        let mut unknown_until = revision
            .confirmed_at
            .unwrap_or(observed_now)
            .saturating_add(1);
        if history.coverage_floor == Some(coverage) {
            unknown_until = unknown_until.max(coverage.saturating_add(1));
        }
        if from < unknown_until {
            let boundary_end = unknown_until.min(until);
            output.push(HistoryInterval {
                start: from,
                end: boundary_end,
                revision: None,
                reliable: false,
                slots: Vec::new(),
            });
            from = boundary_end;
            if from >= until {
                continue;
            }
        }
        let mut segment = HistoryInterval {
            start: from,
            end: until,
            revision: Some(revision.clone()),
            reliable: true,
            slots: Vec::new(),
        };
        populate_segment(&mut segment, revision, &executions_by_slot)?;
        output.push(segment);
    }
    Ok(output)
}

fn populate_segment(
    segment: &mut HistoryInterval,
    revision: &ScheduleRevision,
    executions_by_slot: &std::collections::BTreeMap<i64, Vec<CronExecution>>,
) -> Result<(), HistoryError> {
    if revision.enabled {
        if revision.timezone.trim().eq_ignore_ascii_case("local")
            || revision.max_runs.is_some()
            || revision.deadline.is_some()
        {
            segment.reliable = false;
        } else {
            let compiled = CompiledSchedule::from_spec(&revision.schedule, &revision.timezone)
                .map_err(|_| HistoryError::InvalidSchedule)?;
            let mut slot = revision.first_slot;
            let mut steps = 0usize;
            while let Some(at) = slot {
                if at >= segment.end {
                    break;
                }
                steps += 1;
                if steps > 100_000 {
                    return Err(HistoryError::TooManySlots);
                }
                if at >= segment.start {
                    let matches = executions_by_slot.get(&at).cloned().unwrap_or_default();
                    segment.slots.push((at, matches));
                }
                slot = compiled.next_after(at).filter(|next| *next > at);
            }
            if revision.first_slot.is_none() {
                segment.reliable = false;
            }
        }
    }

    Ok(())
}
