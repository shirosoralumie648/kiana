//! Editable inputs retain their delivery metadata until the run consumes them.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::agent_loop::RunInput;
use crate::types::{AgentMessage, QueueMode};

/// Identifies a pending message independently of its contents or position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PendingMessageId(u64);

impl PendingMessageId {
    pub fn next() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }
}

/// Determines when a pending message is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingMessageKind {
    Steering,
    FollowUp,
}

pub(super) struct PendingMessage {
    pub(super) id: Option<PendingMessageId>,
    pub(super) input: RunInput,
}

/// `PendingMessageQueue`：steering / follow-up 队列。
///
/// 先进先出，不做去重或合并。`mode` 只在 `peek` / `drain` 时生效：`"all"` 一次取走全部，
/// `"one-at-a-time"` 只取队首一条并把其余留在队列里；修改 mode 会立刻改变之后每次
/// `drain` 的批量大小（已入队的消息不受影响）。
pub(super) struct PendingMessageQueue {
    pub(super) messages: Vec<PendingMessage>,
    pub(super) mode: QueueMode,
}

impl PendingMessageQueue {
    pub(super) fn new(mode: QueueMode) -> Self {
        Self {
            messages: Vec::new(),
            mode,
        }
    }

    pub(super) fn enqueue(&mut self, input: RunInput, id: Option<PendingMessageId>) {
        self.messages.push(PendingMessage { id, input });
    }

    pub(super) fn has_items(&self) -> bool {
        !self.messages.is_empty()
    }

    fn batch_len(&self) -> usize {
        match self.mode {
            QueueMode::All => self.messages.len(),
            QueueMode::OneAtATime => self.messages.len().min(1),
        }
    }

    pub(super) fn peek(&self) -> Vec<AgentMessage> {
        self.messages[..self.batch_len()]
            .iter()
            .map(|entry| entry.input.message.clone())
            .collect()
    }

    pub(super) fn drain(&mut self) -> Vec<RunInput> {
        self.messages
            .drain(..self.batch_len())
            .map(|entry| entry.input)
            .collect()
    }

    pub(super) fn clear(&mut self) {
        self.messages.clear();
    }

    pub(super) fn tracked<T>(
        &self,
        project: &impl Fn(PendingMessageId, &AgentMessage) -> T,
    ) -> Vec<T> {
        self.messages
            .iter()
            .filter_map(|entry| entry.id.map(|id| project(id, &entry.input.message)))
            .collect()
    }
}
