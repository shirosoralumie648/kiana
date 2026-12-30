//! 运行中追加要求（follow-up）的进程内信箱。
//!
//! 工单处于 Running 时收到的追加要求，由 portfolio 的 watcher 写进 [`FollowUpInbox`]，
//! runner 在下一个模型步骤边界取走并注入。每条带 `origin_len` 游标：
//! - `queued`：push 进信箱时记下的最大游标，ack 回调据此确认“已经告诉它了”（进入信箱，
//!   下一个步骤边界采用）；
//! - `delivered`：drain 走（已进模型上下文）的最大游标，run 结束据此判断是否退回排队。

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type AckCallback = Box<dyn Fn(usize) + Send + Sync>;

/// 一次运行里收到的追加要求文本，按到达顺序排队。
pub struct FollowUpInbox {
    pending: Mutex<VecDeque<(String, usize)>>,
    queued: AtomicUsize,
    delivered: AtomicUsize,
    ack: Option<AckCallback>,
    // Private return channel for the same foreground PM assignment.
    // These attestations never share the model-facing queue.
    pub(crate) writes: Option<Mutex<Vec<super::write_proof::WriteProof>>>,
}

impl fmt::Debug for FollowUpInbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FollowUpInbox")
            .field("queued", &self.queued.load(Ordering::SeqCst))
            .field("delivered", &self.delivered.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Default for FollowUpInbox {
    fn default() -> Self {
        Self::new()
    }
}

impl FollowUpInbox {
    pub fn new() -> Self {
        Self {
            pending: Mutex::new(VecDeque::new()),
            queued: AtomicUsize::new(0),
            delivered: AtomicUsize::new(0),
            ack: None,
            writes: None,
        }
    }

    /// 带上 ack 回调：有新消息 push 进信箱时调用它，让另一个进程知道要求已经
    /// 进入执行者的信箱（下一个步骤边界采用），不用等 runner drain。
    pub fn with_ack(mut self, ack: impl Fn(usize) + Send + Sync + 'static) -> Self {
        self.ack = Some(Box::new(ack));
        self
    }

    pub fn push(&self, text: String, origin_len: usize) {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back((text, origin_len));
        let previous = self.queued.fetch_max(origin_len, Ordering::SeqCst);
        if previous < origin_len {
            if let Some(ack) = &self.ack {
                ack(origin_len);
            }
        }
    }

    pub fn drain(&self) -> Vec<String> {
        let drained: Vec<(String, usize)> = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain(..)
            .collect();
        let high = drained.iter().map(|(_, origin_len)| *origin_len).max();
        let texts = drained.into_iter().map(|(text, _)| text).collect();
        if let Some(high) = high {
            self.delivered.fetch_max(high, Ordering::SeqCst);
        }
        texts
    }

    /// 已进入执行者信箱的最高 `origin_len` 游标（还没被 drain 走）。
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    /// 已被 drain 走的最高 `origin_len` 游标（已进模型上下文）。
    pub fn delivered(&self) -> usize {
        self.delivered.load(Ordering::SeqCst)
    }
}

impl crate::subagent::runtime::SubagentRuntime {
    pub fn follow_up(&self) -> Option<&FollowUpInbox> {
        self.options.follow_up.as_deref()
    }
}

impl crate::subagent::work::WorkOptions {
    pub fn with_follow_up(mut self, inbox: Arc<FollowUpInbox>) -> Self {
        self.follow_up = Some(inbox);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_drains_in_arrival_order_once() {
        let inbox = FollowUpInbox::new();
        inbox.push("先".into(), 1);
        inbox.push("后".into(), 2);
        assert_eq!(inbox.drain(), vec!["先".to_string(), "后".to_string()]);
        assert!(inbox.drain().is_empty());
    }

    #[test]
    fn follow_up_not_delivered_twice() {
        let inbox = FollowUpInbox::new();
        inbox.push("只送一次".into(), 1);
        assert_eq!(inbox.drain(), vec!["只送一次".to_string()]);
        assert!(inbox.drain().is_empty());
        assert_eq!(inbox.delivered(), 1);
    }

    #[test]
    fn same_second_follow_ups_are_delivered_in_order() {
        let inbox = FollowUpInbox::new();
        inbox.push("第一条".into(), 1);
        inbox.push("第二条".into(), 2);
        inbox.push("第三条".into(), 3);
        assert_eq!(
            inbox.drain(),
            vec![
                "第一条".to_string(),
                "第二条".to_string(),
                "第三条".to_string()
            ]
        );
    }

    #[test]
    fn ack_reports_the_highest_queued_cursor_once() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&seen);
        let inbox = FollowUpInbox::new().with_ack(move |origin_len| {
            captured
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(origin_len);
        });
        inbox.push("一".into(), 3);
        inbox.push("二".into(), 5);
        assert_eq!(inbox.queued(), 5);
        assert_eq!(inbox.delivered(), 0);
        inbox.drain();
        assert_eq!(inbox.delivered(), 5);
        inbox.push("三".into(), 4);
        inbox.drain();
        assert_eq!(inbox.delivered(), 5);
        assert_eq!(
            seen.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            vec![3, 5]
        );
    }
}
