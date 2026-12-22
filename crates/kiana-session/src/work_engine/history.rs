//! Read-only execution history derived from durable Work evidence.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{WorkEngine, WorkEngineError};
use crate::subagent::work::WorkEvidence;
use crate::subagent::work_store::WorkHeader;
use crate::work_d0::WorkUid;
use crate::work_ops::work_evidence_id;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryLocation {
    pub run_id: String,
    pub sequence: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryNote {
    pub location: HistoryLocation,
    pub goals: Vec<String>,
    pub explanation: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryOverlay {
    /// Latest caller-maintained view revision. Revisions are append-only in
    /// this object and never update execution evidence.
    revisions: Vec<Vec<HistoryNote>>,
}

impl HistoryOverlay {
    pub fn revise(&mut self, notes: Vec<HistoryNote>) -> Result<usize, WorkEngineError> {
        if notes.len() > 256
            || self.revisions.len() == 32
            || notes.iter().any(|note| {
                note.explanation.len() > 512
                    || note.goals.len() > 8
                    || note.goals.iter().any(|id| id.len() > 128)
            })
        {
            return Err(WorkEngineError::Invalid(
                "History overlay exceeds its view budget.".into(),
            ));
        }
        self.revisions.push(notes);
        Ok(self.revisions.len())
    }

    fn notes(&self, revision: Option<usize>) -> Result<&[HistoryNote], WorkEngineError> {
        match revision.unwrap_or(self.revisions.len()) {
            0 => Ok(&[]),
            n => {
                self.revisions.get(n - 1).map(Vec::as_slice).ok_or_else(|| {
                    WorkEngineError::NotFound("Unknown history view revision.".into())
                })
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkHistory {
    pub work_uid: String,
    pub revision: usize,
    pub timeline: Vec<HistoryEvent>,
    pub goals: Vec<HistoryGroup>,
    pub unresolved_notes: Vec<HistoryLocation>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEvent {
    pub location: HistoryLocation,
    pub tool: String,
    pub status: String,
    pub tool_call_id: Option<String>,
    pub evidence_id: String,
    pub original: &'static str,
    pub explanation: Option<String>,
    pub classification: &'static str,
    pub groups: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryGroup {
    pub id: String,
    pub title: String,
    pub events: Vec<HistoryLocation>,
}

impl WorkEngine {
    /// Fold chronological evidence into a parallel, user-reviewable goal view.
    pub async fn history(
        &self,
        uid: &WorkUid,
        overlay: &HistoryOverlay,
        revision: Option<usize>,
    ) -> Result<WorkHistory, WorkEngineError> {
        let header = self.history_header(uid).await?;
        project(
            &header,
            overlay,
            revision,
            self.session().artifact_store().as_deref(),
        )
    }

    /// Resolve an exact durable receipt. Only the current Work owner can read originals.
    pub async fn history_original(
        &self,
        uid: &WorkUid,
        location: &HistoryLocation,
    ) -> Result<Value, WorkEngineError> {
        let header = self.history_header(uid).await?;
        let entry = evidence(&header, location).ok_or_else(|| {
            WorkEngineError::NotFound(
                "Evidence location is missing, ambiguous, or belongs to a different Work.".into(),
            )
        })?;
        entry_output(entry, self.session().artifact_store().as_deref()).ok_or_else(|| {
            WorkEngineError::NotFound(
                "Original evidence is unavailable or does not match its recorded digest.".into(),
            )
        })
    }

    pub(super) async fn history_header(
        &self,
        uid: &WorkUid,
    ) -> Result<WorkHeader, WorkEngineError> {
        if !self.session().has_local_work_history() {
            return Err(WorkEngineError::Refused(
                "Work history requires a local conversation.".into(),
            ));
        }
        let record = self.status_uid(uid).await?;
        if !record.is_writable_by(&self.session().session_id()) {
            return Err(WorkEngineError::Refused(
                "Work history is outside this conversation's ownership.".into(),
            ));
        }
        record.projected_header().ok_or_else(|| {
            WorkEngineError::NotFound("Work has no retained per-Run receipt history.".into())
        })
    }
}

pub(super) fn evidence<'a>(
    header: &'a WorkHeader,
    location: &HistoryLocation,
) -> Option<&'a WorkEvidence> {
    let run = header.runs.get(&location.run_id)?.terminal_result()?;
    if run.work_id != header.work_id
        || run.run_id.as_ref()?.0 != location.run_id
        || location.sequence == 0
    {
        return None;
    }
    let mut candidates = run
        .evidence
        .iter()
        .filter(|entry| entry.seq == location.sequence);
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

pub(super) fn entry_output(
    e: &WorkEvidence,
    store: Option<&kiana_core::artifact_store::ArtifactStore>,
) -> Option<Value> {
    use crate::subagent::result::{matches_json_digest, sha256_hex};
    let value = if let Some(output) = &e.output {
        matches_json_digest(output, &e.output_sha256).then(|| output.clone())
    } else {
        let art = e.output_artifact.as_ref()?;
        let store = store?;
        let handle = store.resolve(&art.uri).ok()?;
        if handle.bytes != art.byte_len
            || handle.bytes > 2 * 1024 * 1024
            || art.sha256 != e.output_sha256
        {
            return None;
        }
        let body = store.read(&handle.id).ok()?;
        if sha256_hex(body.as_bytes()) != e.output_sha256 {
            return None;
        }
        kiana_json::parse_native(&body).ok()
    }?;
    // Exposing an original does not attest acceptance or its applicability to the current revision.
    Some(value)
}

fn project(
    header: &WorkHeader,
    overlay: &HistoryOverlay,
    revision: Option<usize>,
    store: Option<&kiana_core::artifact_store::ArtifactStore>,
) -> Result<WorkHistory, WorkEngineError> {
    let notes = overlay.notes(revision)?;
    let mut groups: BTreeMap<_, _> = header
        .control
        .steps
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|node| {
            (
                node.node_id.clone(),
                HistoryGroup {
                    id: node.node_id.clone(),
                    title: node.title.clone(),
                    events: Vec::new(),
                },
            )
        })
        .collect();
    groups.insert(
        String::new(),
        HistoryGroup {
            id: String::new(),
            title: "Unclassified".into(),
            events: vec![],
        },
    );
    let unresolved_notes = notes
        .iter()
        .filter(|note| {
            evidence(header, &note.location).is_none()
                || note.goals.iter().any(|id| !groups.contains_key(id))
        })
        .map(|note| note.location.clone())
        .collect();
    let mut timeline = Vec::new();
    for (key, run) in &header.runs {
        let Some(result) = run.terminal_result() else {
            continue;
        };
        for entry in &result.evidence {
            let location = HistoryLocation {
                run_id: key.clone(),
                sequence: entry.seq,
            };
            let note = notes.iter().rev().find(|note| note.location == location);
            let ids: BTreeSet<_> = note
                .into_iter()
                .flat_map(|n| &n.goals)
                .filter(|id| groups.contains_key(*id))
                .cloned()
                .collect();
            let ids = if ids.is_empty() {
                vec![String::new()]
            } else {
                ids.into_iter().collect()
            };
            for id in &ids {
                groups
                    .get_mut(id)
                    .expect("existing group")
                    .events
                    .push(location.clone());
            }
            let original = if evidence(header, &location).is_none() {
                "invalid_location"
            } else if let Some(output) = &entry.output {
                if crate::subagent::result::matches_json_digest(output, &entry.output_sha256) {
                    "inline"
                } else {
                    "invalid_digest"
                }
            } else if entry
                .output_artifact
                .as_ref()
                .is_some_and(|ref_| store.is_some_and(|s| s.resolve(&ref_.uri).is_ok()))
            {
                "archive"
            } else {
                "missing"
            };
            timeline.push((
                run.run_seq,
                entry.seq,
                HistoryEvent {
                    location,
                    evidence_id: work_evidence_id(key, entry.seq),
                    tool: entry.tool.clone(),
                    status: entry.status.clone(),
                    tool_call_id: entry.tool_call_id.clone(),
                    original,
                    explanation: note.map(|n| n.explanation.clone()),
                    classification: if note.is_some() {
                        "annotation"
                    } else {
                        "unclassified"
                    },
                    groups: ids,
                },
            ));
        }
    }
    timeline.sort_by_key(|(run, seq, _)| (*run, *seq));
    Ok(WorkHistory {
        work_uid: header.work_uid.clone(),
        revision: revision.unwrap_or(overlay.revisions.len()),
        timeline: timeline.into_iter().map(|(_, _, event)| event).collect(),
        goals: groups.into_values().collect(),
        unresolved_notes,
    })
}

mod compare;
pub use compare::{ComparisonField, ComparisonRequest, ComparisonStep, WorkComparison};
#[cfg(test)]
mod tests;

mod storage;
