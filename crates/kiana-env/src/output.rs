//! Bounded stdout queues. Control frames take priority over bulk frames at frame boundaries.
//! Queued and in-flight wire bytes share the same budget within each lane.

use crate::errors::Failure;
use crate::frame::{self, EncodedFrame, Frame};
use crate::replay::{Entry, Replay};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const CONTROL_LIMIT: usize = 4 * 1024 * 1024;
const BULK_LIMIT: usize = 4 * 1024 * 1024;
const BULK_CAPACITY: usize = 2 * frame::MAX_FRAME;

type Unsent = Option<Arc<AtomicUsize>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamKind {
    Exec,
    Pty,
    Watch,
}

struct Stream {
    kind: StreamKind,
    attachment: u64,
}

#[derive(Default)]
struct Lane {
    frames: VecDeque<(Arc<EncodedFrame>, Unsent)>,
    bytes: usize,
}

impl Lane {
    fn finished(&mut self, frame: &EncodedFrame, unsent: Unsent) {
        self.bytes -= frame.wire_len();
        if let Some(counter) = unsent {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn discard(&mut self) {
        while let Some((frame, unsent)) = self.frames.pop_front() {
            self.finished(&frame, unsent);
        }
    }

    fn push(&mut self, frame: Arc<EncodedFrame>, unsent: Unsent) {
        self.bytes += frame.wire_len();
        if let Some(counter) = &unsent {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        self.frames.push_back((frame, unsent));
    }
}

struct Queues {
    control: Lane,
    bulk: Lane,
    streams: HashMap<u32, Stream>,
    replay: Replay,
    attachment: u64,
    connected: bool,
    paused: bool,
    closed: bool,
}

impl Default for Queues {
    fn default() -> Self {
        Self {
            control: Lane::default(),
            bulk: Lane::default(),
            streams: HashMap::new(),
            replay: Replay::default(),
            attachment: 1,
            connected: true,
            paused: false,
            closed: false,
        }
    }
}

impl Queues {
    fn lane(&mut self, bulk: bool) -> &mut Lane {
        if bulk {
            &mut self.bulk
        } else {
            &mut self.control
        }
    }
}

#[derive(Default)]
pub struct Output {
    queues: Mutex<Queues>,
    queued: Condvar,
    drained: Condvar,
    detachable: bool,
}

impl Output {
    #[cfg(unix)]
    pub fn detachable() -> Self {
        Self {
            queues: Mutex::new(Queues {
                attachment: 0,
                connected: false,
                ..Queues::default()
            }),
            detachable: true,
            ..Self::default()
        }
    }

    #[cfg(unix)]
    pub fn attach(&self) -> u64 {
        let mut queues = self.lock();
        queues.paused = queues.attachment != 0;
        queues.attachment += 1;
        queues.connected = true;
        queues.attachment
    }

    #[cfg(unix)]
    pub fn disconnect(&self) {
        let mut queues = self.lock();
        self.disconnect_locked(&mut queues);
    }

    #[cfg(unix)]
    pub fn watchers(&self) -> Vec<u32> {
        self.lock()
            .streams
            .iter()
            .filter(|(_, stream)| stream.kind == StreamKind::Watch)
            .map(|(&id, _)| id)
            .collect()
    }

    fn disconnect_locked(&self, queues: &mut Queues) {
        queues.connected = false;
        queues.control.discard();
        queues.bulk.discard();
        self.queued.notify_all();
        self.drained.notify_all();
    }

    pub fn register(&self, id: u32, kind: StreamKind, attachment: u64) {
        let mut queues = self.lock();
        if kind == StreamKind::Pty {
            queues.replay.remove_pty(id);
        }
        queues.streams.insert(id, Stream { kind, attachment });
    }

    pub fn resume(&self, id: u32, after: u64) -> Result<(), Failure> {
        let mut queues = self.lock();
        if !self.detachable || !queues.connected || !queues.paused {
            return Err(Failure::new(
                "EINVAL",
                "resume requires a reattached connection awaiting replay",
            ));
        }
        if after > queues.replay.latest {
            return Err(Failure::new(
                "EINVAL",
                "resumeFromSeq is ahead of the session watermark",
            ));
        }
        let mut reply = Frame::new(
            frame::RESULT,
            id,
            json!({
                "oldestSeq": queues.replay.oldest(),
                "throughSeq": queues.replay.latest,
                "truncated": queues.replay.truncated(after),
            }),
        );
        let reply = Self::encode(&mut reply).expect("small replay reply");
        queues.bulk.push(Arc::new(reply), None);
        let Queues { replay, bulk, .. } = &mut *queues;
        for entry in replay.entries.iter().filter(|entry| entry.seq > after) {
            bulk.push(entry.frame.clone(), None);
        }
        queues.paused = false;
        self.queued.notify_one();
        Ok(())
    }

    pub fn pty_replay(&self, id: u32, after: u64) -> Result<(Value, Vec<u8>), Failure> {
        let queues = self.lock();
        if after > queues.replay.latest {
            return Err(Failure::new(
                "EINVAL",
                "resumeFromSeq is ahead of the session watermark",
            ));
        }
        let mut bytes = Vec::new();
        let mut through = after;
        for entry in queues
            .replay
            .entries
            .iter()
            .filter(|entry| entry.pty_output && entry.frame.id == id && entry.seq > after)
        {
            bytes.extend_from_slice(entry.frame.payload());
            through = entry.seq;
        }
        Ok((
            json!({
                "oldestSeq": queues.replay.oldest(),
                "throughSeq": through,
                "truncated": queues.replay.truncated(after),
            }),
            bytes,
        ))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queues> {
        self.queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn control(&self, frame: Frame) {
        self.enqueue(frame, None, false, None, || false, || {});
    }

    /// Count this sender's frame until stdout finishes writing it.
    #[cfg(test)]
    pub fn bulk(&self, frame: Frame, unsent: Unsent) {
        self.enqueue(frame, unsent, true, None, || false, || {});
    }

    pub fn bulk_with_abort(&self, frame: Frame, unsent: Unsent, should_abort: impl Fn() -> bool) {
        self.enqueue(frame, unsent, true, None, should_abort, || {});
    }

    /// Release the active request slot before its terminal reply becomes visible to the writer.
    pub fn reply(&self, frame: Frame, bulk: bool, attachment: u64, done: impl FnOnce()) {
        self.enqueue(frame, None, bulk, Some(attachment), || false, done);
    }

    fn encode(frame: &mut Frame) -> Option<EncodedFrame> {
        let (kind, id) = (frame.kind, frame.id);
        let result = if frame.payload.len() > frame::MAX_PAYLOAD {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "payload too large",
            ))
        } else {
            EncodedFrame::encode(frame)
        };
        match result {
            Ok(encoded) => Some(encoded),
            Err(error) => {
                warn_invalid(kind, id, &error);
                if matches!(kind, frame::RESULT | frame::ERROR) {
                    EncodedFrame::encode(&mut Frame::new(
                        frame::ERROR,
                        id,
                        json!({ "code": "E2BIG", "message": "response exceeds the frame budget" }),
                    ))
                    .ok()
                } else {
                    None
                }
            }
        }
    }

    fn enqueue(
        &self,
        mut frame: Frame,
        unsent: Unsent,
        mut bulk: bool,
        reply_to: Option<u64>,
        should_abort: impl Fn() -> bool,
        done: impl FnOnce(),
    ) {
        let encoded = Self::encode(&mut frame);
        let mut queues = self.lock();
        let id = frame.id;
        let stream = queues.streams.get(&id);
        let is_event = frame.kind == frame::EVENT;
        let stream_frame = is_event || reply_to.is_some();
        let pty_output = is_event
            && frame.json["kind"] == "output"
            && stream.is_some_and(|stream| stream.kind == StreamKind::Pty);
        let retain = pty_output
            || self.detachable
                && stream_frame
                && stream.is_some_and(|stream| {
                    matches!(stream.kind, StreamKind::Exec | StreamKind::Pty)
                });
        let attachment =
            reply_to.or_else(|| stream.filter(|_| is_event).map(|stream| stream.attachment));
        let mut json = frame.json;
        if self.detachable && retain {
            bulk = true;
        }
        let Some(mut frame) = encoded else {
            if reply_to.is_some() {
                queues.streams.remove(&id);
                done();
            }
            return;
        };
        let size = frame.wire_len() + usize::from(retain) * 32;
        let limit = if bulk { BULK_CAPACITY } else { CONTROL_LIMIT };
        let deliver = loop {
            if queues.closed
                || !queues.connected
                || (self.detachable
                    && if retain {
                        queues.paused
                    } else {
                        attachment.is_some_and(|a| a != queues.attachment)
                    })
            {
                break false;
            }
            let lane = queues.lane(bulk);
            // Allow a single frame larger than the lane watermark when the lane is otherwise empty.
            if lane.bytes == 0 || lane.bytes + size <= limit {
                break true;
            }
            if frame.kind == frame::PING || should_abort() {
                // A saturated control lane must never block the heartbeat's timeout check.
                break false;
            }
            queues = self
                .drained
                .wait_timeout(queues, Duration::from_millis(20))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        };
        if reply_to.is_some() {
            queues.streams.remove(&id);
            done();
        }
        let entry = retain
            .then(|| {
                let seq = queues.replay.latest + 1;
                json["seq"] = json!(seq);
                frame.replace_json(&json).ok()?;
                Some(seq)
            })
            .flatten();
        let frame = Arc::new(frame);
        if let Some(seq) = entry {
            queues.replay.push(Entry {
                seq,
                pty_output,
                frame: frame.clone(),
            });
        }
        if deliver {
            queues.lane(bulk).push(frame, unsent);
            self.queued.notify_one();
        }
    }

    pub fn wait_for_room(&self, stop: &AtomicBool) {
        let mut queues = self
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while queues.bulk.bytes > BULK_LIMIT
            && queues.connected
            && !queues.closed
            && !stop.load(Ordering::SeqCst)
        {
            queues = self
                .drained
                .wait_timeout(queues, Duration::from_millis(100))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// Stop admitting frames and let the writer drain what is already queued.
    pub fn close(&self) {
        let mut queues = self
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queues.closed = true;
        self.queued.notify_all();
        self.drained.notify_all();
    }

    pub fn is_idle(&self) -> bool {
        let queues = self
            .queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queues.control.bytes == 0 && queues.bulk.bytes == 0
    }

    /// Discard invalid frames before touching stdout. Errors from stdout itself end the connection.
    pub fn run(&self, writer: &mut impl Write) -> io::Result<()> {
        loop {
            let (frame, unsent, bulk) = {
                let mut queues = self
                    .queues
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    if let Some((frame, unsent)) = queues.control.frames.pop_front() {
                        break (frame, unsent, false);
                    }
                    if let Some((frame, unsent)) = queues.bulk.frames.pop_front() {
                        break (frame, unsent, true);
                    }
                    if queues.closed || !queues.connected {
                        return Ok(());
                    }
                    queues = self
                        .queued
                        .wait(queues)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            };
            let result = match frame.validate() {
                Ok(()) => frame.write(writer),
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    warn_invalid(frame.kind, frame.id, &error);
                    Ok(())
                }
                Err(error) => Err(error),
            };
            let mut queues = self
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queues.lane(bulk).finished(&frame, unsent);
            if result.is_err() {
                if !self.detachable {
                    queues.closed = true;
                }
                self.disconnect_locked(&mut queues);
            }
            self.drained.notify_all();
            result?;
        }
    }
}

fn warn_invalid(kind: u8, id: u32, error: &io::Error) {
    // Diagnostics cannot turn a rejected frame into a stdout-writer panic.
    let _ = writeln!(
        io::stderr().lock(),
        "kiana-env: ignoring invalid output frame {kind} for request {id}: {error}"
    );
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
