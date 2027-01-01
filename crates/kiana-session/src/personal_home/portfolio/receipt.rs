use super::*;

/// The automatic receipt contains only ledger fields. Any display of a
/// Worker answer requires a separate, explicit read from the project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Receipt {
    pub(super) work_id: i64,
    pub(super) work_uid: String,
    pub(super) run_id: Option<String>,
    pub(super) lifecycle: String,
    pub(super) evidence: usize,
    pub(super) phase: Option<u64>,
    // Version 1 receipts have no detail. Never invent worker activity or
    // infer a pass from an evidence count during migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) progress: Option<Progress>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Progress {
    pub(super) revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace_revision: Option<String>,
    pub(super) milestones: Option<u64>,
    pub(super) escalated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) blocker: Option<crate::work_context::ProjectBlocker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) lead_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) planning_revision: Option<String>,
    pub(super) worker_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stop_reason: Option<crate::subagent::SubagentStopReason>,
    pub(super) checks: Option<crate::acceptance::AcceptanceStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) check_results: Vec<checks::CheckResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) prohibitions: Vec<crate::work_d0::control::protection::Finding>,
    pub(super) worker_tokens: Option<u64>,
    pub(super) tool_calls: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) operations: Option<activity::Operations>,
    // 失败原因只记录固定类别，不记录上游原始报错。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) execution: Option<crate::subagent::WorkExecutionEvidence>,
}

impl Receipt {
    pub(super) fn token_stop_prefix(&self) -> String {
        let Some(progress) = self
            .progress
            .as_ref()
            .filter(|p| p.stop_reason == Some(crate::subagent::SubagentStopReason::TokenCapped))
        else {
            return String::new();
        };
        let notice = progress
            .execution
            .and_then(crate::subagent::WorkExecutionEvidence::token_stop_notice)
            .unwrap_or_else(|| "用到了 token 上限，助手已停止。".into());
        format!("{notice} ")
    }

    pub(super) fn approval_expired(&self) -> bool {
        self.progress
            .as_ref()
            .and_then(|p| p.reason_code.as_deref())
            == Some(kiana_pm_core::reasons::APPROVAL_EXPIRED)
    }

    pub(super) fn has_execution_evidence(&self) -> bool {
        self.progress
            .as_ref()
            .is_some_and(|p| p.execution.is_some())
    }

    pub(super) fn valid(&self, criteria_count: usize, version: u32) -> bool {
        use crate::subagent::work_store::WorkLifecycle;
        self.work_id > 0
            && (version >= APPROVAL_EXPIRY_VERSION || !self.approval_expired())
            && valid_text(&self.work_uid, 128)
            && self.run_id.as_ref().is_none_or(|id| valid_text(id, 128))
            && WorkLifecycle::parse(&self.lifecycle).is_some_and(|s| s.as_str() == self.lifecycle)
            && self.progress.as_ref().is_none_or(|p| {
                p.operations.as_ref().is_none_or(|o| o.valid(self.evidence))
                    && p.execution.is_none_or(|execution| {
                        version >= EXECUTION_EVIDENCE_VERSION
                            && self.run_id.is_some()
                            && execution.valid_for(
                                p.worker_status.as_deref(),
                                p.stop_reason,
                                p.checks,
                                self.evidence == 0 && p.tool_calls == Some(0),
                            )
                    })
                    && p.reason_code
                        .as_deref()
                        .is_none_or(kiana_pm_core::reasons::is_known)
                    && p.workspace_revision
                        .as_deref()
                        .is_none_or(crate::receipt::valid_revision)
                    && p.planning_revision
                        .as_deref()
                        .is_none_or(crate::receipt::valid_revision)
                    && (p.escalated || p.blocker.is_none())
                    && p.stop_reason != Some(crate::subagent::SubagentStopReason::ApprovalExpired)
                    && (p.stop_reason.is_none()
                        || self.run_id.is_some() && p.worker_status.as_deref() == Some("failed"))
                    && (p.check_results.is_empty()
                        || (self.run_id.is_some()
                            && checks::consistent(&p.check_results, criteria_count, p.checks)))
                    && p.prohibitions.iter().all(|f| {
                        self.run_id.is_some()
                            && f.intent > 0
                            && f.clause_id
                                .as_str()
                                .strip_prefix("must-not-")
                                .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n > 0))
                    })
                    && p.milestones.is_none_or(|n| n <= 6)
                    && p.worker_status.as_deref().is_none_or(|s| {
                        matches!(
                            s,
                            "running"
                                | "success"
                                | "failed"
                                | "suspended"
                                | "cancelled"
                                | "timed_out"
                                | "skipped"
                        )
                    })
            })
    }
}
