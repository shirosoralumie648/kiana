//! Bind a verification to the exact Work, submitted run, intent and workspace.
//! Both the offline and v3 paths use the same decision before committing.

use super::*;
use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
use crate::subagent::{EvidenceVerdict, RunId, WorkAcceptanceDecision, WorkVerdict};
use crate::work_d0::ledger::{WorkLedgerV3, WorkLifecycleV3};
use crate::work_d0::types::{CandidateRevision, IntentRevision, WorkUid};
use crate::work_d0::verification::{
    LifecycleProjection, VERIFICATION_SCHEMA_VERSION, VerdictGuardError, VerificationRecord,
    WriteAuthoritySource, evaluate_acceptance_transition,
};
use crate::work_ops::CheckWorkReport;

pub(super) fn require_submitted(
    header: &WorkHeader,
    v3_state: Option<&WorkLedgerV3>,
    expected_run: Option<&RunId>,
) -> Result<(), String> {
    let work_id = header.work_id;
    if let Some(run_id) = expected_run
        && (header.tip_run().map(|run| &run.run_id) != Some(run_id)
            || v3_state.is_some_and(|v3| {
                v3.run_terminal.as_ref().map(|terminal| &terminal.run_id) != Some(run_id)
            }))
    {
        return Err("The submitted Work candidate changed before verification.".into());
    }
    if let Some(current) = v3_state
        && (!crate::work_d0::control::protection::compatible(&header.control, &current.control)
            || current.run_terminal.as_ref().map(|r| &r.run_id)
                != header.tip_run().map(|r| &r.run_id))
    {
        return Err("Work intent or submitted run changed before verification.".into());
    }
    let is_submitted = match v3_state {
        Some(state) => state.lifecycle == WorkLifecycleV3::Submitted,
        None => header.state == WorkLifecycle::Submitted,
    };
    if !is_submitted {
        let current_state =
            v3_state.map_or(header.state.as_str(), |state| state.lifecycle.as_str());
        return Err(format!(
            "Work {} is {current_state}; verification requires submitted",
            work_id.0,
        ));
    }

    Ok(())
}

impl AgentSession {
    pub(super) async fn inspect_candidate(
        &self,
        header: &WorkHeader,
        v3_state: Option<&WorkLedgerV3>,
    ) -> (CheckWorkReport, VerificationRecord, WorkAcceptanceDecision) {
        let work_id = header.work_id;
        let artifact_store = self.core.artifact_store();
        let mut projected;
        let header = if let Some(current) = v3_state {
            projected = header.clone();
            projected.control.clone_from(&current.control);
            &projected
        } else {
            header
        };
        let report = CheckWorkReport::verify_header_with_artifacts(
            header,
            None,
            Some(Path::new(&self.core.cwd)),
            &self.settings_manager().agent_dir(),
            true,
            artifact_store.as_deref(),
        );
        // Only attest the exact tree seen by the receipt verifier. Two
        // different dirty trees on the same HEAD are distinct candidates.
        let workspace_revision = match (&report.workspace_revision, report.workdir.as_deref()) {
            (Some(checked), Some(dir)) => git_workspace_revision(dir)
                .await
                .filter(|current| current == checked),
            _ => None,
        };
        let evidence_verified = report.evidence.as_ref().map_or(0, |proof| {
            proof
                .evidence
                .iter()
                .filter(|item| item.verdict == EvidenceVerdict::Verified)
                .count()
        });
        let mut reasons: Vec<String> = report
            .failures
            .iter()
            .filter_map(|failure| failure["detail"].as_str().map(str::to_owned))
            .collect();
        let work_uid = WorkUid(header.work_uid.clone());
        let intent_revision =
            IntentRevision(v3_state.map_or(header.control.intent_revision, |state| {
                state.control.intent_revision
            }));
        let candidate_revision = CandidateRevision(
            workspace_revision
                .clone()
                .unwrap_or_else(|| "workspace:unknown".to_owned()),
        );
        let outcome =
            verification_outcome(&report, header, workspace_revision.as_deref(), &mut reasons);
        let verification_record = VerificationRecord {
            schema_version: VERIFICATION_SCHEMA_VERSION,
            work: work_uid.clone(),
            candidate: candidate_revision.clone(),
            intent: intent_revision,
            outcome,
        };
        let verdict = match evaluate_acceptance_transition(
            &work_uid,
            &candidate_revision,
            intent_revision,
            &verification_record,
            WriteAuthoritySource::IndependentVerifier,
        ) {
            Ok(LifecycleProjection::Accepted) => WorkVerdict::Accepted,
            Ok(LifecycleProjection::Rejected) => WorkVerdict::Rejected,
            Ok(LifecycleProjection::ConflictEscalated) => {
                reasons.push("spec/test conflict escalated for intent resolution".to_owned());
                WorkVerdict::Unverified
            }
            Ok(LifecycleProjection::UserAcceptedUnverified { .. }) => WorkVerdict::Unverified,
            Err(VerdictGuardError::Unverifiable) => WorkVerdict::Unverified,
            Err(error) => {
                reasons.push(error.to_string());
                WorkVerdict::Unverified
            }
        };
        let criteria = header.acceptance_criteria.clone();
        let decision = WorkAcceptanceDecision {
            work_id,
            run_id: header.tip_run().map(|run| run.run_id.0.clone()),
            verdict,
            criteria_hash: crate::subagent::result::sha256_json(&serde_json::json!(criteria)),
            criteria,
            prohibitions: report.prohibitions.clone(),
            workspace_revision,
            evidence_verified,
            evidence_mismatches: report.evidence.as_ref().map_or(0, |proof| proof.mismatches),
            evidence_unverifiable: report
                .evidence
                .as_ref()
                .map_or(0, |proof| proof.unverifiable),
            reasons,
        };

        (report, verification_record, decision)
    }
}

