//! 管理资源加载器与会话核心的线程本地注册表，以及会话线程的派发桥。
//! Core、会话 SDK 与后台任务通过这些入口在宿主线程上运行本地异步任务。

use super::*;
use std::future::Future;
use std::time::{Duration, Instant};

/// 线程本地资源加载器注册表的键/计数结构，见 [`RESOURCE_LOADERS`] 的字段文档。
type ResourceLoaderRegistry =
    std::cell::RefCell<std::collections::HashMap<usize, (Arc<dyn ResourceLoader>, usize)>>;

thread_local! {
    /// `ResourceLoader` 的线程本地注册表。`ResourceLoader` 没有 `Send + Sync` 约束，
    /// 因此 `AgentSession` 只保存键；这样会话句柄本身仍然是 `Send + Sync`（监听器要求）。
    ///
    /// 值里的计数是同一加载器的登记次数：多个会话（或被替换的会话）可以共享同一个
    /// `Arc<dyn ResourceLoader>`；`dispose` 一个会话只能移除它自己的登记。
    static RESOURCE_LOADERS: ResourceLoaderRegistry =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 把加载器登记进线程本地注册表，返回它的注册 id（`Arc` 指针地址）。同一加载器
/// 重复登记只递增计数，计数见 [`RESOURCE_LOADERS`] 文档。
pub(super) fn register_loader(loader: &Arc<dyn ResourceLoader>) -> usize {
    let id = Arc::as_ptr(loader) as *const () as usize;
    RESOURCE_LOADERS.with(|loaders| {
        let mut loaders = loaders.borrow_mut();
        match loaders.get_mut(&id) {
            Some((_, count)) => *count += 1,
            None => {
                loaders.insert(id, (Arc::clone(loader), 1));
            }
        }
    });
    id
}

/// 递减加载器的登记计数；计数归零（或最后一笔）时才真正移除。
pub(super) fn unregister_loader(id: usize) {
    RESOURCE_LOADERS.with(|loaders| {
        let mut loaders = loaders.borrow_mut();
        let remove = match loaders.get_mut(&id) {
            Some((_, count)) if *count > 1 => {
                *count -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if remove {
            loaders.remove(&id);
        }
    });
}

/// 按注册 id 取回加载器的 `Arc` 副本；`dispose` 之后（计数归零）返回 `None`。
pub(super) fn lookup_loader(id: usize) -> Option<Arc<dyn ResourceLoader>> {
    RESOURCE_LOADERS.with(|loaders| {
        loaders
            .borrow()
            .get(&id)
            .map(|(loader, _count)| Arc::clone(loader))
    })
}

thread_local! {
    /// `Core` 的线程本地注册表（`Arc` 指针 → `Weak`）。用于让要求 `Send + Sync` 的扩展
    /// 回调（扩展动作、Agent 钩子）只捕获 `usize` 键，而不是非 `Send` 的 `Core`。
    static CORE_REGISTRY: std::cell::RefCell<std::collections::HashMap<usize, Weak<Core>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 把 `Core` 登记进线程本地注册表并返回注册 id（`Arc` 指针地址）。
pub(super) fn register_core(core: &Arc<Core>) -> usize {
    let id = Arc::as_ptr(core) as usize;
    CORE_REGISTRY.with(|registry| {
        registry.borrow_mut().insert(id, Arc::downgrade(core));
    });
    id
}

/// 从注册表移除会话核心；移除后钩子里的 `lookup_core` 返回 `None`（会话已释放）。
pub(super) fn unregister_core(id: usize) {
    CORE_REGISTRY.with(|registry| {
        registry.borrow_mut().remove(&id);
    });
}

/// 按注册 id 升级出 `Arc<Core>`；会话已 `dispose`（弱引用悬空）时返回 `None`。
pub(crate) fn lookup_core(id: usize) -> Option<Arc<Core>> {
    CORE_REGISTRY.with(|registry| registry.borrow().get(&id).and_then(Weak::upgrade))
}

/// Send the factory across threads. Only the session thread constructs and polls its !Send future.
type LocalTask = Box<dyn FnOnce() -> futures::future::LocalBoxFuture<'static, ()> + Send>;

struct LocalDriver {
    local: Rc<tokio::task::LocalSet>,
    sender: tokio::sync::mpsc::Sender<LocalTask>,
    heartbeat: Rc<std::cell::Cell<Option<Instant>>>,
}

thread_local! {
    static LOCAL_DRIVER: std::cell::RefCell<Option<LocalDriver>> =
        const { std::cell::RefCell::new(None) };
}

const BRIDGE_HEARTBEAT_INTERVAL: Duration = Duration::from_millis(50);
const BRIDGE_HEARTBEAT_FRESH: Duration = Duration::from_millis(300);
const BRIDGE_HEARTBEAT_WAIT: Duration = Duration::from_millis(150);
const BRIDGE_QUEUE_TIMEOUT: Duration = Duration::from_secs(2);
const BRIDGE_BLOCKING_TIMEOUT: Duration = Duration::from_secs(1);

/// The session-thread executor could not complete a dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum BridgeError {
    #[error("session thread driver is unavailable or has stopped")]
    DriverStopped,
    #[error("session thread task panicked")]
    TaskPanicked,
    #[error("session thread dispatch was cancelled")]
    Cancelled,
    #[error("session thread dispatch timed out")]
    TimedOut,
    #[error("session thread dispatch queue is full")]
    QueueFull,
}

pub(super) fn log_bridge_error(operation: &str, error: BridgeError) {
    kiana_core::tracing::warn!(target: "session_bridge", "{operation} ({error})");
}

struct BridgeGuard(usize);

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        let _ = LOCAL_DRIVER.try_with(|slot| {
            if slot
                .borrow()
                .as_ref()
                .is_some_and(|driver| Rc::as_ptr(&driver.local) as usize == self.0)
            {
                slot.borrow_mut().take();
            }
        });
    }
}

/// Installs or reuses the driver on the host's LocalSet.
pub(super) fn bridge_local() -> Option<Rc<tokio::task::LocalSet>> {
    LOCAL_DRIVER.with(|slot| {
        if let Some(driver) = slot.borrow().as_ref() {
            return Some(Rc::clone(&driver.local));
        }
        let local = Rc::new(tokio::task::LocalSet::new());
        let heartbeat = Rc::new(std::cell::Cell::new(None));
        let (sender, receiver) = tokio::sync::mpsc::channel(64);
        let guard = BridgeGuard(Rc::as_ptr(&local) as usize);
        // Tokio has no fallible spawn_local API. A host without a LocalSet can still run
        // immediate local callbacks through the bounded synchronous fallback.
        let spawned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let local = Rc::clone(&local);
            let heartbeat = Rc::clone(&heartbeat);
            tokio::task::spawn_local(async move {
                let _guard = guard;
                local.run_until(drive_local(receiver, heartbeat)).await;
            });
        }));
        spawned.ok()?;
        *slot.borrow_mut() = Some(LocalDriver {
            local: Rc::clone(&local),
            sender,
            heartbeat,
        });
        Some(local)
    })
}

