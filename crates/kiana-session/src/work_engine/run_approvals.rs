//! Read-only approval counts. A decision to allow a tool is not proof
//! that it ran. The execution receipt is recorded independently.

use super::{BTreeMap, WorkEngine, WorkHeader};
use crate::approval_broker::{ApprovalStatus, ApprovalView};

/// Decisions visible on the current session branch for one Work run.
#[derive(Default, serde::Serialize)]
pub struct RunApprovals {
    pub pending: usize,
    pub approved: usize,
    pub denied: usize,
    pub expired: usize,
}

impl WorkEngine {
    /// Project only recorded decisions for runs of an already visible header.
    /// Never infer ownership from a numeric ID alone, or from a task label.
    pub async fn run_approvals(&self, work: &WorkHeader) -> BTreeMap<String, RunApprovals> {
        self.run_approvals_from_views(work, &self.session.pending_approvals(true).await)
    }

    /// Reuse the current branch's folded approval inbox for a single snapshot.
    pub fn run_approvals_from_views(
        &self,
        work: &WorkHeader,
        views: &[ApprovalView],
    ) -> BTreeMap<String, RunApprovals> {
        let mut by_run = BTreeMap::<String, RunApprovals>::new();
        if work.runs.is_empty()
            || work.reference_only
            || work.owner_conversation_id != self.session.session_id()
        {
            return by_run;
        }
        for view in views {
            let record = &view.record;
            if record.work_id != work.work_id.0
                || record.work_uid.as_ref() != Some(&work.work_uid)
                || !work.runs.contains_key(&record.run_id)
            {
                continue;
            }
            let counts = by_run.entry(record.run_id.clone()).or_default();
            match view.status {
                ApprovalStatus::Pending => counts.pending += 1,
                ApprovalStatus::ApprovedPendingExecution => counts.approved += 1,
                ApprovalStatus::Denied => counts.denied += 1,
                ApprovalStatus::Expired => counts.expired += 1,
            }
        }
        by_run
    }
}