fn verification_outcome(
    report: &crate::work_ops::CheckWorkReport,
    header: &crate::subagent::work_store::WorkHeader,
    workspace_revision: Option<&str>,
    reasons: &mut Vec<String>,
) -> crate::work_d0::verification::VerificationOutcome {
    use crate::work_d0::types::{Digest, EvidenceRef, WorkUid};
    use crate::work_d0::verification::{VerificationGap, VerificationOutcome};
    use crate::work_ops::CheckWorkOutcome;
    let report_bytes = report.to_json();
    let report_evidence_ref = EvidenceRef {
        id: format!(
            "verify:{}:{}",
            header.work_uid,
            header.tip_run().map_or("none", |run| run.run_id.0.as_str())
        ),
        work: WorkUid(header.work_uid.clone()),
        sha256: Digest::from_bytes(report_bytes.as_bytes()),
        byte_len: report_bytes.len() as u64,
        media_type: Some("application/json".to_owned()),
    };
    if workspace_revision.is_none() && header.control.protection.is_some() {
        let detail = "无法把受保护文件绑定到同一候选版本，请重新核验。";
        reasons.push(detail.into());
        return VerificationOutcome::Unverifiable {
            gap: VerificationGap {
                code: "protected_revision_unknown".into(),
                detail: detail.into(),
                missing_checks: vec!["workspace_revision".into()],
            },
        };
    }
    match report.status {
        CheckWorkOutcome::Fail => VerificationOutcome::Failed {
            evidence: report_evidence_ref,
        },
        CheckWorkOutcome::Pass if workspace_revision.is_none() => {
            reasons.push("the workspace revision is unknown; the result cannot be bound".into());
            VerificationOutcome::Unverifiable {
                gap: VerificationGap {
                    code: "workspace_revision_unknown".to_owned(),
                    detail: "the workspace revision is unknown; the result cannot be bound"
                        .to_owned(),
                    missing_checks: vec!["workspace_revision".to_owned()],
                },
            }
        }
        CheckWorkOutcome::Pass => VerificationOutcome::Passed {
            evidence: report_evidence_ref,
        },
        _ => VerificationOutcome::Unverifiable {
            gap: VerificationGap {
                code: "verification_incomplete".to_owned(),
                detail: if reasons.is_empty() {
                    "verification did not produce sufficient evidence".to_owned()
                } else {
                    reasons.join("; ")
                },
                missing_checks: report
                    .criteria
                    .iter()
                    .filter(|criterion| criterion.status != "holds")
                    .map(|criterion| criterion.criterion.clone())
                    .collect(),
            },
        },
    }
}
