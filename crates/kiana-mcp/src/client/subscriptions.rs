//! 管理请求处理器、通知监听器及错误和关闭监听器的注册和退订。
//! 维护监听器集合的身份判断与实时迭代，并分发错误事件。

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;

use crate::auth_provider::McpTransportError;

use super::state::{ClientInner, HandlerEntry};
use super::{McpClient, RequestHandler};

mod modern;

pub use modern::{
    ElicitationCapabilities, ElicitationCompleteListener, ElicitationHandler,
    LoggingMessageListener, ResourceUpdatedListener, SamplingCapabilities, SamplingHandler,
    TaskStatusListener,
};

/// `NotificationListener = (params) => void`（`Err` 表示 listener 抛出）。
///
/// 返回 `Err` 时先上报给 error listener；只要 error listener 不再抛错，其余 listener 仍会
/// 被依次调用。
pub type NotificationListener =
    Arc<dyn Fn(Option<&Value>) -> Result<(), McpTransportError> + Send + Sync>;

/// `ErrorListener = (error) => void`（`Err` 表示 listener 抛出，会中断后续 listener，§30.4）。
pub type ErrorListener =
    Arc<dyn Fn(&McpTransportError) -> Result<(), McpTransportError> + Send + Sync>;

/// `CloseListener = () => void`（`Err` 表示 listener 抛出，交给 `emitError`）。
///
/// 若 error listener 也把该错误抛出来，剩余的 close 监听器被跳过、错误从 `mark_closed`
/// 返回（`close()` 会在 `transport.close()` 之前中止）。
pub type CloseListener = Arc<dyn Fn() -> Result<(), McpTransportError> + Send + Sync>;

/// 注册句柄（TS 的 `() => void` disposer）。
///
/// 句柄持有 `Arc<ClientInner>`（强引用）：只要句柄还在，客户端内部状态（含传输）就不会被
/// 释放，即使最后一个 [`McpClient`] 已经 drop。`unsubscribe()` 只注销注册，不释放这个
/// 引用；需要释放时还要 drop 句柄本身。
#[derive(Clone)]
pub struct McpSubscription {
    kind: SubscriptionKind,
    inner: Arc<ClientInner>,
}

#[derive(Clone)]
enum SubscriptionKind {
    /// `setRequestHandler`：只有当前 handler 仍是同一个 `Arc` 时才删除。
    Handler {
        method: String,
        handler: RequestHandler,
    },
    /// `onNotification`：disposer 闭包捕获了该 method 当时的 `Set`。
    ///
    /// TS 的 disposer 是 `listeners.delete(listener); if (listeners.size === 0)
    /// this.notificationListeners.delete(method)`：集合为空时删除的是**当前**的 method 映射，
    /// 即使它已经被重建成了另一个 `Set`（陈旧 disposer 会误删新注册的监听器）。
    Notification {
        method: String,
        listener: NotificationListener,
        /// 被闭包捕获的那个 `Set`（即使已从映射摘除，删除仍作用于它）。
        set: Arc<Mutex<ListenerSet<NotificationListener>>>,
    },
    /// `onError`：`this.errorListeners.delete(listener)`（**按函数身份**删除）。
    Error(ErrorListener),
    /// `onClose`：同上。
    Close(CloseListener),
}

impl McpSubscription {
    /// `disposer()`。幂等。
    pub fn unsubscribe(&self) {
        let mut state = self.inner.lock();
        match &self.kind {
            SubscriptionKind::Handler { method, handler } => {
                if let Some(index) = state
                    .request_handlers
                    .iter()
                    .position(|entry| &entry.method == method)
                    && Arc::ptr_eq(&state.request_handlers[index].handler, handler)
                {
                    state.request_handlers.remove(index);
                }
            }
            SubscriptionKind::Notification {
                method,
                listener,
                set,
            } => {
                // `listeners.delete(listener)` 只作用于闭包捕获的那个 Set——即使它已经被
                // 从 method 映射里摘除（摘除后它不会再被派发）。
                let empty = {
                    let mut listeners = set.lock().unwrap_or_else(PoisonError::into_inner);
                    listeners.remove(|entry| Arc::ptr_eq(entry, listener));
                    listeners.is_empty()
                };
                // `if (listeners.size === 0) this.notificationListeners.delete(method)`：
                // 被捕获的集合为空时，删除**当前** method 的映射——如果映射已被重建成了新的
                // `Set`，这里会把新注册的监听器一起清掉（TS 的陈旧 disposer 行为，§30.3 实测）。
                if empty {
                    state
                        .notification_listeners
                        .retain(|group| group.method != *method);
                }
            }
            SubscriptionKind::Error(listener) => {
                state
                    .error_listeners
                    .remove(|entry| Arc::ptr_eq(entry, listener));
            }
            SubscriptionKind::Close(listener) => {
                state
                    .close_listeners
                    .retain(|entry| !Arc::ptr_eq(entry, listener));
            }
        }
    }

