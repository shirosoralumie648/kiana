//! Ordered event subscriptions for an agent run.

use super::{Agent, AgentInner, Arc, Ordering, Weak, lock};
use crate::agent_loop::QueuedMessageDelivery;
use crate::types::{AgentEvent, BoxFuture};
use tokio_util::sync::CancellationToken;

/// An asynchronous event subscriber with access to the current cancellation token.
pub type AgentListener =
    Arc<dyn for<'a> Fn(AgentEvent, &'a CancellationToken) -> BoxFuture<'a, ()> + Send + Sync>;

/// The session subscriber that can confirm canonical persistence of queued input.
pub type AgentPersistenceListener = Arc<
    dyn for<'a> Fn(
            AgentEvent,
            Option<QueuedMessageDelivery>,
            &'a CancellationToken,
        ) -> BoxFuture<'a, ()>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub(super) enum Listener {
    Event(AgentListener),
    Persistence(AgentPersistenceListener),
}

impl Listener {
    fn ptr_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Event(left), Self::Event(right)) => Arc::ptr_eq(left, right),
            (Self::Persistence(left), Self::Persistence(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }

    pub(super) async fn dispatch(
        self,
        event: AgentEvent,
        delivery: &mut Option<QueuedMessageDelivery>,
        signal: &CancellationToken,
    ) {
        match self {
            Self::Event(listener) => listener(event, signal).await,
            Self::Persistence(listener) => listener(event, delivery.take(), signal).await,
        }
    }
}

/// listener 注册表条目（TS 的 `Set` 条目）。
///
/// `seq` 是单调递增的订阅序号：`Set` 语义是插入序，删除后重新 `add` 会追加到末尾，
/// 因此每次真正插入都分配新序号；派发时用“已访问到的最大序号”模拟活迭代。
pub(super) struct ListenerEntry {
    pub(super) seq: u64,
    pub(super) listener: Listener,
}

impl Agent {
    /// `subscribe(listener) → unsubscribe`。
    ///
    /// TS 的 `listeners` 是 `Set`：同一个 listener（Rust 里是同一个 `Arc` 指针，对应 JS 的
    /// 函数引用身份）重复订阅只保留一个条目；listener 按订阅顺序**串行 await**；派发使用 TS
    /// 的活 Set 迭代语义（见 `processEvents`）。订阅本身不发事件。
    ///
    /// 返回的 [`Subscription`] **不会**在 drop 时退订——TS 丢弃 `subscribe` 的返回值时
    /// listener 仍然有效；退订必须显式调用 [`Subscription::unsubscribe`]。
    pub fn subscribe(&self, listener: AgentListener) -> Subscription {
        self.subscribe_listener(Listener::Event(listener))
    }

    /// Registers the persistence listener. The `MessageEnd` metadata identifies loop
    /// reminders or carries a one-shot delivery acknowledgment for queued input.
    pub fn subscribe_with_delivery(&self, listener: AgentPersistenceListener) -> Subscription {
        self.subscribe_listener(Listener::Persistence(listener))
    }

    fn subscribe_listener(&self, listener: Listener) -> Subscription {
        let mut listeners = lock(&self.inner.listeners);
        if !listeners
            .iter()
            .any(|entry| entry.listener.ptr_eq(&listener))
        {
            let seq = self.inner.next_listener_seq.fetch_add(1, Ordering::SeqCst);
            listeners.push(ListenerEntry {
                seq,
                listener: listener.clone(),
            });
        }
        drop(listeners);
        Subscription {
            inner: Arc::downgrade(&self.inner),
            listener,
        }
    }
}

/// [`Agent::subscribe`] 返回的订阅句柄。
///
/// 对应 TS `subscribe` 返回的 `unsubscribe` 闭包：**只有**显式调用
/// [`Subscription::unsubscribe`] 才退订（幂等），drop 不会退订——TS 调用方丢弃该闭包时
/// listener 仍然有效（agent.test.ts 里大量 `agent.subscribe(...)` 语句依赖这一点）。
/// 内部持 `Weak`，不会延长 `Agent` 的生命周期。
pub struct Subscription {
    inner: Weak<AgentInner>,
    listener: Listener,
}

impl Subscription {
    /// 退订：从 listener 集合中删除该监听器。
    ///
    /// 同一个 listener `Arc` 只可能对应一个 Set 条目（订阅时按指针去重），因此退订按
    /// `Arc::ptr_eq` 删除；重复调用幂等。
    pub fn unsubscribe(&self) {
        if let Some(inner) = self.inner.upgrade() {
            lock(&inner.listeners).retain(|entry| !entry.listener.ptr_eq(&self.listener));
        }
    }
}
