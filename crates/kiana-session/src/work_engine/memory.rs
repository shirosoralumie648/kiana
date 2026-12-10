//! Resolve memory references against the authoritative Work when originals are available.

use kiana_session_core::work_protocol::partitions::MemoryCandidate;

use crate::subagent::EvidenceVerdict;
use crate::work_d0::CommitError;
use crate::work_ops::work_evidence_id;

use super::{WorkEngine, WorkEngineRecord};

impl WorkEngine {
    pub(super) fn persist_reviewed_candidate(
        &self,
        work: &WorkEngineRecord,
        candidate: &MemoryCandidate,
    ) -> Result<(), CommitError> {
        self.session.check_work_memory_trust(candidate)?;
        let summary = self.resolve_memory_summary(work, candidate)?;
        self.session
            .persist_work_memory_candidate(&work.uid, candidate, summary.as_deref())
    }

    fn resolve_memory_summary(
        &self,
        work: &WorkEngineRecord,
        candidate: &MemoryCandidate,
    ) -> Result<Option<String>, CommitError> {
        let known: Vec<_> = work
            .legacy
            .iter()
            .flat_map(|work| &work.runs)
            .filter_map(|(run_id, run)| Some((run_id, run.terminal_result()?)))
            .flat_map(|(run_id, result)| {
                result
                    .evidence
                    .iter()
                    .map(move |item| (work_evidence_id(run_id, item.seq), item))
            })
            .filter(|(id, _)| *id == candidate.summary_ref || candidate.source_refs.contains(id))
            .collect();
        if known.is_empty() {
            if candidate.trust_label == "mechanical_receipt" {
                return Err(CommitError::InvalidTransition(
                    "a mechanical memory candidate requires an authenticated receipt".into(),
                ));
            }
            // Opaque references have no registered content resolver.
            return Ok(None);
        }
        let report = self.check_record(work);
        let verified = report
            .evidence
            .as_ref()
            .and_then(|proof| {
                let run_id = proof.run_id.as_deref()?;
                Some(
                    proof
                        .evidence
                        .iter()
                        .filter(|item| item.verdict == EvidenceVerdict::Verified)
                        .map(|item| work_evidence_id(run_id, item.seq))
                        .collect::<std::collections::HashSet<_>>(),
                )
            })
            .unwrap_or_default();
        if known.iter().any(|(id, _)| !verified.contains(id)) {
            return Err(CommitError::InvalidTransition(
                "a candidate receipt could not be authenticated for this Work".into(),
            ));
        }
        Ok(known
            .into_iter()
            .find(|(id, _)| *id == candidate.summary_ref)
            .and_then(|(_, item)| item.output.as_ref())
            .map(|output| {
                output
                    .as_str()
                    .map_or_else(|| kiana_json::stringify(output), str::to_owned)
            }))
    }
}
