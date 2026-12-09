use std::sync::{Arc, Condvar, Mutex};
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
                let mut activity = worker.activity.lock().unwrap();
                loop {
                    activity = worker
                        .wake
                        .wait_while(activity, |state| !state.shutdown && state.active == 0)
                        .unwrap();
                    if activity.shutdown {
                        break;
                    }
                    engine.increment_epoch();
                    (activity, _) = worker.wake.wait_timeout(activity, EPOCH_INTERVAL).unwrap();
                }
            })?;
        Ok(Self {
            state,
            thread: Some(thread),
        })
    }

    pub(crate) fn enter(&self) -> ActiveStore<'_> {
        let mut activity = self.state.activity.lock().unwrap();
        activity.active += 1;
        if activity.active == 1 {
            self.state.wake.notify_one();
        }
        ActiveStore(self)
    }
}

impl Drop for EpochClock {
    fn drop(&mut self) {
        self.state.activity.lock().unwrap().shutdown = true;
        self.state.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) struct ActiveStore<'a>(&'a EpochClock);

impl Drop for ActiveStore<'_> {
    fn drop(&mut self) {
        self.0.state.activity.lock().unwrap().active -= 1;
    }
}
