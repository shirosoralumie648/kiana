//! 手机指令的序号门与审批规则：bridge 和测试共用的纯逻辑。

use super::PhoneError;
use super::wire::PhoneApproval;
use std::collections::{BTreeMap, VecDeque};

pub const SEEN_LIMIT: usize = 512;
pub const PENDING_LIMIT: usize = 64;

/// 收到一条命令后，按序可以执行的那些，以及现在可以 ack 的最高连续 seq。
pub struct Accepted<T> {
    pub ready: Vec<(u64, String, String, T)>,
    pub ack: Option<u64>,
}

/// 手机命令的序号门：按 seq 顺序放行，client_id 不重复执行。
pub struct CommandGate<T> {
    last: u64,
    seen: VecDeque<String>,
    pending: BTreeMap<u64, (String, String, T)>,
}

impl<T> Default for CommandGate<T> {
    fn default() -> Self {
        Self {
            last: 0,
            seen: VecDeque::new(),
            pending: BTreeMap::new(),
        }
    }
}

impl<T> CommandGate<T> {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn last(&self) -> u64 {
        self.last
    }

    pub fn accept(&mut self, seq: u64, client_id: &str, kind: &str, payload: T) -> Accepted<T> {
        if seq == 0 || seq <= self.last {
            return Accepted {
                ready: Vec::new(),
                ack: Some(self.last),
            };
        }
        if seq > self.last + 1 {
            if self.pending.len() < PENDING_LIMIT && !self.pending.contains_key(&seq) {
                self.pending
                    .insert(seq, (client_id.to_string(), kind.to_string(), payload));
            }
            return Accepted {
                ready: Vec::new(),
                ack: None,
            };
        }
        let mut ready = Vec::new();
        let mut next = Some((seq, client_id.to_string(), kind.to_string(), payload));
        while let Some((seq, client_id, kind, payload)) = next.take() {
            if self.seen.iter().any(|seen| seen == &client_id) {
                // 重复的 client_id：序号照常推进，但不重复执行。
            } else {
                self.seen.push_back(client_id.clone());
                while self.seen.len() > SEEN_LIMIT {
                    self.seen.pop_front();
                }
                ready.push((seq, client_id, kind, payload));
            }
            self.last = seq;
            next = self
                .pending
                .remove(&(seq + 1))
                .map(|(client_id, kind, payload)| (seq + 1, client_id, kind, payload));
        }
        Accepted {
            ready,
            ack: Some(self.last),
        }
    }
}

pub const REPLAY_LIMIT: usize = 500;
pub const REPLAY_BYTES: usize = 1024 * 1024;

/// 最近发出去的加密帧，手机 `resync` 时按 after_seq 重放。
#[derive(Default)]
pub struct ReplayBuffer {
    items: VecDeque<(u64, String)>,
    bytes: usize,
}

impl ReplayBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, seq: u64, frame: String) {
        self.bytes += frame.len();
        self.items.push_back((seq, frame));
        while self.items.len() > REPLAY_LIMIT || self.bytes > REPLAY_BYTES {
            match self.items.pop_front() {
                Some((_, old)) => self.bytes -= old.len(),
                None => break,
            }
        }
    }

    pub fn after(&self, after_seq: u64) -> Vec<String> {
        self.items
            .iter()
            .filter(|(seq, _)| *seq > after_seq)
            .map(|(_, frame)| frame.clone())
            .collect()
    }
}

/// 手机审批的规则检查：只读窗口、过期、本机是否允许这一项。
pub(crate) fn phone_approval_allowed(
    allow_once: bool,
    allow_ticket: bool,
    expires_at: u64,
    now_ms: u64,
    read_only: bool,
    choice: &PhoneApproval,
) -> Result<(), PhoneError> {
    if read_only {
        return Err(PhoneError::msg(
            "会话正在另一个窗口使用，当前窗口为只读，不能审批。请先接手这个会话。",
        ));
    }
    if expires_at <= now_ms {
        return Err(PhoneError::msg("这条审批已经过期。"));
    }
    match choice {
        PhoneApproval::Once if !allow_once => Err(PhoneError::msg("当前请求不允许这项操作。")),
        PhoneApproval::Ticket if !allow_ticket => Err(PhoneError::msg("当前请求不允许这项操作。")),
        _ => Ok(()),
    }
}
