//! Validates verdict bindings and encodes the canonical acceptance wire format.

use kiana_session::work_d0::types::{CommitError, canonical_json_string};
use kiana_session::work_d0::verification::VerificationOutcome;
use serde::Serialize;

use super::{MAX_SAFE_INTEGER, project_verification_receipt};
use crate::work_d3::types::ValidatedVerdict;

pub(super) fn validate_verdict(record: &ValidatedVerdict) -> Result<(), CommitError> {
    let request = &record.request;
    let receipt = &record.receipt;
    let evidence = match &receipt.outcome {
        VerificationOutcome::Passed { evidence } | VerificationOutcome::Failed { evidence } => {
            evidence
        }
        VerificationOutcome::SpecTestConflict { conflict } => {
            if conflict.intent_revision != request.intent {
                return Err(CommitError::InvalidChange(
                    "conflict intent mismatch".into(),
                ));
            }
            &conflict.repro_evidence
        }
        VerificationOutcome::Unverifiable { .. } => &receipt.evidence,
    };
    if receipt.id.as_str().trim().is_empty()
        || request.intent.0 > MAX_SAFE_INTEGER
        || receipt.request != request.digest().map_err(CommitError::InvalidChange)?
        || record.projection != project_verification_receipt(receipt)
        || [evidence, &receipt.evidence].into_iter().any(|evidence| {
            evidence.work != request.work
                || !(1..=MAX_SAFE_INTEGER).contains(&evidence.byte_len)
                || evidence.validate().is_err()
        })
        || receipt
            .suite_ran
            .as_ref()
            .is_some_and(|suite| suite.log_evidence.byte_len > MAX_SAFE_INTEGER)
        || record.score.as_ref().is_some_and(|score| {
            score.primary_points.unsigned_abs() > MAX_SAFE_INTEGER
                || score.secondary_points.unsigned_abs() > MAX_SAFE_INTEGER
                || score.tie_break_key.trim().is_empty()
        })
    {
        return Err(CommitError::InvalidChange(
            "verdict has inconsistent receipt, projection, or evidence bindings".into(),
        ));
    }
    Ok(())
}

pub(in crate::work_d3) fn encode_wire(value: &impl Serialize) -> Result<String, CommitError> {
    let value =
        serde_json::to_value(value).map_err(|error| CommitError::Storage(error.to_string()))?;
    let encoded = canonical_json_string(&value);
    // 禁止把超出安全范围的整数静默舍入为另一个修订号或评分。
    let decoded =
        kiana_json::parse(&encoded).map_err(|error| CommitError::Storage(error.to_string()))?;
    if value != decoded {
        return Err(CommitError::Storage(
            "acceptance data contains a number that cannot round-trip".into(),
        ));
    }
    Ok(encoded)
}
