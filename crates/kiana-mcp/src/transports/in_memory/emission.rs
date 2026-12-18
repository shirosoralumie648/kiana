//! 记录一次同步 emit 中发出的回复。每个目标仍使用自己的 FIFO，监听器之间不持锁。

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Inner;

#[derive(Default)]
struct Replies {
    // 没有回复的普通消息不分配标志。多个回复共享同一个放行点。
    ready: Option<Arc<AtomicBool>>,
    targets: Vec<Arc<Inner>>,
}

thread_local! {
    // emit_message 同步调用所有监听器。另起的异步任务有自己的调用栈，发送时应正常等待。
    static CURRENT: RefCell<Option<Replies>> = const { RefCell::new(None) };
}

/// 保存外层状态。监听器提前返回或展开 panic 时，也要放行已经入队的回复。
pub(super) struct Emission {
    previous: Option<Replies>,
}

impl Emission {
    pub(super) fn begin() -> Self {
        Self {
            previous: CURRENT.replace(Some(Replies::default())),
        }
    }

    /// 先把回复放进目标队列，避免其他发送者超车。目标只在整轮 emit 结束后才能取走回复。
    pub(super) fn defer_reply(target: &Arc<Inner>) -> Option<Arc<AtomicBool>> {
        CURRENT.with_borrow_mut(|current| {
            let replies = current.as_mut()?;
            if !replies
                .targets
                .last()
                .is_some_and(|last| Arc::ptr_eq(last, target))
            {
                replies.targets.push(Arc::clone(target));
            }
            Some(Arc::clone(replies.ready.get_or_insert_with(Arc::default)))
        })
    }
}

impl Drop for Emission {
    fn drop(&mut self) {
        // 先还原线程局部状态，再启动排空。无运行时的同步排空可能立刻再次调用监听器。
        let Some(replies) = CURRENT.replace(self.previous.take()) else {
            return;
        };
        if let Some(ready) = replies.ready {
            ready.store(true, Ordering::Release);
            for target in replies.targets {
                target.start_drain(target.lock_delivery());
            }
        }
    }
}
