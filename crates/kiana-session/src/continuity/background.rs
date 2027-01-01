//! Read-only observation and scoped delivery of background receipts.
use super::*;

impl ContinuityRuntime {
    pub(crate) fn take_scoped_background(
        &self,
        parent_session_id: &str,
        active_work_id: Option<i64>,
        active_work_uid: Option<&str>,
        work_runs_only: bool,
    ) -> Vec<BackgroundTaskNotification> {
        let Some(journal) = self.background_journal.as_ref() else {
            return Vec::new();
        };
        let notifications = journal.take_scoped(
            parent_session_id,
            active_work_id,
            active_work_uid,
            work_runs_only,
        );
        self.track_pending_background_acks(&notifications);
        notifications
    }

    pub(crate) fn pending_agent_commands(&self, sid: &str) -> Vec<(String, u64)> {
        self.background_journal
            .as_ref()
            .map(|j| j.pending_agent_commands(sid))
            .unwrap_or_default()
    }

    pub(crate) fn background_ready(&self, sid: &str) -> Option<BackgroundReady> {
        let j = self.background_journal.as_ref()?;
        Some(j.ready_snapshot(sid))
    }
}
