//! Wire frames retained across a transport interruption.

use crate::frame::EncodedFrame;
use std::collections::VecDeque;
use std::sync::Arc;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAMES: usize = 4096;

pub(super) struct Entry {
    pub seq: u64,
    pub pty_output: bool,
    pub frame: Arc<EncodedFrame>,
}

#[derive(Default)]
pub(super) struct Replay {
    pub entries: VecDeque<Entry>,
    pub latest: u64,
    bytes: usize,
}

impl Replay {
    pub fn push(&mut self, entry: Entry) {
        self.latest = entry.seq;
        self.bytes += entry.frame.wire_len();
        self.entries.push_back(entry);
        while self.bytes > MAX_BYTES || self.entries.len() > MAX_FRAMES {
            let evicted = self.entries.pop_front().expect("over budget");
            self.bytes -= evicted.frame.wire_len();
        }
    }

    pub fn oldest(&self) -> u64 {
        self.entries
            .front()
            .map_or(self.latest + 1, |entry| entry.seq)
    }

    pub fn truncated(&self, after: u64) -> bool {
        after.saturating_add(1) < self.oldest()
    }

    // A replacement PTY using the same ID must not surface output from the previous terminal.
    pub fn remove_pty(&mut self, id: u32) {
        for entry in &mut self.entries {
            if entry.frame.id == id {
                entry.pty_output = false;
            }
        }
    }
}
