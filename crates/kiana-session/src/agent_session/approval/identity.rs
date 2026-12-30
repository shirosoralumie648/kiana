//! Stable approval instance identity and bound decisions.
use super::*;

impl AgentSession {
    /// Return the stable opaque identity for the current approval.
    /// A missing versioned nonce is persisted before publication to recover old or interrupted requests.
    pub fn approval_instance_id(
        &self,
        expected: &crate::approval_broker::ApprovalView,
    ) -> Option<String> {
        self.core.with_session_mut(|manager| {
            let mut branch = manager.get_branch(None);
            let current = crate::approval_broker::fold_approvals(&branch, crate::approval_broker::now_ms())
                .into_iter().find(|view| view.record.approval_id == expected.record.approval_id)?;
            if &current != expected || !current.status.is_pending() { return None; }
            let id = &expected.record.approval_id;
            let requests = branch.iter().filter_map(crate::approval_broker::parse_request)
                .filter(|record| &record.approval_id == id).count();
            let nonces = branch.iter().filter(|entry| matches!(entry,
                kiana_session_core::session_manager::SessionEntry::Custom(custom)
                if custom.custom_type == "kiana.approval.instance.v1"
                && custom.data.as_ref().and_then(|v| v.get("approvalId")).and_then(|v| v.as_str()) == Some(id.as_str())
            )).count();
            if requests != 1 { return None; }
            // Recover legacy or interrupted requests before publishing any card.
            if nonces == 0 {
                if manager.is_read_only() { return None; }
                if let Err(error) = manager.append_custom_entry("kiana.approval.instance.v1", Some(serde_json::json!({
                    "approvalId": id, "nonce": uuid::Uuid::new_v4().to_string(),
                }))) {
                    kiana_core::tracing::warn!(%error, "cannot persist approval instance identity");
                    return None;
                }
                branch = manager.get_branch(None);
            }
            crate::approval_broker::approval_instance_id(&branch, expected)
        })
    }

    /// Apply a decision only while the inspected approval remains pending and unchanged.
    pub async fn decide_work_bound(
        &self,
        expected: &crate::approval_broker::ApprovalView,
        instance_id: &str,
        decision: crate::approval_broker::ApprovalDecisionKind,
        actor: &str,
        reason: Option<String>,
    ) -> Result<crate::approval_broker::ApprovalView, AgentSessionError> {
        self.core
            .decide_approval_bound(
                &expected.record.approval_id,
                decision,
                actor,
                reason,
                Some((expected, instance_id)),
            )
            .await
    }
}
