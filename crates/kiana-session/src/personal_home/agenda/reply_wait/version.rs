use super::*;

impl Waits {
    pub(super) fn required_schema(&self) -> u32 {
        if self.waits.iter().any(|w| {
            !w.goals.is_empty() || w.goal_reply.is_some() || w.status == ReplyWaitStatus::Completed
        }) {
            4
        } else if self.waits.iter().any(|w| {
            w.mode != ReplyMode::Any
                || w.automatic_reply.is_some()
                || w.uncertain_reply.is_some()
                || !w.prior_uncertain.is_empty()
                || w.manually_confirmed
        }) {
            3
        } else if self.waits.iter().any(|w| {
            !w.prior_evidence.is_empty()
                || (w.status == ReplyWaitStatus::Answered && w.last_reason.is_some())
                || w.evidence
                    .as_ref()
                    .is_some_and(|e| e.late != (e.sent_at_unix > w.deadline_at))
        }) {
            2
        } else {
            1
        }
    }
}