async fn drive_local(
    mut receiver: tokio::sync::mpsc::Receiver<LocalTask>,
    heartbeat: Rc<std::cell::Cell<Option<Instant>>>,
) {
    let mut ticker = tokio::time::interval(BRIDGE_HEARTBEAT_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = ticker.tick() => heartbeat.set(Some(Instant::now())),
            task = receiver.recv() => match task {
                Some(task) => { tokio::task::spawn_local(task()); }
                None => return,
            },
        }
    }
}

pub(crate) fn session_local_set() -> Option<Rc<tokio::task::LocalSet>> {
    bridge_local()
}

/// Background Work checks that its host is driving the bridge before creating journal entries.
pub(crate) async fn session_local_driver_is_live() -> bool {
    let Some(heartbeat) = LOCAL_DRIVER.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|driver| Rc::clone(&driver.heartbeat))
    }) else {
        return false;
    };
    let deadline = Instant::now() + BRIDGE_HEARTBEAT_WAIT;
    loop {
        if heartbeat
            .get()
            .is_some_and(|at| at.elapsed() <= BRIDGE_HEARTBEAT_FRESH)
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// Captured when wiring a session callback. The sender is safe to use on an agent worker thread.
#[derive(Clone)]
pub(crate) struct SessionThreadBridge {
    owner: std::thread::ThreadId,
    sender: Option<tokio::sync::mpsc::Sender<LocalTask>>,
}

impl SessionThreadBridge {
    pub(crate) fn bind() -> Self {
        Self {
            owner: std::thread::current().id(),
            sender: current_sender(),
        }
    }

    fn is_owner(&self) -> bool {
        self.owner == std::thread::current().id()
    }

    fn sender(&self) -> Option<tokio::sync::mpsc::Sender<LocalTask>> {
        self.sender
            .clone()
            .or_else(|| self.is_owner().then(current_sender).flatten())
    }

    pub(crate) fn dispatch<F, Fut, T>(
        &self,
        signal: Option<CancellationToken>,
        factory: F,
    ) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
        T: Send + 'static,
    {
        self.submit(signal, factory, true)
    }

    /// Keeps a started task running if its caller drops the wait, so it can commit
    /// terminal state and run its own cooperative cleanup.
    pub(super) fn dispatch_detached<F, Fut, T>(
        &self,
        factory: F,
    ) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
        T: Send + 'static,
    {
        self.submit(None, factory, false)
    }

    fn submit<F, Fut, T>(
        &self,
        signal: Option<CancellationToken>,
        factory: F,
        abort_on_drop: bool,
    ) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
        T: Send + 'static,
    {
        let signal = signal.unwrap_or_default();
        let Some(queue) = self.sender() else {
            let result = if self.is_owner() {
                run_local_blocking(
                    async move { factory().await },
                    Some(&signal),
                    BRIDGE_BLOCKING_TIMEOUT,
                )
            } else {
                Err(BridgeError::DriverStopped)
            };
            return Box::pin(std::future::ready(result));
        };
        Box::pin(async move {
            if signal.is_cancelled() {
                return Err(BridgeError::Cancelled);
            }
            let stop = signal.child_token();
            let _guard = abort_on_drop.then(|| stop.clone().drop_guard());
            let (start, started) = tokio::sync::oneshot::channel();
            let (reply, result) = tokio::sync::oneshot::channel();
            let task: LocalTask = Box::new(move || {
                Box::pin(async move {
                    if start.send(()).is_ok() {
                        let result = tokio::select! {
                            biased;
                            () = stop.cancelled() => Err(BridgeError::Cancelled),
                            result = catch_task_panic(async move { factory().await }) => result,
                        };
                        let _ = reply.send(result);
                    }
                })
            });
            tokio::select! {
                biased;
                () = signal.cancelled() => return Err(BridgeError::Cancelled),
                sent = tokio::time::timeout(BRIDGE_QUEUE_TIMEOUT, queue.send(task)) => {
                    sent.map_err(|_| BridgeError::TimedOut)?
                        .map_err(|_| BridgeError::DriverStopped)?;
                }
            }
            tokio::select! {
                biased;
                () = signal.cancelled() => return Err(BridgeError::Cancelled),
                started = tokio::time::timeout(BRIDGE_QUEUE_TIMEOUT, started) => {
                    started.map_err(|_| BridgeError::TimedOut)?
                        .map_err(|_| BridgeError::DriverStopped)?;
                }
            }
            tokio::select! {
                biased;
                () = signal.cancelled() => Err(BridgeError::Cancelled),
                result = result => result.map_err(|_| BridgeError::DriverStopped)?,
            }
        })
    }

    pub(crate) fn spawn<F, Fut>(&self, factory: F) -> Result<(), BridgeError>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let Some(queue) = self.sender() else {
            return self.run_blocking(factory);
        };
        match queue.try_send(Box::new(move || Box::pin(async move { factory().await }))) {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => Err(BridgeError::QueueFull),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                Err(BridgeError::DriverStopped)
            }
        }
    }

    pub(crate) fn run_blocking<F, Fut, T>(&self, factory: F) -> Result<T, BridgeError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        if !self.is_owner() {
            return Err(BridgeError::DriverStopped);
        }
        run_local_blocking(
            async move { factory().await },
            None,
            BRIDGE_BLOCKING_TIMEOUT,
        )
    }
}

