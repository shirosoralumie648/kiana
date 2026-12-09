//! Blocks automatic retry and acceptance until a new intent is committed.

use kiana_session::work_d0::verification::VerificationOutcome;
use kiana_session::work_d0::{ConfirmationRef, IntentRevision, WorkUid};

use super::{IndependentHostVerifier, invalid};
use crate::work_d3::types::{
    AcceptanceProjection, ReceiptId, VerificationReceipt, VerificationRequest, VerifierError,
};

/// 一个 Work 的验收闸门，状态由宿主随当前已提交的意图维护。
pub struct ConflictGate {
    work: WorkUid,
    intent: IntentRevision,
    conflict: Option<ReceiptId>,
}

impl ConflictGate {
    pub fn new(work: WorkUid, intent: IntentRevision) -> Self {
        Self {
            work,
            intent,
            conflict: None,
        }
    }

    pub fn auto_retry_allowed(&self, work: &WorkUid, intent: IntentRevision) -> bool {
        &self.work == work && self.intent == intent && self.conflict.is_none()
    }

    pub fn require_auto_retry(
        &self,
        work: &WorkUid,
        intent: IntentRevision,
    ) -> Result<(), VerifierError> {
        if !self.auto_retry_allowed(work, intent) {
            return Err(invalid(
                "automatic retry requires the current conflict-free intent",
            ));
        }
        Ok(())
    }

    /// 在用户明确提交新意图后，由宿主推进闸门。
    pub fn commit_user_intent(
        &mut self,
        intent: IntentRevision,
        confirmation: &ConfirmationRef,
    ) -> Result<(), VerifierError> {
        if intent <= self.intent || confirmation.as_str().trim().is_empty() {
            return Err(invalid(
                "intent change requires a newer revision and user confirmation",
            ));
        }
        self.intent = intent;
        self.conflict = None;
        Ok(())
    }

    pub fn apply_receipt(
        &mut self,
        host: &IndependentHostVerifier<'_>,
        req: &VerificationRequest,
        receipt: &VerificationReceipt,
    ) -> Result<AcceptanceProjection, VerifierError> {
        if req.work != self.work || req.intent != self.intent {
            return Err(invalid("verdict is for another work or a stale intent"));
        }
        host.verify_issued_receipt(req, receipt)?;
        let id = receipt.id.clone();
        match &receipt.outcome {
            VerificationOutcome::Passed { .. } => {
                if self.conflict.is_some() {
                    return Err(invalid(
                        "acceptance is blocked until the user commits a new intent",
                    ));
                }
                Ok(AcceptanceProjection::Accepted { receipt: id })
            }
            VerificationOutcome::Failed { .. } => {
                Ok(AcceptanceProjection::Rejected { receipt: id })
            }
            VerificationOutcome::Unverifiable { gap } => Ok(AcceptanceProjection::Unverified {
                reason: gap.clone(),
            }),
            VerificationOutcome::SpecTestConflict { .. } => {
                let conflict = self.conflict.get_or_insert(id);
                Ok(AcceptanceProjection::SpecTestConflict {
                    receipt: conflict.clone(),
                })
            }
        }
    }
}
