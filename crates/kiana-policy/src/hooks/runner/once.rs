//! 原子登记单次钩子，并在成功完成时消费该登记。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::hooks::audit::HookAuditOutcome;

#[derive(Debug, Default)]
pub(super) struct OnceHooks(Arc<Mutex<OnceState>>);

#[derive(Debug, Default)]
struct OnceState {
    in_flight: HashMap<usize, watch::Receiver<()>>,
    consumed_once: HashSet<usize>,
}

pub(super) enum OnceReservation {
    Acquired(OncePermit),
    Busy(watch::Receiver<()>),
    Consumed,
}

impl OnceHooks {
    pub(super) fn reserve(&self, index: usize) -> OnceReservation {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.consumed_once.contains(&index) {
            return OnceReservation::Consumed;
        }
        if let Some(completed) = state.in_flight.get(&index) {
            return OnceReservation::Busy(completed.clone());
        }
        let (completion, completed) = watch::channel(());
        state.in_flight.insert(index, completed);
        OnceReservation::Acquired(OncePermit {
            state: Arc::clone(&self.0),
            index,
            success: false,
            _completion: completion,
        })
    }
}

pub(super) struct OncePermit {
    state: Arc<Mutex<OnceState>>,
    index: usize,
    success: bool,
    // Drop wakes all waiters after updating the shared state.
    _completion: watch::Sender<()>,
}

impl OncePermit {
    pub(super) fn finish(mut self, outcome: HookAuditOutcome) {
        self.success = outcome == HookAuditOutcome::Success;
    }
}

impl Drop for OncePermit {
    fn drop(&mut self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.in_flight.remove(&self.index);
        if self.success {
            state.consumed_once.insert(self.index);
        }
    }
}