    /// 该注册是否已失效（对应 TS 里"disposer 已被调用过"）。
    pub fn is_unsubscribed(&self) -> bool {
        let state = self.inner.lock();
        match &self.kind {
            SubscriptionKind::Handler { method, handler } => !state
                .request_handlers
                .iter()
                .any(|entry| &entry.method == method && Arc::ptr_eq(&entry.handler, handler)),
            SubscriptionKind::Notification { listener, set, .. } => {
                let listeners = set.lock().unwrap_or_else(PoisonError::into_inner);
                !listeners.contains(|entry| Arc::ptr_eq(entry, listener))
            }
            SubscriptionKind::Error(listener) => !state
                .error_listeners
                .contains(|entry| Arc::ptr_eq(entry, listener)),
            SubscriptionKind::Close(listener) => !state
                .close_listeners
                .iter()
                .any(|entry| Arc::ptr_eq(entry, listener)),
        }
    }
}

impl std::fmt::Debug for McpSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("McpSubscription")
            .field(&self.is_unsubscribed())
            .finish()
    }
}

/// 复刻 V8 `Set` 的实时迭代语义（§30.3 的实测行为）：
///
/// - 迭代期间**删除**尚未访问的元素 → 不会被调用；
/// - 迭代期间**新增**的元素 → 追加在末尾，同一次迭代里**会**被访问；
/// - 删除后重新添加同一函数 → 视作新元素，会再被访问一次。
///
/// 做法是给每次插入分配一个单调序号，迭代时用"序号大于上次访问值的最小项"作游标：
/// 删除不会让后续元素跳过，重插会拿到更大的序号从而被再次访问。
pub(super) struct ListenerSet<L> {
    next_seq: u64,
    entries: Vec<(u64, L)>,
}

impl<L: Clone> ListenerSet<L> {
    pub(super) fn new() -> Self {
        ListenerSet {
            next_seq: 0,
            entries: Vec::new(),
        }
    }

