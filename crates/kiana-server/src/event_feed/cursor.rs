//! Encodes and validates sequence cursors for resuming an event feed.

use std::collections::BTreeSet;

use thiserror::Error;

use super::MAX_AHEAD;

/// `SeqCursor` 错误。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SeqCursorError {
    /// ahead-set 超过上限：调用方应重新走 REST 最新页。
    #[error("sequence gap too large: {ahead} observations ahead of {expected}, max {max}")]
    GapTooLarge {
        /// 期望的下一个 seq。
        expected: u64,
        /// ahead-set 当前大小。
        ahead: usize,
        /// 上限。
        max: usize,
    },
}

/// 断线重连的序号游标：最高连续 seq + 乱序 ahead-set。
#[derive(Debug, Clone)]
pub struct SeqCursor {
    next_expected: u64,
    ahead: BTreeSet<u64>,
    max_ahead: usize,
}

impl SeqCursor {
    /// `after` 是调用方已确认的最后一个 seq。
    pub fn new(after: u64) -> Self {
        Self::with_max_ahead(after, MAX_AHEAD)
    }

    /// 自定义 ahead 上限（测试用）。
    pub fn with_max_ahead(after: u64, max_ahead: usize) -> Self {
        Self {
            next_expected: after.saturating_add(1),
            ahead: BTreeSet::new(),
            max_ahead: max_ahead.max(1),
        }
    }

    /// 观察一个 seq；返回本次新确认的连续 seq 列表。
    ///
    /// 重复/过旧的 seq 返回空列表（幂等）。
    pub fn observe(&mut self, seq: u64) -> Result<Vec<u64>, SeqCursorError> {
        if seq < self.next_expected {
            return Ok(Vec::new());
        }
        if seq == self.next_expected {
            let mut confirmed = vec![seq];
            self.next_expected = self.next_expected.saturating_add(1);
            while self.ahead.remove(&self.next_expected) {
                confirmed.push(self.next_expected);
                self.next_expected = self.next_expected.saturating_add(1);
            }
            return Ok(confirmed);
        }
        self.ahead.insert(seq);
        if self.ahead.len() > self.max_ahead {
            return Err(SeqCursorError::GapTooLarge {
                expected: self.next_expected,
                ahead: self.ahead.len(),
                max: self.max_ahead,
            });
        }
        Ok(Vec::new())
    }

    /// 下一个期望的 seq。
    pub fn next_expected(&self) -> u64 {
        self.next_expected
    }

    /// 最高连续 seq（即最后一个已确认的 seq）。
    pub fn highest_contiguous(&self) -> u64 {
        self.next_expected.saturating_sub(1)
    }

    /// ahead-set 大小。
    pub fn ahead_len(&self) -> usize {
        self.ahead.len()
    }
}
