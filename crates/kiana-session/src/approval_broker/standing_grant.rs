use super::*;

impl ApprovalBrokerHandle {
    pub fn can_offer_standing_grant(&self, approval_id: &str) -> bool {
        self.waiters
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(approval_id)
            .is_some_and(|waiter| waiter.grant_eligible)
    }
}

pub(super) fn find(
    entries: &[SessionEntry],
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
            Ok(ApprovalDecisionKind::Denied) => ApprovalOutcome::Denied {
                reason: "approval denied by user".to_string(),
            },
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
                ApprovalStatus::Denied => ApprovalOutcome::Denied {
                    reason: view.decision.and_then(|decision| decision.reason)
                        .unwrap_or_else(|| "approval denied".to_string()),
                },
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