fn current_sender() -> Option<tokio::sync::mpsc::Sender<LocalTask>> {
    bridge_local()?;
    LOCAL_DRIVER.with(|slot| slot.borrow().as_ref().map(|driver| driver.sender.clone()))
}

async fn catch_task_panic<F: Future>(future: F) -> Result<F::Output, BridgeError> {
    futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(future))
        .await
        .map_err(|_| BridgeError::TaskPanicked)
}

/// Already-constructed !Send futures can only run on their caller's session thread.
pub(super) fn dispatch_local<F, T>(
    future: F,
) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
where
    F: Future<Output = T> + 'static,
    T: Send + 'static,
{
    dispatch_local_task(future, false)
}

/// Aborts the local task when the caller drops its future.
pub(super) fn dispatch_local_abortable<F, T>(
    future: F,
) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
where
    F: Future<Output = T> + 'static,
    T: Send + 'static,
{
    dispatch_local_task(future, true)
}

fn dispatch_local_task<F, T>(
    future: F,
    abort_on_drop: bool,
) -> futures::future::BoxFuture<'static, Result<T, BridgeError>>
where
    F: Future<Output = T> + 'static,
    T: Send + 'static,
{
    struct AbortOnDrop(tokio::task::AbortHandle);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    let Some(local) = bridge_local() else {
        return Box::pin(std::future::ready(run_local_blocking(
            future,
            None,
            BRIDGE_BLOCKING_TIMEOUT,
        )));
    };
    let task = local.spawn_local(future);
    let guard = abort_on_drop.then(|| AbortOnDrop(task.abort_handle()));
    Box::pin(async move {
        let _guard = guard;
        task.await.map_err(|error| {
            if error.is_panic() {
                BridgeError::TaskPanicked
            } else {
                BridgeError::DriverStopped
            }
        })
    })
}

