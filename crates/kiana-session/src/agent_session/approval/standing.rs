//! 读取当前分支的审批与已保存的撤销记录。先记录决定再推进 Work，使账本失败后仍可按原决定重试。

use super::{AgentSessionError, CommitTransaction, Core};
use crate::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_GRANT_REVOKED_CUSTOM_TYPE, ApprovalDecisionKind,
    ApprovalDecisionRecord, GrantRevocation, GrantRevokeError, decision_data, fold_approvals,
    now_ms, revoked_at,
};
use kiana_session_core::session_manager::SessionEntry;

impl Core {
    pub(crate) fn approval_branch(&self) -> Vec<SessionEntry> {
        self.branch()
    }

    pub(crate) fn approval_entries(&self) -> Vec<SessionEntry> {
        self.with_session_mut(|manager| manager.get_entries())
    }

    pub(crate) fn revoke_standing_grant(
        &self,
        grant_id: &str,
        actor: &str,
    ) -> Result<GrantRevocation, GrantRevokeError> {
        self.with_session_mut(|manager| {
            let entries = manager.get_entries();
            if let Some(effective_at_ms) = revoked_at(&entries, grant_id) {
                return Ok(GrantRevocation {
                    effective_at_ms,
                    modified: false,
                });
            }
            let now = now_ms();
            if !fold_approvals(&entries, now).into_iter().any(|view| {
                view.record.approval_id == grant_id
                    && view.decision.is_some_and(|decision| {
                        decision.decision == ApprovalDecisionKind::ApprovedAlways
                    })
            }) {
                return Err(GrantRevokeError::NotFound);
            }
            let transaction = CommitTransaction::begin(manager);
            if manager
                .append_custom_entry(
                    APPROVAL_GRANT_REVOKED_CUSTOM_TYPE,
                    Some(serde_json::json!({
                        "grantId": grant_id, "effectiveAtMs": now, "actor": actor,
                    })),
                )
                .is_err()
            {
                transaction.rollback(manager);
                return Err(GrantRevokeError::Storage);
            }
            Ok(GrantRevocation {
                effective_at_ms: now,
                modified: true,
            })
        })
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
