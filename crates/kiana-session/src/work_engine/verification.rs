//! Work acceptance uses only the current terminal Run and authenticated receipts.

mod manual;

use std::path::Path;

use crate::subagent::{
    EvidenceVerdict, WorkVerdict, result::sha256_json, work_store::WorkLifecycle,
};
use crate::work_d0::control::WorkAcceptanceProof;
use crate::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkLifecycleV3};
use crate::work_d0::{CommitError, ConversationId, WorkRevision};
use crate::work_ops::{
    CheckWorkOutcome, CheckWorkReport, verify_record_with_artifacts, work_evidence_id,
};

use super::{WorkEngine, WorkEngineRecord};

impl WorkEngine {
    /// Verify and commit against the same observed ledger revision. Caller references
    /// must identify authenticated originals from the latest terminal Run.
    pub async fn verify_record(
        &self,
        observed: &WorkEngineRecord,
        references: &[&str],
        at_ms: u64,
    ) -> Result<WorkAcceptanceProof, CommitError> {
        self.ensure_execution()
            .map_err(|error| CommitError::InvalidTransition(error.to_string()))?;
        let store = self.ledger().map_err(verification_storage_error)?;
        let session_id = self.session.session_id();
        let record = self
            .status_uid(&observed.uid)
            .await
            .map_err(verification_storage_error)?;
        let expected = revision(observed);
        let actual = revision(&record);
        if expected != actual || observed.current.is_some() != record.current.is_some() {
            return Err(CommitError::RevisionConflict { expected, actual });
        }
        if !record.is_writable_by(&session_id) {
            return Err(CommitError::InvalidTransition(
                "Work is not writable".into(),
            ));
        }
        let run_id = if let Some(current) = &record.current {
            if current.lifecycle != WorkLifecycleV3::Submitted {
                return Err(not_submitted());
            }
            current
                .run_terminal
                .as_ref()
                .map(|run| run.run_id.0.clone())
        } else {
            let legacy = record.legacy.as_ref().ok_or_else(not_submitted)?;
            if legacy.state != WorkLifecycle::Submitted {
                return Err(not_submitted());
            }
            legacy
                .tip_run()
                .filter(|run| run.is_terminal())
                .map(|run| run.run_id.0.clone())
        };

        let report = self.check_record(&record);
        let evidence_refs: Vec<_> = report
            .evidence
            .iter()
            .flat_map(|proof| &proof.evidence)
            .filter(|evidence| evidence.verdict == EvidenceVerdict::Verified)
            .filter_map(|evidence| Some(work_evidence_id(run_id.as_deref()?, evidence.seq)))
            .collect();
        if references.iter().any(|id| {
            !evidence_refs
                .iter()
                .any(|verified| verified.as_str() == *id)
        }) {
            return Err(CommitError::InvalidTransition(
                "an evidence reference could not be authenticated for this Run".into(),
            ));
        }
        let manual_review = manual::manual_review_proof(&record, &report);
        require_stable_candidate(&report, manual_review.is_some()).await?;
        let workspace_revision = report.workspace_revision;
        let mut reasons: Vec<_> = report
            .failures
            .iter()
            .filter_map(|failure| failure["detail"].as_str().map(str::to_owned))
            .collect();
        let verdict = match report.status {
            CheckWorkOutcome::Fail => WorkVerdict::Rejected,
            CheckWorkOutcome::Pass if workspace_revision.is_some() => WorkVerdict::Accepted,
            CheckWorkOutcome::Pass => {
                reasons
                    .push("the workspace revision is unknown; the result cannot be bound".into());
                WorkVerdict::Unverified
            }
            _ => WorkVerdict::Unverified,
        };
        let proof = WorkAcceptanceProof {
            run_id,
            verdict,
            workspace_revision,
            reasons,
            evidence_refs,
            criteria_hash: record
                .legacy
                .as_ref()
                .map(|work| sha256_json(&serde_json::json!(work.acceptance_criteria))),
            evidence_mismatches: report.evidence.as_ref().map_or(0, |proof| proof.mismatches),
            evidence_unverifiable: report
                .evidence
                .as_ref()
                .map_or(0, |proof| proof.unverifiable),
            prohibitions: report.prohibitions,
            decided_at_ms: at_ms,
            manual_review: manual_review.map(Box::new),
        };
        if let Some(current) = &record.current {
            DurableWorkLedgerV3::new(store.root(), &session_id)
                .commit_async(
                    current.revision,
                    LedgerChange::RecordAcceptanceProof {
                        request: LedgerRequest {
                            work_uid: record.uid.clone(),
                            caller: ConversationId(session_id),
                            expected: current.revision,
                        },
                        proof: proof.clone(),
                    },
                )
                .await?;
        } else if let Some(legacy) = &record.legacy {
            store
                .record_acceptance_proof(&session_id, legacy, proof.clone(), at_ms)
                .await?;
        }
        self.session.invalidate_work_control_scope();
        self.propagate_rejection(&record, &proof);
        Ok(proof)
    }

    fn propagate_rejection(&self, record: &WorkEngineRecord, proof: &WorkAcceptanceProof) {
        if proof.verdict == WorkVerdict::Rejected
            && let Some(header) = record.projected_header()
        {
            self.session.retire_verified_hypotheses(
                &header,
                proof.run_id.as_deref(),
                proof.workspace_revision.as_deref(),
            );
        }
    }

    pub(super) fn check_record(&self, record: &WorkEngineRecord) -> CheckWorkReport {
        let manager = self.session.session_manager();
        verify_record_with_artifacts(
            record,
            None,
            Some(Path::new(manager.get_cwd())),
            &self.session.settings_manager().agent_dir(),
            self.session.artifact_store().as_deref(),
        )
    }
}

fn not_submitted() -> CommitError {
    CommitError::InvalidTransition("Work is not submitted".into())
}

fn revision(record: &WorkEngineRecord) -> WorkRevision {
    record.current.as_ref().map_or_else(
        || WorkRevision(record.legacy.as_ref().map_or(0, |work| work.revision)),
        |work| work.revision,
    )
}

async fn require_stable_candidate(
    report: &CheckWorkReport,
    manual_review: bool,
) -> Result<(), CommitError> {
    // Protected files and the worker's checks must describe the same checkout.
    if (manual_review || !report.prohibitions.is_empty())
        && let Some(dir) = report.workdir.as_deref()
        && crate::receipt::git_workspace_revision(dir).await != report.workspace_revision
    {
        return Err(CommitError::InvalidTransition(
            "验收期间候选版本发生变化，请重新核验。".into(),
        ));
    }
    Ok(())
}

fn verification_storage_error(error: super::WorkEngineError) -> CommitError {
    CommitError::Storage(error.to_string())
}
