//! Follow-up CI evidence for a user-marked intermittent failure.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// The host binds this user-created mark to the accepted Work Run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecurrenceMark {
    pub candidate: String,
    pub test_id: String,
    pub environment: String,
    /// Exact structured fingerprint issued by the selected CI source.
    pub original_error: String,
    pub source: String,
    /// The accepted Run's observation boundary, in Unix milliseconds.
    pub starts_at_ms: i64,
    /// Inclusive end of the observation window, in Unix milliseconds.
    pub ends_at_ms: i64,
    /// User-selected comparable passes. This module supplies no default.
    pub required_passes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CiOutcome {
    Passed,
    Failed { fingerprint: String },
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CiObservation {
    pub source: String,
    /// Stable identity from the designated source, reused on re-import.
    pub observation_id: String,
    /// Shared by every attempt of the same CI execution, including retries.
    /// This is a counting boundary, not a claim of statistical independence.
    pub execution_group: String,
    pub candidate: String,
    pub test_id: String,
    pub environment: String,
    pub finished_at_ms: i64,
    /// Stable CI receipt reference, shared by re-exports of the same artifact.
    pub receipt: String,
    /// The source identified the execution as reusing a cached result.
    pub cached: bool,
    pub outcome: CiOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecurrenceError {
    InvalidMark,
    InvalidObservation(String),
    ConflictingObservation { source: String, id: String },
}

impl fmt::Display for RecurrenceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMark => out.write_str("invalid recurrence observation scope or window"),
            Self::InvalidObservation(id) => write!(out, "invalid CI observation {id:?}"),
            Self::ConflictingObservation { source, id } => {
                write!(out, "conflicting CI observation {id:?} from {source:?}")
            }
        }
    }
}

