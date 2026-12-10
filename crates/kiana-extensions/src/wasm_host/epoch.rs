use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use wasmtime::Engine;

const EPOCH_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Default)]
struct Activity {
    active: usize,
    shutdown: bool,
}

#[derive(Default)]
struct ClockState {
    activity: Mutex<Activity>,
    wake: Condvar,
}

pub(crate) struct EpochClock {
    state: Arc<ClockState>,
    thread: Option<JoinHandle<()>>,
}

impl EpochClock {
    pub(crate) fn new(engine: Engine) -> std::io::Result<Self> {
        let state = Arc::new(ClockState::default());
        let worker = Arc::clone(&state);
        let thread = thread::Builder::new()
            .name("kiana-wasm-epoch".into())
            .spawn(move || {
                let mut activity = worker
                    .activity
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                loop {
                    activity = worker
                        .wake
                        .wait_while(activity, |state| !state.shutdown && state.active == 0)
                        .unwrap_or_else(PoisonError::into_inner);
                    if activity.shutdown {
                        break;
                    }
                    engine.increment_epoch();
                    (activity, _) = worker
                        .wake
                        .wait_timeout(activity, EPOCH_INTERVAL)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            })?;
        Ok(Self {
            state,
            thread: Some(thread),
        })
    }

    pub(crate) fn enter(&self) -> ActiveStore<'_> {
        let mut activity = self
            .state
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        activity.active += 1;
        if activity.active == 1 {
            self.state.wake.notify_one();
        }
        ActiveStore(self)
    }
}

impl Drop for EpochClock {
    fn drop(&mut self) {
        self.state
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown = true;
        self.state.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) struct ActiveStore<'a>(&'a EpochClock);

impl Drop for ActiveStore<'_> {
    fn drop(&mut self) {
        self.0
            .state
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_active_store_and_clock_after_mutex_poisoning() {
        let clock = EpochClock::new(Engine::default()).expect("start epoch clock");
        let active = clock.enter();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _activity = clock.state.activity.lock().unwrap();
            panic!("poison epoch activity");
        }));
        assert!(poisoned.is_err());
        assert!(clock.state.activity.is_poisoned());
        drop(active);
        let activity = clock
            .state
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(activity.active, 0);
        drop(activity);
        drop(clock);
    }
}
