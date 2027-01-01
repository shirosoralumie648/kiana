use super::{Page, Ui};
use crate::terminal_ui::Screen;
use crate::terminal_ui::idle_cpu::{IdleCpuSampler, MIN_IDLE_WINDOW};
use crate::terminal_ui::wait::{Wakes, earliest};
use kiana_session::AgentSession;
use std::time::{Duration, Instant};

impl Ui {
    pub(super) fn idle_for_metrics(&self) -> bool {
        !self.busy()
    }

    pub(super) async fn poll_notices(&mut self, area: Option<(usize, usize)>) -> bool {
        let Some((cols, rows)) = area else {
            return false;
        };
        let visible = cols >= 24 && rows > 8;
        let reminders = visible && self.poll_reminders().await;
        reminders | self.poll_home_notices(visible && rows >= 12).await
    }

    pub(super) fn notice_deadline(
        &self,
        now: Instant,
        area: Option<(usize, usize)>,
    ) -> Option<Instant> {
        let (cols, rows) = area?;
        let visible = cols >= 24 && rows > 8;
        let base_open = !self.quit
            && !self.approvals.active()
            && self.help.is_none()
            && self.controls.is_none()
            && !self.ultra.visible()
            && self.cmd.is_none()
            && self.search.is_none();
        let reminders_active = visible && base_open;
        let unlocks_active = visible
            && rows >= 12
            && self.page == Page::Home
            && base_open
            && self.form.is_none()
            && self.reminders.owner.is_some();
        let mut deadline =
            self.reminders
                .next_deadline(now, reminders_active, visible && !self.quit);
        deadline = earliest(deadline, self.unlocks.next_deadline(now, unlocks_active));
        earliest(
            deadline,
            self.pr_watches
                .deadline(now, self.pr_watches_active(visible && rows >= 12)),
        )
    }

    fn next_deadline(&self, now: Instant, area: Option<(usize, usize)>) -> Option<Instant> {
        let mut deadline = self.notice_deadline(now, area);
        if let Some(at) = self.quit_confirmation {
            deadline = earliest(deadline, Some(at + Duration::from_secs(2)));
        }
        if self.pending.is_some() {
            deadline = earliest(deadline, Some(now + Duration::from_millis(25)));
        }
        deadline = earliest(deadline, self.approvals.next_deadline(now));
        deadline = earliest(deadline, self.ultra.next_deadline(now));
        deadline = earliest(deadline, self.local.next_deadline(now));
        deadline = earliest(deadline, self.handoff.next_deadline(now));
        if let Some(controls) = &self.controls {
            deadline = earliest(deadline, controls.next_deadline(now));
        }
        deadline
    }

    pub(super) fn refresh_due(&mut self) -> bool {
        let chat_changed = self.sync_chat();
        let before = self.refresh_error.clone();
        let changed = match self.refresh() {
            Ok(changed) => changed || self.refresh_error != before,
            Err(e) => {
                let changed = self.refresh_error.as_deref() != Some(e.as_str());
                self.refresh_error = Some(e);
                changed
            }
        };
        chat_changed || changed
    }
}

pub(super) fn record_idle_window(idle: &mut Option<IdleCpuSampler>, session: &AgentSession) {
    if let Some(sampler) = idle.take()
        && let Some(percent) = sampler.finish_after(MIN_IDLE_WINDOW)
    {
        session.record_idle_cpu_percent(percent);
    }
}

pub(super) async fn idle_wait(
    ui: &Ui,
    screen: &Screen,
    wakes: &mut Wakes,
    next: Instant,
    idle: &mut Option<IdleCpuSampler>,
) {
    let now = Instant::now();
    let deadline = earliest(
        earliest(
            screen.next_deadline(),
            ui.next_deadline(now, screen.visible_size()),
        ),
        Some(next),
    );
    if idle.is_none() && ui.idle_for_metrics() {
        *idle = Some(IdleCpuSampler::start());
    }
    wakes.wait_until(deadline).await;
}