impl std::error::Error for RecurrenceError {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub inserted: usize,
    pub duplicates: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecurrenceStatus {
    Observing,
    /// The sample target is met within the stated window. A later recurrence still wins.
    ObservationTargetMet,
    ExpiredInsufficientSamples,
    Recurred,
}

impl RecurrenceStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Observing => "继续观察",
            Self::ObservationTargetMet => "观察期内未复发",
            Self::ExpiredInsufficientSamples => "观察到期，样本不足",
            Self::Recurred => "原错误已复发",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CiEvidence {
    pub observation_id: String,
    pub execution_group: String,
    pub finished_at_ms: i64,
    pub receipt: String,
}

impl From<&CiObservation> for CiEvidence {
    fn from(observation: &CiObservation) -> Self {
        Self {
            observation_id: observation.observation_id.clone(),
            execution_group: observation.execution_group.clone(),
            finished_at_ms: observation.finished_at_ms,
            receipt: observation.receipt.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exclusion {
    OtherSource,
    OtherTest,
    OtherCandidate,
    OtherEnvironment,
    OutsideWindow,
    Cached,
    Skipped,
    OtherFailure,
    DuplicateExecution,
    ExecutionWithRecurrence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceSummary {
    pub mark: RecurrenceMark,
    pub status: RecurrenceStatus,
    pub window_ended: bool,
    pub comparable_passes: usize,
    pub pass_evidence: Vec<CiEvidence>,
    pub first_recurrence: Option<CiEvidence>,
    pub excluded: BTreeMap<Exclusion, usize>,
}

/// Serializable observation record. Display summaries are derived from raw receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceWatch {
    mark: RecurrenceMark,
    // An observation ID is unique within a source, not across CI systems.
    observations: BTreeMap<String, BTreeMap<String, CiObservation>>,
}

impl RecurrenceWatch {
    pub fn new(mark: RecurrenceMark) -> Result<Self, RecurrenceError> {
        if [
            &mark.candidate,
            &mark.test_id,
            &mark.environment,
            &mark.original_error,
            &mark.source,
        ]
        .into_iter()
        .any(|value| value.trim().is_empty())
            || mark.starts_at_ms < 0
            || mark.ends_at_ms <= mark.starts_at_ms
            || mark.required_passes == 0
        {
            return Err(RecurrenceError::InvalidMark);
        }
        Ok(Self {
            mark,
            observations: BTreeMap::new(),
        })
    }

    pub fn mark(&self) -> &RecurrenceMark {
        &self.mark
    }

    /// Import finalized records atomically. The owner and CI source adapter are
    /// authenticated by the host before calling this method.
    pub fn import(
        &mut self,
        observations: impl IntoIterator<Item = CiObservation>,
        now_ms: i64,
    ) -> Result<ImportSummary, RecurrenceError> {
        let mut pending = BTreeMap::<(String, String), CiObservation>::new();
        let mut summary = ImportSummary::default();
        for observation in observations {
            if [
                &observation.source,
                &observation.observation_id,
                &observation.execution_group,
                &observation.candidate,
                &observation.test_id,
                &observation.environment,
                &observation.receipt,
            ]
            .into_iter()
            .any(|value| value.trim().is_empty())
                || observation.finished_at_ms < 0
                || observation.finished_at_ms > now_ms
                || matches!(&observation.outcome, CiOutcome::Failed { fingerprint } if fingerprint.trim().is_empty())
            {
                return Err(RecurrenceError::InvalidObservation(
                    observation.observation_id,
                ));
            }
            let key = (
                observation.source.clone(),
                observation.observation_id.clone(),
            );
            let existing = pending.get(&key).or_else(|| {
                self.observations
                    .get(&observation.source)?
                    .get(&observation.observation_id)
            });
            if let Some(existing) = existing {
                if existing != &observation {
                    return Err(RecurrenceError::ConflictingObservation {
                        source: observation.source,
                        id: observation.observation_id,
                    });
                }
                summary.duplicates += 1;
            } else {
                pending.insert(key, observation);
            }
        }
        summary.inserted = pending.len();
        for ((source, id), observation) in pending {
            self.observations
                .entry(source)
                .or_default()
                .insert(id, observation);
        }
        Ok(summary)
    }

    fn scope_exclusion(&self, observation: &CiObservation, now_ms: i64) -> Option<Exclusion> {
        if observation.source != self.mark.source {
            Some(Exclusion::OtherSource)
        } else if observation.test_id != self.mark.test_id {
            Some(Exclusion::OtherTest)
        } else if observation.candidate != self.mark.candidate {
            Some(Exclusion::OtherCandidate)
        } else if observation.environment != self.mark.environment {
            Some(Exclusion::OtherEnvironment)
        } else if observation.finished_at_ms <= self.mark.starts_at_ms
            || observation.finished_at_ms > self.mark.ends_at_ms
            || observation.finished_at_ms > now_ms
        {
            Some(Exclusion::OutsideWindow)
        } else if observation.cached {
            Some(Exclusion::Cached)
        } else {
            None
        }
    }

    /// Reproduce the evidence view as of a supplied time. Late imports of
    /// in-window receipts contribute once they are recorded.
    pub fn summary(&self, now_ms: i64) -> RecurrenceSummary {
        let mut observations: Vec<_> = self
            .observations
            .values()
            .flat_map(BTreeMap::values)
            .collect();
        observations.sort_unstable_by(|left, right| {
            (left.finished_at_ms, &left.source, &left.observation_id).cmp(&(
                right.finished_at_ms,
                &right.source,
                &right.observation_id,
            ))
        });

        let mut first_recurrence = None;
        let mut excluded = BTreeMap::new();
        let mut comparable = Vec::new();
        for observation in observations {
            let exclusion = self.scope_exclusion(observation, now_ms).or_else(|| {
                match &observation.outcome {
                    CiOutcome::Passed => {}
                    CiOutcome::Failed { fingerprint }
                        if fingerprint == &self.mark.original_error =>
                    {
                        first_recurrence.get_or_insert_with(|| CiEvidence::from(observation));
                    }
                    CiOutcome::Failed { .. } => return Some(Exclusion::OtherFailure),
                    CiOutcome::Skipped => return Some(Exclusion::Skipped),
                }
                comparable.push(observation);
                None
            });
            if let Some(exclusion) = exclusion {
                *excluded.entry(exclusion).or_insert(0) += 1;
            }
        }

        let groups = execution_groups(&comparable);
        let failed: BTreeSet<_> = groups
            .iter()
            .zip(&comparable)
            .filter_map(|(group, observation)| {
                matches!(observation.outcome, CiOutcome::Failed { .. }).then_some(*group)
            })
            .collect();
        let mut counted = BTreeSet::new();
        let mut pass_evidence = Vec::new();
        for (group, observation) in groups.into_iter().zip(comparable) {
            if !matches!(observation.outcome, CiOutcome::Passed) {
                continue;
            }
            let exclusion = if failed.contains(&group) {
                Exclusion::ExecutionWithRecurrence
            } else if !counted.insert(group) {
                Exclusion::DuplicateExecution
            } else {
                pass_evidence.push(CiEvidence::from(observation));
                continue;
            };
            *excluded.entry(exclusion).or_insert(0) += 1;
        }

        let comparable_passes = pass_evidence.len();
        let window_ended = now_ms >= self.mark.ends_at_ms;
        let status = if first_recurrence.is_some() {
            RecurrenceStatus::Recurred
        } else if comparable_passes >= self.mark.required_passes as usize {
            RecurrenceStatus::ObservationTargetMet
        } else if window_ended {
            RecurrenceStatus::ExpiredInsufficientSamples
        } else {
            RecurrenceStatus::Observing
        };
        RecurrenceSummary {
            mark: self.mark.clone(),
            status,
            window_ended,
            comparable_passes,
            pass_evidence,
            first_recurrence,
            excluded,
        }
    }
}

/// Merge retries and reused receipts, including links found in either order.
fn execution_groups(observations: &[&CiObservation]) -> Vec<usize> {
    let mut parents: Vec<_> = (0..observations.len()).collect();
    let mut by_execution = BTreeMap::new();
    let mut by_receipt = BTreeMap::new();
    for (index, observation) in observations.iter().enumerate() {
        for previous in [
            by_execution.insert(observation.execution_group.as_str(), index),
            by_receipt.insert(observation.receipt.as_str(), index),
        ]
        .into_iter()
        .flatten()
        {
            let left = execution_root(&mut parents, previous);
            let right = execution_root(&mut parents, index);
            parents[right] = left;
        }
    }
    (0..observations.len())
        .map(|index| execution_root(&mut parents, index))
        .collect()
}

fn execution_root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        let grandparent = parents[parents[index]];
        parents[index] = grandparent;
        index = grandparent;
    }
    index
}

#[cfg(test)]
mod tests;
mod user;
pub use user::{RecurrenceMarkRequest, WorkRecurrenceView};
