use super::{Picker, Ui};
use crate::terminal_ui::Screen;
use crate::terminal_ui::idle_cpu::{IdleCpuSampler, MIN_IDLE_WINDOW};
use crate::terminal_ui::wait::earliest;
use kiana_session::AgentSession;
use std::time::{Duration, Instant};

impl Ui {
    pub(super) fn idle_for_metrics(&self) -> bool {
        !self.busy() && !self.overlay_open() && !self.account.pending()
    }

    pub(super) fn wait_deadline(
        &self,
        screen: &Screen,
        last: Instant,
        now: Instant,
    ) -> Option<Instant> {
        let deadline = earliest(screen.next_deadline(), self.next_deadline(now));
        if self.busy() {
            earliest(deadline, Some(last + Duration::from_millis(250)))
        } else {
            deadline
        }
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let mut deadline = self.pending_key.as_ref().map(super::PendingKey::deadline);
        deadline = earliest(
            deadline,
            self.interruption.as_ref().and_then(|p| p.deadline()),
        );
        deadline = earliest(deadline, self.review_deadline(now));
        deadline = earliest(deadline, self.goal.next_deadline(now));
        deadline = earliest(deadline, self.approvals.next_deadline(now));
        deadline = earliest(deadline, self.ultra.next_deadline(now));
        deadline = earliest(deadline, self.catalog.next_deadline(now));
        deadline = earliest(deadline, self.account.next_deadline(now));
        if let Some(run) = &self.approval {
            deadline = earliest(deadline, run.next_deadline(now));
        }
        deadline = earliest(deadline, self.flow.next_deadline(now));
        deadline = earliest(deadline, self.sessions.next_deadline(now));
        deadline = earliest(deadline, self.files.next_deadline(now));
        if self.local_project {
            deadline = earliest(deadline, self.paths.next_deadline(now));
        }
        deadline = earliest(deadline, self.follower.next_deadline());
        deadline = earliest(
            deadline,
            self.manager.next_deadline(
                now,
                matches!(self.picker, Some(Picker::Resources | Picker::Skills)),
            ),
        );
        if let Some(view) = &self.diff {
            deadline = earliest(deadline, view.next_deadline(now));
        }
        if let Some(draft) = &self.init {
            deadline = earliest(deadline, draft.next_deadline(now));
        }
        if let Some(wizard) = &self.upstream {
            deadline = earliest(deadline, wizard.next_deadline(now));
        }
        deadline
    }
}

pub(super) fn record_idle_window(idle: &mut Option<IdleCpuSampler>, session: &AgentSession) {
    if let Some(sampler) = idle.take()
        && let Some(percent) = sampler.finish_after(MIN_IDLE_WINDOW)
    {
        session.record_idle_cpu_percent(percent);
    }
}
