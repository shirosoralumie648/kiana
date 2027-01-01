//! One bounded FIFO for the embedded server's synchronous JSONL writes.
use futures::future::BoxFuture;
use kiana_server::RawStdout;
use kiana_session_core::work_protocol::framing::MAX_LINE_BYTES;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

// Start waiting at half a terminal poll batch or half an input record.
// Allow synchronous callbacks and replies another 15 windows of headroom.
// Legacy replies can exceed MAX_LINE_BYTES (which only governs input).
const SOFT_FRAMES: usize = 64;
const SOFT_BYTES: usize = MAX_LINE_BYTES / 2;
const MAX_FRAMES: usize = 16 * SOFT_FRAMES;
const MAX_BYTES: usize = 16 * SOFT_BYTES;

#[derive(Default, Clone, Copy)]
struct Progress {
    accepted: u64,
    consumed: u64,
    bytes: usize,
}

pub(super) struct Output {
    sender: mpsc::Sender<Box<str>>,
    progress: watch::Sender<Progress>,
    wake: watch::Sender<u64>,
    mcp_recovery_commands: bool,
    stop: CancellationToken,
    overload: CancellationToken,
    input_closed: CancellationToken,
}

pub(crate) struct Packets {
    receiver: mpsc::Receiver<Box<str>>,
    progress: watch::Sender<Progress>,
    wake: watch::Sender<u64>,
    pub(super) input_closed: CancellationToken,
    overload: CancellationToken,
}

pub(super) fn channel(
    mcp_recovery_commands: bool,
    stop: CancellationToken,
    overload: CancellationToken,
) -> (Output, Packets) {
    let (sender, receiver) = mpsc::channel(MAX_FRAMES);
    let progress = watch::channel(Progress::default()).0;
    let wake = watch::channel(0).0;
    let input_closed = overload.child_token();
    let output = Output {
        sender,
        progress: progress.clone(),
        wake: wake.clone(),
        mcp_recovery_commands,
        stop,
        overload: overload.clone(),
        input_closed: input_closed.clone(),
    };
    (
        output,
        Packets {
            receiver,
            progress,
            wake,
            input_closed,
            overload,
        },
    )
}

fn bump(wake: &watch::Sender<u64>) {
    wake.send_modify(|generation| *generation = generation.wrapping_add(1));
}

impl Drop for Output {
    fn drop(&mut self) {
        bump(&self.wake);
    }
}

impl Output {
    // Await this prefix only. Newer producers must not keep older command
    // tasks alive forever by refilling the FIFO as fast as it drains.
    async fn drain(&self, flush: bool) {
        let mut progress = self.progress.subscribe();
        let snapshot = *progress.borrow();
        if !flush
            && snapshot.accepted - snapshot.consumed < SOFT_FRAMES as u64
            && snapshot.bytes < SOFT_BYTES
        {
            return;
        }
        tokio::select! {
            biased;
            () = self.stop.cancelled() => {}
            () = self.overload.cancelled() => {}
            () = self.sender.closed() => {}
            _ = progress.wait_for(|p| p.consumed >= snapshot.accepted) => {}
        }
    }
}

impl RawStdout for Output {
    fn structured_permissions(&self) -> bool {
        true
    }
    fn supports_mcp_recovery_commands(&self) -> bool {
        self.mcp_recovery_commands
    }
    fn write_raw(&self, text: &str) {
        // Reserve before copying. A synchronous burst cannot await on the
        // LocalSet or enqueue a spill task per frame. Fail the whole stream
        // on overload so no later response can look like successful delivery.
        self.progress.send_modify(|p| {
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                if self.sender.is_closed()
                    || self.stop.is_cancelled()
                    || self.overload.is_cancelled()
                {
                    break;
                }
                if line.len() > MAX_BYTES - p.bytes {
                    self.overload.cancel();
                    break;
                }
                match self.sender.try_reserve() {
                    Ok(slot) => {
                        slot.send(line.into());
                        p.accepted += 1;
                        p.bytes += line.len();
                    }
                    Err(mpsc::error::TrySendError::Closed(())) => break,
                    Err(mpsc::error::TrySendError::Full(())) => {
                        self.overload.cancel();
                        break;
                    }
                }
            }
        });
        bump(&self.wake);
    }
    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.drain(false))
    }
    fn flush(&self) -> BoxFuture<'_, ()> {
        // RpcServer calls flush after detaching input. Unblock a client
        // writing a long command so it can return to draining the output.
        self.input_closed.cancel();
        Box::pin(self.drain(true))
    }
    fn take_over(&self) {}
}

pub(super) fn overload_error() -> std::io::Error {
    std::io::Error::other("终端 RPC 输出积压超过上限（1024 帧或 64 MiB），会话已停止。")
}

impl Packets {
    #[cfg(test)]
    pub(crate) fn overload_for_test(&mut self) {
        let (writer, packets) = channel(true, CancellationToken::new(), CancellationToken::new());
        *self = packets;
        writer.write_raw(&"1\n".repeat(MAX_FRAMES + 1));
    }

    pub(super) fn subscribe_wake(&self) -> watch::Receiver<u64> {
        let wake = self.wake.subscribe();
        // The TUI polls only one batch before it may go idle.
        if !self.receiver.is_empty() {
            bump(&self.wake);
        }
        wake
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.receiver.is_closed() && self.receiver.is_empty()
    }

    fn decode(&self, line: &str) -> Value {
        self.progress.send_modify(|p| {
            p.consumed += 1;
            p.bytes -= line.len();
        });
        kiana_json::parse_native(line).unwrap_or_else(|_| json!({"type":"invalid_frame"}))
    }

    pub(crate) fn try_recv(&mut self) -> std::io::Result<Option<Value>> {
        if self.overload.is_cancelled() {
            return Err(overload_error());
        }
        match self.receiver.try_recv() {
            Ok(line) => Ok(Some(self.decode(&line))),
            Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected) => {
                Ok(None)
            }
        }
    }

    pub(crate) async fn recv(&mut self) -> Option<Value> {
        let line = tokio::select! {
            biased;
            () = self.overload.cancelled() => return None,
            line = self.receiver.recv() => line?,
        };
        Some(self.decode(&line))
    }
}

#[cfg(test)]
mod tests;
