//! 管理有期限的授权及撤销结果。在可提供授权时保留撤销所需的范围和身份信息。

use super::*;

/// Outcome of an append-only standing grant revocation.
pub struct GrantRevocation {
    pub effective_at_ms: u64,
    pub modified: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GrantRevokeError {
    #[error("standing grant not found")]
    NotFound,
    #[error("standing grant storage unavailable")]
    Storage,
}

impl ApprovalBrokerHandle {
    pub fn can_offer_standing_grant(&self, approval_id: &str) -> bool {
        self.waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(approval_id)
            .is_some_and(|waiter| waiter.grant_eligible)
    }

    /// Revokes a standing grant and returns its original revocation time on retries.
    pub fn revoke_grant(
        &self,
        grant_id: &str,
        actor: &str,
    ) -> Result<GrantRevocation, GrantRevokeError> {
        crate::agent_session::lookup_core(self.registry_id)
            .ok_or(GrantRevokeError::Storage)?
            .revoke_standing_grant(grant_id, actor)
    }
}

pub(crate) fn revoked_at(entries: &[SessionEntry], grant_id: &str) -> Option<u64> {
    entries.iter().find_map(|entry| {
        let SessionEntry::Custom(entry) = entry else {
            return None;
        };
        let data = entry.data.as_ref()?;
        (entry.custom_type == APPROVAL_GRANT_REVOKED_CUSTOM_TYPE && data["grantId"] == grant_id)
            .then(|| data["effectiveAtMs"].as_u64())
            .flatten()
    })
}

pub(crate) fn grant_revoked_for_dispatch(
    branch: &[SessionEntry],
    entries: &[SessionEntry],
    approval_id: &str,
) -> bool {
    let Some(decision) = branch
        .iter()
        .filter_map(parse_decision)
        .find(|decision| decision.approval_id == approval_id)
    else {
        return false;
    };
    decision
        .decided_by
        .strip_prefix("standing-grant:")
        .is_some_and(|id| revoked_at(entries, id).is_some())
}

pub(super) fn find(
    entries: &[SessionEntry],
    all_entries: &[SessionEntry],
    request: &ApprovalRecord,
    now: u64,
) -> Option<(String, u64)> {
    // Only the original user decision issues a grant. Its exact scope and expiry
    // apply to all future uses, and a use cannot extend its lifetime.
    fold_approvals(entries, now)
        .into_iter()
        .find(|view| {
            let binding = &view.record;
            view.status == ApprovalStatus::ApprovedPendingExecution
                && view
                    .decision
                    .as_ref()
                    .is_some_and(|record| record.decision == ApprovalDecisionKind::ApprovedAlways)
                && binding.expires_at_ms > now
                && binding.work_uid == request.work_uid
                && binding.work_id == request.work_id
                && binding.run_id == request.run_id
                && binding.tool == request.tool
                && binding.args_digest == request.args_digest
                && binding.resource_scope == request.resource_scope
                && binding.policy_version == request.policy_version
                && binding.profile_hash == request.profile_hash
                && binding.permission_mode == request.permission_mode
                && binding.reason == request.reason
                && revoked_at(all_entries, &binding.approval_id).is_none()
        })
        .map(|view| (view.record.approval_id, view.record.expires_at_ms))
}

pub(super) async fn wait_for_decision(
    core: &crate::agent_session::Core,
    record: ApprovalRecord,
    receiver: tokio::sync::oneshot::Receiver<ApprovalDecisionKind>,
    signal: Option<tokio_util::sync::CancellationToken>,
) -> ApprovalOutcome {
    tokio::select! {
        decision = receiver => match decision {
            Ok(ApprovalDecisionKind::Approved | ApprovalDecisionKind::ApprovedAlways) => approved(record),
            Ok(ApprovalDecisionKind::Denied) => {
                let decision = crate::approval_broker::fold_approvals(
                    &core.approval_branch(),
                    now_ms(),
                )
                .into_iter()
                .find(|view| view.record.approval_id == record.approval_id)
                .and_then(|view| view.decision);
                let decided_by = decision.as_ref().map(|decision| decision.decided_by.clone());
                let reason = decision
                    .and_then(|decision| decision.reason)
                    .filter(|reason| !reason.trim().is_empty())
                    .unwrap_or_else(|| "approval denied by user".into());
                ApprovalOutcome::Denied { reason, decided_by }
            }
            Ok(ApprovalDecisionKind::Expired) => ApprovalOutcome::Expired,
            Err(_) => ApprovalOutcome::Unavailable {
                reason: "approval waiter was dropped".to_string(),
            },
        },
        _ = tokio::time::sleep(Duration::from_millis(
            record.expires_at_ms.saturating_sub(now_ms()),
        )) => match core.expire_approval(&record.approval_id).await {
            Ok(view) => match view.status {
                ApprovalStatus::Expired => ApprovalOutcome::Expired,
                ApprovalStatus::ApprovedPendingExecution => approved(view.record),
                ApprovalStatus::Denied => {
                    let decided_by = view
                        .decision
                        .as_ref()
                        .map(|decision| decision.decided_by.clone());
                    let reason = view
                        .decision
                        .and_then(|decision| decision.reason)
                        .unwrap_or_else(|| "approval denied".to_string());
                    ApprovalOutcome::Denied { reason, decided_by }
                }
                ApprovalStatus::Pending => ApprovalOutcome::Unavailable {
                    reason: "approval expiry did not resolve".to_string(),
                },
            },
            Err(error) => ApprovalOutcome::Unavailable {
                reason: error.to_string(),
            },
        },
        _ = async {
            match signal {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        } => ApprovalOutcome::Unavailable {
            reason: "approval wait was cancelled".to_string(),
        }
    }
}

fn approved(record: ApprovalRecord) -> ApprovalOutcome {
    ApprovalOutcome::Approved {
        approval_id: record.approval_id,
        args_digest: record.args_digest,
        resource_scope: record.resource_scope,
        policy_version: record.policy_version,
        profile_hash: record.profile_hash,
        permission_mode: record.permission_mode,
    }
}
