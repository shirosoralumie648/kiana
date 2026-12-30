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

    pub(super) fn prepare_approval_decision(
        &self,
        approval_id: &str,
        requested: ApprovalDecisionKind,
        decided_by: &str,
        reason: Option<String>,
        expected: Option<(&crate::approval_broker::ApprovalView, &str)>,
    ) -> Result<
        (
            crate::approval_broker::ApprovalView,
            ApprovalDecisionKind,
            u64,
        ),
        AgentSessionError,
    > {
        use kiana_session_core::session_manager::SessionManager;
        if self.with_session(SessionManager::is_read_only) {
            return Err(AgentSessionError::other(
                "会话正在另一个窗口使用，当前窗口为只读，不能审批。请先接手这个会话。",
            ));
        }
        let now = crate::approval_broker::now_ms();
        let branch = self.branch();
        let Some(view) = crate::approval_broker::fold_approvals(&branch, now)
            .into_iter()
            .find(|view| view.record.approval_id == approval_id)
        else {
            return Err(AgentSessionError::other(format!(
                "unknown approval {approval_id}"
            )));
        };
        if expected.is_some_and(|(expected, _)| expected != &view || !view.status.is_pending()) {
            return Err(AgentSessionError::other("approval changed"));
        }
        let existing = view.decision.as_ref();
        let decision = existing.map(|record| record.decision).unwrap_or_else(|| {
            if now >= view.record.expires_at_ms {
                ApprovalDecisionKind::Expired
            } else {
                requested
            }
        });
        if existing.is_none() {
            self.record_approval_decision(
                approval_id,
                decision,
                if decision == ApprovalDecisionKind::Expired {
                    "policy"
                } else {
                    decided_by
                },
                now,
                if decision == ApprovalDecisionKind::Expired {
                    Some("approval expired".to_string())
                } else {
                    reason.clone()
                },
                Some(&view),
                expected.map(|(_, id)| id),
            )?;
        }
        Ok((view, decision, now))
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
        expected: Option<&crate::approval_broker::ApprovalView>,
        instance_id: Option<&str>,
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
            if let Some(expected) = expected {
                let branch = manager.get_branch(None);
                // Duplicate IDs are ambiguous even when folding retains the first request.
                if branch
                    .iter()
                    .filter_map(crate::approval_broker::parse_request)
                    .filter(|record| record.approval_id == approval_id)
                    .count()
                    != 1
                {
                    return Err(AgentSessionError::other("ambiguous approval id"));
                }
                let current = fold_approvals(&branch, now_ms())
                    .into_iter()
                    .find(|view| view.record.approval_id == approval_id);
                if instance_id.is_some_and(|id| {
                    crate::approval_broker::approval_instance_id(&branch, expected).as_deref()
                        != Some(id)
                }) {
                    return Err(AgentSessionError::other("approval instance changed"));
                }
                // A deadline-derived Expired view has no decision yet. Permit only
                // recording its expiry; late approvals still cannot authorize it.
                let can_record = expected.status.is_pending()
                    || (decision == ApprovalDecisionKind::Expired
                        && expected.status == crate::approval_broker::ApprovalStatus::Expired
                        && expected.decision.is_none());
                if current.as_ref() != Some(expected) || !can_record {
                    return Err(AgentSessionError::other("approval changed"));
                }
            }
            manager
                .append_custom_entry(APPROVAL_DECISION_CUSTOM_TYPE, Some(data))
                .map(|_| ())
                .map_err(|error| AgentSessionError::other(error.to_string()))
        })
    }
}