    /// `set.add(listener)`：已存在（按 `identical` 判等）时不重复添加。
    fn add(&mut self, listener: L, identical: impl Fn(&L, &L) -> bool) {
        if self
            .entries
            .iter()
            .any(|(_, entry)| identical(entry, &listener))
        {
            return;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push((seq, listener));
    }

    /// `set.delete(listener)`。
    fn remove(&mut self, matches: impl Fn(&L) -> bool) {
        self.entries.retain(|(_, entry)| !matches(entry));
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn contains(&self, matches: impl Fn(&L) -> bool) -> bool {
        self.entries.iter().any(|(_, entry)| matches(entry))
    }

    /// 迭代器语义的下一步：序号严格大于 `after` 的第一个元素。
    pub(super) fn next_after(&self, after: Option<u64>) -> Option<(u64, L)> {
        self.entries
            .iter()
            .filter(|(seq, _)| after.is_none_or(|after| *seq > after))
            .min_by_key(|(seq, _)| *seq)
            .map(|(seq, entry)| (*seq, entry.clone()))
    }
}

/// 某个 method 的 `Set<NotificationListener>`（TS 的 `notificationListeners.get(method)`）。
///
/// 监听器放在 `Arc<Mutex<..>>` 里而不是直接摊在客户端状态里：TS 的 `Set` 对象在
/// method 键被删除后仍然存在（disposer 闭包着它，正在进行的迭代也还引用它），删除映射不等于
/// 销毁集合。共享的 `Arc` 复刻这一点。
pub(super) struct NotificationGroup {
    pub(super) method: String,
    /// 这个 `Set` 对象本身。method 键被删除后重建会得到**新的** `Set`，而旧 disposer 仍
    /// 闭包着旧的那个（见 [`SubscriptionKind::Notification`]）。
    pub(super) listeners: Arc<Mutex<ListenerSet<NotificationListener>>>,
}

/// `Set<ErrorListener>`（实时迭代，§30.3）。
pub(super) type ErrorListenerList = ListenerSet<ErrorListener>;

/// `Set<CloseListener>`（快照迭代：`[...this.closeListeners]`）。
pub(super) type CloseListenerList = Vec<CloseListener>;

impl McpClient {
    /// `setRequestHandler(method, handler)`：返回幂等 disposer（只有当前 handler 仍是它时才删除）。
    ///
    /// 同一 method 只保留一个 handler：已存在时**原地替换**（`Vec` 中的位置不变），首次注册
    /// 才追加到末尾。被替换的旧 handler 的 disposer 随后调用不会误删新 handler（删除前用
    /// `Arc::ptr_eq` 比较）。
    pub fn set_request_handler(&self, method: &str, handler: RequestHandler) -> McpSubscription {
        self.register_request_handler(method, handler, None)
    }

    fn register_request_handler(
        &self,
        method: &str,
        handler: RequestHandler,
        capability: Option<(&'static str, Value)>,
    ) -> McpSubscription {
        let mut state = self.inner.lock();
        if let Some(entry) = state
            .request_handlers
            .iter_mut()
            .find(|entry| entry.method == method)
        {
            entry.handler = Arc::clone(&handler);
            entry.capability = capability;
        } else {
            state.request_handlers.push(HandlerEntry {
                method: method.to_owned(),
                handler: Arc::clone(&handler),
                capability,
            });
        }
        McpSubscription {
            kind: SubscriptionKind::Handler {
                method: method.to_owned(),
                handler,
            },
            inner: Arc::clone(&self.inner),
        }
    }

    /// `onNotification(method, listener)`：按 method 注册；返回移除句柄。
    ///
    /// TS 的监听器表是 `Set`：同一个函数注册两次只占一个元素，其 disposer 移除该元素。
    /// 这里按 `Arc::ptr_eq` 复刻同一语义。disposer 还复刻了 TS 的**陈旧闭包**行为：
    /// 集合被删空后重建是新的 `Set`，旧 disposer 仍会（在它闭包里的空集合上）触发
    /// `notificationListeners.delete(method)`，从而清掉新注册的监听器（§30.3 的实测行为）。
    pub fn on_notification(&self, method: &str, listener: NotificationListener) -> McpSubscription {
        let mut state = self.inner.lock();
        let set = match state
            .notification_listeners
            .iter()
            .find(|group| group.method == method)
        {
            Some(group) => Arc::clone(&group.listeners),
            None => {
                let set: Arc<Mutex<ListenerSet<NotificationListener>>> =
                    Arc::new(Mutex::new(ListenerSet::new()));
                state.notification_listeners.push(NotificationGroup {
                    method: method.to_owned(),
                    listeners: Arc::clone(&set),
                });
                set
            }
        };
        set.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(Arc::clone(&listener), Arc::ptr_eq);
        McpSubscription {
            kind: SubscriptionKind::Notification {
                method: method.to_owned(),
                listener,
                set,
            },
            inner: Arc::clone(&self.inner),
        }
    }

    /// `onError(listener)`（`Set` 语义：同一个函数只注册一次）。
    pub fn on_error(&self, listener: ErrorListener) -> McpSubscription {
        let mut state = self.inner.lock();
        state
            .error_listeners
            .add(Arc::clone(&listener), Arc::ptr_eq);
        McpSubscription {
            kind: SubscriptionKind::Error(listener),
            inner: Arc::clone(&self.inner),
        }
    }

    /// `onClose(listener)`：连接关闭时调用一次（传输掉落或 `close()` 都算）。
    ///
    /// `Set` 语义同 [`McpClient::on_error`]。
    pub fn on_close(&self, listener: CloseListener) -> McpSubscription {
        let mut state = self.inner.lock();
        if !state
            .close_listeners
            .iter()
            .any(|entry| Arc::ptr_eq(entry, &listener))
        {
            state.close_listeners.push(Arc::clone(&listener));
        }
        McpSubscription {
            kind: SubscriptionKind::Close(listener),
            inner: Arc::clone(&self.inner),
        }
    }
}

/// `emitError(error)`：不捕获 listener 异常（§30.4）。
///
/// 迭代语义与 TS 的 `for (const listener of this.errorListeners) listener(normalized)` 一致：
/// 实时游标，迭代期间新增的 listener 也会被访问（§30.3 实测）。
pub(super) fn emit_error(
    inner: &Arc<ClientInner>,
    error: McpTransportError,
) -> Result<(), McpTransportError> {
    inner.lock().last_error = Some(error.clone());
    let mut cursor: Option<u64> = None;
    loop {
        let next = {
            let state = inner.lock();
            state.error_listeners.next_after(cursor)
        };
        let Some((seq, listener)) = next else {
            return Ok(());
        };
        cursor = Some(seq);
        listener(&error)?;
    }
}
