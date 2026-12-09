use super::{AgentSessionError, Core};
use crate::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalDecisionRecord, decision_data,
};

impl Core {
    pub(crate) fn approval_branch(&self) -> Vec<kiana_session_core::session_manager::SessionEntry> {
        self.branch()
    }

    // Record the audit decision before transitioning the Work. A retry can apply
    // that same decision if the ledger was temporarily unavailable.
    pub(super) fn record_approval_decision(
        &self,
        approval_id: &str,
        decision: ApprovalDecisionKind,
        decided_by: &str,
        now: u64,
        reason: Option<String>,
    ) -> Result<(), AgentSessionError> {
        if decision == ApprovalDecisionKind::ApprovedAlways
            && !self
                .approval_broker_handle()
                .can_offer_standing_grant(approval_id)
        {
            return Err(AgentSessionError::other("standing approval is unavailable"));
        }
        let decision_record = ApprovalDecisionRecord {
            approval_id: approval_id.to_string(),
            decision,
            decided_by: decided_by.to_string(),
            decided_at_ms: now,
            reason,
        };
        let data = decision_data(&decision_record);
        self.with_session_mut(|manager| {
            manager
                .append_custom_entry(APPROVAL_DECISION_CUSTOM_TYPE, Some(data))
                .map(|_| ())
                .map_err(|error| AgentSessionError::other(error.to_string()))
        })
    }
}