/// Runs an already-constructed local future on the caller's session thread.
pub fn run_on_session_thread<F, T>(future: F) -> futures::future::BoxFuture<'static, Option<T>>
where
    F: Future<Output = T> + 'static,
    T: Send + 'static,
{
    let task = dispatch_local(future);
    Box::pin(async move { task.await.ok() })
}

/// Spawns an already-constructed local future on the caller's session thread.
pub fn spawn_on_session_thread<F: Future<Output = ()> + 'static>(future: F) {
    spawn_local_dispatch(future);
}

/// Synchronously polls a local callback with a bounded deadline.
pub fn run_on_session_thread_blocking<F: Future>(future: F) -> Option<F::Output> {
    run_local_blocking(future, None, BRIDGE_BLOCKING_TIMEOUT).ok()
}

pub(super) fn spawn_local_dispatch<F: Future<Output = ()> + 'static>(future: F) {
    if let Some(local) = bridge_local() {
        local.spawn_local(future);
    } else if let Err(error) = run_local_blocking(future, None, BRIDGE_BLOCKING_TIMEOUT) {
        log_bridge_error("session thread task could not be spawned", error);
    }
}

fn run_local_blocking<F: Future>(
    future: F,
    signal: Option<&CancellationToken>,
    timeout: Duration,
) -> Result<F::Output, BridgeError> {
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadWake(std::thread::Thread);
    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let deadline = Instant::now() + timeout;
    let local = tokio::task::LocalSet::new();
    let mut future = std::pin::pin!(local.run_until(catch_task_panic(future)));
    let mut cancelled = signal.map(|token| Box::pin(token.cancelled()));
    let waker = Waker::from(Arc::new(ThreadWake(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        if cancelled
            .as_mut()
            .is_some_and(|cancelled| cancelled.as_mut().poll(&mut context).is_ready())
        {
            return Err(BridgeError::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(BridgeError::TimedOut);
        }
        if let Poll::Ready(result) = future.as_mut().poll(&mut context) {
            return result;
        }
        std::thread::park_timeout(remaining);
    }
}

#[cfg(test)]
mod tests;
