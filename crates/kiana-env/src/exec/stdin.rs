use crate::errors::Failure;
use crate::frame::MAX_FRAME;
use crate::sys;
use std::collections::VecDeque;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

const MAX_PENDING_STDIN_BYTES: usize = MAX_FRAME;
const MAX_PENDING_STDIN_FRAMES: usize = 256;

#[derive(Default)]
pub(super) struct InputPipe {
    state: Mutex<InputState>,
    changed: Condvar,
    stopped: AtomicBool,
}

#[derive(Default)]
struct InputState {
    queued: VecDeque<Vec<u8>>,
    pending_bytes: usize,
    eof: bool,
}

impl InputPipe {
    pub(super) fn write(&self, payload: Vec<u8>, eof: bool) -> Result<(), Failure> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.eof || self.stopped.load(Ordering::Relaxed) {
            return Err(Failure::new("EPIPE", "the command's stdin is closed"));
        }
        if !payload.is_empty() {
            if payload.len() > MAX_PENDING_STDIN_BYTES - state.pending_bytes
                || state.queued.len() >= MAX_PENDING_STDIN_FRAMES
            {
                return Err(Failure::new(
                    "EAGAIN",
                    "stdin is busy; retry the same frame when the command has consumed input",
                ));
            }
            state.pending_bytes += payload.len();
            state.queued.push_back(payload);
        }
        state.eof = eof;
        self.changed.notify_one();
        Ok(())
    }

    pub(super) fn stop(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.stopped.store(true, Ordering::Relaxed);
        state.queued.clear();
        self.changed.notify_one();
    }

    pub(super) fn drain(&self, mut stdin: ChildStdin) {
        while let Some(bytes) = self.next() {
            if sys::write_stdin(&mut stdin, &bytes, &self.stopped).is_err() {
                break;
            }
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.pending_bytes -= bytes.len();
        }
        self.stop();
    }

    fn next(&self) -> Option<Vec<u8>> {
        let mut state = self
            .changed
            .wait_while(
                self.state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                |state| {
                    state.queued.is_empty() && !state.eof && !self.stopped.load(Ordering::Relaxed)
                },
            )
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.queued.pop_front()
    }
}
