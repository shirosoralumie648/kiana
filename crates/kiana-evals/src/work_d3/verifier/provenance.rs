//! Checks receipt bindings against the frozen suite and its recorded execution.

use kiana_session::work_d0::verification::{ConflictEvidence, VerificationOutcome};
use kiana_session::work_d0::{EvidenceRef, canonical_json_string};
use serde_json::json;

use super::{SUITE_RAN, SuiteExitClassification};
use crate::work_d3::types::{
    SuiteRunEvidence, VerificationReceipt, VerificationRequest, VerifierError,
};
use crate::work_d3::workspace::TestSuiteManifest;

pub(super) fn invalid(detail: impl Into<String>) -> VerifierError {
    VerifierError::InvalidProvenance(detail.into())
}

pub(super) fn has_command(suite: &TestSuiteManifest) -> bool {
    suite
        .trusted_command
        .first()
        .is_some_and(|program| !program.trim().is_empty())
}

pub(super) fn missing_checks(suite: &TestSuiteManifest, observed: &[String]) -> Vec<String> {
    suite
        .required_check_ids
        .iter()
        .filter(|id| !observed.contains(id))
        .cloned()
        .collect()
}

fn valid_evidence(req: &VerificationRequest, evidence: &EvidenceRef) -> bool {
    evidence.work == req.work && evidence.validate().is_ok()
}

pub(super) fn valid_conflict(
    req: &VerificationRequest,
    suite: &TestSuiteManifest,
    witness: &SuiteRunEvidence,
    conflict: &ConflictEvidence,
) -> bool {
    conflict.intent_revision == req.intent
        && !conflict.clause_id.as_str().trim().is_empty()
        && suite.required_check_ids.contains(&conflict.test_id)
        && witness.executed_check_ids.contains(&conflict.test_id)
        && !conflict.expected_behavior.trim().is_empty()
        && !conflict.observed_behavior.trim().is_empty()
        && conflict.expected_behavior.trim() != conflict.observed_behavior.trim()
        && conflict.repro_evidence != witness.log_evidence
        && conflict.repro_evidence.sha256 != witness.log_evidence.sha256
        && conflict.repro_evidence.byte_len > 0
        && valid_evidence(req, &conflict.repro_evidence)
}

/// 校验可裁决回执的冻结绑定与运行见证。接收回执时还须核对宿主签发记录。
pub fn verify_receipt_provenance(
    req: &VerificationRequest,
    receipt: &VerificationReceipt,
    suite: &TestSuiteManifest,
) -> Result<(), VerifierError> {
    suite.validate()?;
    if req.digest().map_err(invalid)? != receipt.request
        || req.suite != suite.digest
        || receipt.id.as_str().trim().is_empty()
        || receipt.evidence.byte_len == 0
        || !valid_evidence(req, &receipt.evidence)
    {
        return Err(invalid(
            "receipt does not match the request or its evidence",
        ));
    }
    let witness = receipt
        .suite_ran
        .as_ref()
        .ok_or_else(|| invalid("missing SUITE_RAN witness"))?;
    if witness.marker != SUITE_RAN
        || !has_command(suite)
        || witness.command != suite.trusted_command
        || witness.exit_classification != SuiteExitClassification::Exited.as_str()
        || witness.pre_test_digest != req.suite
        || witness.post_test_digest != req.suite
        || witness.pre_candidate_digest != req.artifacts
        || witness.post_candidate_digest != req.artifacts
        || suite.required_check_ids.is_empty()
        || witness.executed_check_ids.is_empty()
        || !missing_checks(suite, &witness.executed_check_ids).is_empty()
        || !valid_evidence(req, &witness.log_evidence)
    {
        return Err(invalid("SUITE_RAN witness does not match the frozen suite"));
    }
    let matched = match &receipt.outcome {
        VerificationOutcome::Passed { evidence } => {
            witness.exit_code == Some(0) && evidence == &receipt.evidence
        }
        VerificationOutcome::Failed { evidence } => {
            witness.exit_code != Some(0) && evidence == &receipt.evidence
        }
        VerificationOutcome::SpecTestConflict { conflict } => {
            witness.exit_code != Some(0) && valid_conflict(req, suite, witness, conflict)
        }
        VerificationOutcome::Unverifiable { .. } => false,
    };
    if !matched {
        return Err(invalid(
            "receipt outcome does not match the suite execution",
        ));
    }
    let witness_bytes = canonical_json_string(&json!(witness));
    receipt
        .evidence
        .verify_bytes(witness_bytes.as_bytes())
        .map_err(invalid)
}
