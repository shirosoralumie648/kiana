//! Motion scheduling and timed frame flushes on the alternate screen.

use super::*;

impl TuiAltScreen {
    /// Shared unified [`MotionScheduler`](crate::motion::MotionScheduler) attached to this TUI.
    pub fn motion_scheduler(&self) -> Rc<crate::motion::MotionScheduler> {
        self.base.motion_scheduler()
    }

    /// Replace the attached [`MotionScheduler`](crate::motion::MotionScheduler).
    pub fn set_motion_scheduler(&mut self, scheduler: Rc<crate::motion::MotionScheduler>) {
        self.base.set_motion_scheduler(scheduler);
    }

    /// Earliest relative wakeup delay (in milliseconds) from the attached
    /// [`MotionScheduler`](crate::motion::MotionScheduler), or `None` when stopped, idle,
    /// hidden, or in `Static` intensity.
    pub fn motion_next_deadline_ms(&self) -> Option<u64> {
        self.base.motion_next_deadline_ms()
    }

    pub(super) fn flush_frame(&self, buffer: &str) {
        let flush_start_ms = self.base.motion_clock_now_ms();
        self.terminal_write(buffer);
        let flush_elapsed_ms = (self.base.motion_clock_now_ms() - flush_start_ms).max(0.0);
        self.base.record_motion_frame_flush(flush_elapsed_ms);
    }
}
