use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::keys::{is_key_release, is_key_repeat, matches_key};

use super::{BRACKETED_PASTE_END, BRACKETED_PASTE_START};

pub(super) const PASTE_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const MAX_PASTE_BYTES: usize = 1024 * 1024;

thread_local! {
    static START_WAKEUP: RefCell<Option<PasteWakeup>> = const { RefCell::new(None) };
}

/// Shares a parser's deadline with the TUI even when the terminal is wrapped by the host.
#[derive(Clone, Default)]
pub(crate) struct PasteWakeup(Arc<Mutex<Option<Instant>>>);

impl PasteWakeup {
    /// A terminal starts synchronously. Give its stdin buffer access to this TUI's wakeup while
    /// the start call passes through the wrappers, and restore any outer registration on unwind.
    pub(crate) fn register_during_start(&self, start: impl FnOnce()) {
        struct Restore(Option<PasteWakeup>);
        impl Drop for Restore {
            fn drop(&mut self) {
                START_WAKEUP.replace(self.0.take());
            }
        }
        let _restore = Restore(START_WAKEUP.replace(Some(self.clone())));
        start();
    }

    pub(crate) fn delay_ms(&self) -> Option<f64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map(|deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    * 1000.0
            })
    }

    fn set(&self, deadline: Option<Instant>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = deadline;
    }
}

struct RegisteredWakeup(PasteWakeup);

impl Drop for RegisteredWakeup {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

#[derive(Default)]
pub(crate) struct BracketedPaste {
    content: String,
    deadline: Option<Instant>,
    wakeup: Option<RegisteredWakeup>,
    end_prefix_len: usize,
    interrupted: bool,
    truncated: bool,
}

pub(crate) enum PasteChunk<'a> {
    Data(&'a str),
    Paste(String),
    Pending,
}

impl BracketedPaste {
    pub(super) fn from_terminal_start() -> Self {
        Self {
            wakeup: START_WAKEUP.take().map(RegisteredWakeup),
            ..Self::default()
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn clear(&mut self) {
        self.finish();
    }

    pub(crate) fn poll_timeout(&mut self, now: Instant) -> Option<String> {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return Some(self.finish());
        }
        None
    }

    /// Consume one item and return any unconsumed input. Callers should poll the timeout before
    /// passing a new chunk, so the first keystroke after an interruption is handled normally.
    pub(crate) fn next_chunk<'a>(
        &mut self,
        now: Instant,
        data: &'a str,
    ) -> (PasteChunk<'a>, &'a str) {
        if self.deadline.is_some() {
            return self.consume(now, data);
        }

        // Ignore a closing marker that arrives after recovery, even if a new key shares its chunk.
        if let Some(rest) = data.strip_prefix(BRACKETED_PASTE_END) {
            return (PasteChunk::Pending, rest);
        }
        if let Some(rest) = data.strip_prefix(BRACKETED_PASTE_START) {
            self.set_deadline(Some(now + PASTE_IDLE_TIMEOUT));
            return self.consume(now, rest);
        }
        let nearest_marker = [BRACKETED_PASTE_START, BRACKETED_PASTE_END]
            .into_iter()
            .filter_map(|marker| data.find(marker))
            .min()
            .unwrap_or(data.len());
        let (text, rest) = data.split_at(nearest_marker);
        (PasteChunk::Data(text), rest)
    }

    fn consume<'a>(&mut self, now: Instant, data: &'a str) -> (PasteChunk<'a>, &'a str) {
        if data.is_empty() {
            return (PasteChunk::Pending, "");
        }

        // Match separate key events (or two adjacent legacy bytes), not Ctrl+C inside paste text.
        if data == "\x03\x03" {
            return (PasteChunk::Paste(self.finish()), "");
        }
        if matches_key(data, "ctrl+c") {
            if !is_key_release(data) && !is_key_repeat(data) {
                if self.interrupted {
                    return (PasteChunk::Paste(self.finish()), "");
                }
                self.interrupted = true;
            }
            return (PasteChunk::Pending, "");
        }
        self.interrupted = false;

        // Keep discarding any excess until the delimiter or until the stream stalls. Otherwise
        // a slow, oversized paste could feed its remaining text and Enter keys as input.
        self.set_deadline(Some(now + PASTE_IDLE_TIMEOUT));

        if self.end_prefix_len > 0 {
            let missing = &BRACKETED_PASTE_END[self.end_prefix_len..];
            if let Some(rest) = data.strip_prefix(missing) {
                return (PasteChunk::Paste(self.finish()), rest);
            }
            if missing.starts_with(data) {
                self.end_prefix_len += data.len();
                return (PasteChunk::Pending, "");
            }
            self.append(&BRACKETED_PASTE_END[..self.end_prefix_len]);
            self.end_prefix_len = 0;
        }

        if let Some((text, rest)) = data.split_once(BRACKETED_PASTE_END) {
            self.append(text);
            return (PasteChunk::Paste(self.finish()), rest);
        }

        // Hold at most five potential delimiter bytes outside the bounded payload.
        self.end_prefix_len = (1..BRACKETED_PASTE_END.len())
            .rev()
            .find(|&len| data.ends_with(&BRACKETED_PASTE_END[..len]))
            .unwrap_or(0);
        self.append(&data[..data.len() - self.end_prefix_len]);
        (PasteChunk::Pending, "")
    }

    fn append(&mut self, text: &str) {
        if self.truncated {
            return;
        }
        let remaining = MAX_PASTE_BYTES - self.content.len();
        let limit = text.floor_char_boundary(remaining);
        self.content.push_str(&text[..limit]);
        self.truncated = limit < text.len();
    }

    fn finish(&mut self) -> String {
        // A partial closing delimiter is framing, so leave it out of recovered input.
        self.set_deadline(None);
        self.end_prefix_len = 0;
        self.interrupted = false;
        self.truncated = false;
        std::mem::take(&mut self.content)
    }

    fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
        if let Some(wakeup) = &self.wakeup {
            wakeup.0.set(deadline);
        }
    }
}
