//! Stable journal encoding for approval requests and their decisions.

use super::*;

/// 构造 `append_custom_entry` 的请求 data（camelCase 键）。
pub fn request_data(record: &ApprovalRecord) -> JsonValue {
    serde_json::json!({
        "approvalId": record.approval_id,
        "workUid": record.work_uid,
        "workId": record.work_id,
        "runId": record.run_id,
        "toolCallId": record.tool_call_id,
        "tool": record.tool,
        "prompt": record.prompt,
        "reason": record.reason,
        "argsDigest": record.args_digest,
        "resourceScope": record.resource_scope,
        "policyVersion": record.policy_version,
        "profileHash": record.profile_hash,
        "permissionMode": record.permission_mode,
        "createdAtMs": record.created_at_ms,
        "expiresAtMs": record.expires_at_ms,
    })
}

/// 构造 `append_custom_entry` 的决定 data。
pub fn decision_data(record: &ApprovalDecisionRecord) -> JsonValue {
    serde_json::json!({
        "approvalId": record.approval_id,
        "decision": record.decision.as_str(),
        "decidedBy": record.decided_by,
        "decidedAtMs": record.decided_at_ms,
        "reason": record.reason,
    })
}

/// 从一条 custom entry 解析审批请求。
pub fn parse_request(entry: &SessionEntry) -> Option<ApprovalRecord> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != APPROVAL_REQUEST_CUSTOM_TYPE {
        return None;
    }
    serde_json::from_value(custom.data.clone()?).ok()
}

/// 从一条 custom entry 解析审批决定。
pub fn parse_decision(entry: &SessionEntry) -> Option<ApprovalDecisionRecord> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != APPROVAL_DECISION_CUSTOM_TYPE {
        return None;
    }
    serde_json::from_value(custom.data.clone()?).ok()
}

/// The first terminal callback determines why the Run stopped. A concurrent
/// request can expire after a denial, or be approved before another expires.
pub(crate) fn run_stopped_by_expiry(
    stop: Option<&str>,
    work_uid: &str,
    work_id: i64,
    run_id: &str,
    entries: impl FnOnce() -> Vec<SessionEntry>,
) -> bool {
    stop == Some("approval_expired")
        && fold_approvals(&entries(), now_ms())
            .into_iter()
            .any(|view| {
                view.record.work_uid.as_deref() == Some(work_uid)
                    && view.record.work_id == work_id
                    && view.record.run_id == run_id
                    && view.decision.is_some_and(|d| {
                        d.decision == ApprovalDecisionKind::Expired && d.decided_by == "policy"
                    })
            })
}
