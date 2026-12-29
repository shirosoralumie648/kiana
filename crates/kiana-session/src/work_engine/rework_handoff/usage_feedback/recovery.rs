//! Recover an explicitly recorded feedback rework operation.

use super::{UsageFeedback, WorkEngine, WorkEngineError, WorkUid};

impl WorkEngine {
    pub(super) async fn finish_pending_usage_rework(
        &self,
        uid: &WorkUid,
        session: &str,
        feedback: &UsageFeedback,
    ) -> Result<u64, WorkEngineError> {
        use crate::work_d0::control::{ReviewDisposition, WorkControlChange};
        use kiana_session_core::work_protocol::commands::WorkCommand;

        let pending = feedback.pending_rework.as_ref().ok_or_else(|| {
            WorkEngineError::State("Feedback has no pending rework operation.".into())
        })?;
        let reason = feedback
            .outcome
            .rework_reason
            .as_deref()
            .ok_or_else(|| WorkEngineError::State("Feedback has no rework reason.".into()))?;
        let record = self.status_uid(uid).await?;
        if self.session().session_id() != session || !record.is_writable_by(session) {
            return Err(WorkEngineError::Refused(
                "Work ownership changed; review this feedback.".into(),
            ));
        }
        let header = record.projected_header().ok_or_else(|| {
            WorkEngineError::State("Work history is unavailable; review this feedback.".into())
        })?;
        if header.work_uid != feedback.work_uid || header.owner_epoch != pending.owner_epoch {
            return Err(WorkEngineError::Refused(
                "Work ownership changed; review this feedback.".into(),
            ));
        }
        let last = header.control.last_change.as_ref();
        let committed = last.is_some_and(|change| {
            change.command_id == pending.command_id
                && change.actor == "user"
                && change.command == WorkCommand::ReviewRequestChange
                && change.payload["reason"].as_str() == Some(reason)
        });
        let requested_at_ms = if committed {
            if header.control.review.disposition != ReviewDisposition::ChangeRequested {
                return Err(WorkEngineError::State(
                    "The feedback rework was superseded; review it manually.".into(),
                ));
            }
            last.ok_or_else(|| {
                WorkEngineError::State("Committed rework change is unavailable.".into())
            })?
            .at_ms
        } else {
            if last.is_some_and(|change| change.command_id == pending.command_id) {
                return Err(WorkEngineError::State(
                    "The rework operation identity conflicts with the latest Work change.".into(),
                ));
            }
            if let Some(current) = &record.current {
                let history = self.control_history(uid, current.journal_cursor).await?;
                if let Some(change) = history
                    .iter()
                    .find(|change| change.command_id == pending.command_id)
                {
                    let message = if change.actor == "user"
                        && change.command == WorkCommand::ReviewRequestChange
                        && change.payload["reason"].as_str() == Some(reason)
                    {
                        "The rework request was submitted but later Work changes superseded it; review it manually."
                    } else {
                        "The rework operation identity conflicts with Work history."
                    };
                    return Err(WorkEngineError::State(message.into()));
                }
            }
            if header.revision != pending.expected_revision {
                return Err(WorkEngineError::State(
                    "Work changed while the rework request was pending; review it manually before retrying.".into(),
                ));
            }
            if header.control.review.disposition == ReviewDisposition::ChangeRequested {
                return Err(WorkEngineError::Refused(
                    "Another change request is pending.".into(),
                ));
            }
            let at_ms = crate::approval_broker::now_ms();
            let change = WorkControlChange {
                command: WorkCommand::ReviewRequestChange,
                payload: serde_json::json!({"reason":reason}),
                actor: "user".into(),
                at_ms,
                command_id: pending.command_id.clone(),
                submission: None,
            };
            self.apply_control_record(&record, change).await?;
            at_ms
        };
        self.session()
            .record_usage_rework_history(
                session,
                header.work_id,
                uid.as_str(),
                reason,
                &pending.command_id,
            )
            .map_err(WorkEngineError::State)?;
        Ok(requested_at_ms)
    }
}
