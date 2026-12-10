use std::collections::VecDeque;

use super::{ModalArbiter, ModalKind};

impl ModalArbiter {
    pub(crate) fn remove_approval_at(&mut self, position: usize) {
        self.remove_at(ModalKind::Approval, position, |arbiter| {
            &mut arbiter.approvals
        });
    }

    pub(crate) fn remove_ask_user_at(&mut self, position: usize) {
        self.remove_at(ModalKind::AskUser, position, |arbiter| {
            &mut arbiter.ask_users
        });
    }

    // A position includes the active modal when it belongs to this queue.
    fn remove_at<T>(
        &mut self,
        kind: ModalKind,
        position: usize,
        queue: impl FnOnce(&mut Self) -> &mut VecDeque<T>,
    ) {
        let active = usize::from(self.active_kind() == Some(kind));
        if let Some(index) = position.checked_sub(active) {
            let _ = queue(self).remove(index);
        } else {
            self.active = None;
            self.promote_if_idle();
        }
    }
}
