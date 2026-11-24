//! 管理资源加载器与会话核心的线程本地注册表，以及会话线程的派发桥。
//! Core、会话 SDK 与后台任务通过这些入口在宿主线程上运行本地异步任务。

use super::*;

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

thread_local! {
    /// 本线程的**常驻**扩展派发 `LocalSet`。
    ///
    /// 扩展运行时（`ExtensionRunner` / JS 引擎）是 `!Send`，只能在会话线程上执行；而
    /// [`Agent`] 的钩子 future 要求 `Send`。桥的做法：把 `!Send` 的派发 future
    /// `spawn_local` 到这张常驻表上，`Send` 侧只 await 一个 `oneshot`。
    ///
    /// 这张表由宿主线程上的驱动任务持续运行（`run_until(pending)`），因此：
    /// - 派发中再 `spawn_local` 的宿主异步（如 `ctx.compact()`）不会随单次派发结束被丢弃；
    /// - 等待期间调用方让出线程，定时器 / IO / abort 监视器可以继续推进；
    /// - 没有超时 panic：与 TS 一样一直等到完成。
    ///
    /// 必须在宿主线程的 `LocalSet` 上下文里安装（[`AgentSession::new`] 会做这件事）；
    /// 安装失败时退化为 [`run_local_blocking`] 的同步轮询。
    static BRIDGE_LOCAL: std::cell::RefCell<Option<Rc<tokio::task::LocalSet>>> =
        const { std::cell::RefCell::new(None) };
    /// 常驻派发 driver 的最近心跳。`start_local` 在写 journal 之前用它确认 executor
    /// 仍在被宿主驱动：宿主丢弃/不再驱动临时 `LocalSet` 时，driver 不会再更新心跳。
    static BRIDGE_HEARTBEAT: std::cell::RefCell<
        Option<Rc<std::cell::Cell<Option<std::time::Instant>>>>,
    > = const { std::cell::RefCell::new(None) };
}

/// 心跳间隔（driver 在 LocalSet 上周期醒来）。
const BRIDGE_HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// 心跳新鲜度阈值。
const BRIDGE_HEARTBEAT_FRESH: std::time::Duration = std::time::Duration::from_millis(300);
/// `start_local` 等待一次心跳的最长时间；宿主正在驱动时 driver 会在下一个 tick 更新。
const BRIDGE_HEARTBEAT_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

/// 常驻派发 `LocalSet` 的驱动任务被丢弃时，清掉线程本地登记，避免后续会话在
/// 已停止的 `LocalSet` 上排队（同一线程顺序运行多个 `LocalSet` 的场景）。
struct BridgeGuard {
    id: usize,
}

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        let stale = BRIDGE_LOCAL.with(|slot| {
            let stale = slot
                .borrow()
                .as_ref()
                .is_some_and(|local| Rc::as_ptr(local) as *const () as usize == self.id);
            if stale {
                *slot.borrow_mut() = None;
            }
            stale
        });
        if stale {
            BRIDGE_HEARTBEAT.with(|slot| *slot.borrow_mut() = None);
        }
    }
}

/// 安装（或复用）本线程的常驻派发 `LocalSet`。返回 `None` 表示当前线程不在
/// `LocalSet` 上下文（无法 `spawn_local`）。
pub(super) fn bridge_local() -> Option<Rc<tokio::task::LocalSet>> {
    BRIDGE_LOCAL.with(|slot| {
        if let Some(local) = slot.borrow().as_ref() {
            return Some(Rc::clone(local));
        }
        let local = Rc::new(tokio::task::LocalSet::new());
        let driver = Rc::clone(&local);
        let guard = BridgeGuard {
            id: Rc::as_ptr(&local) as *const () as usize,
        };
        let heartbeat = Rc::new(std::cell::Cell::new(None));
        let driver_heartbeat = Rc::clone(&heartbeat);
        // `tokio::task::spawn_local` 在 `LocalSet` 之外会 panic；用 `catch_unwind` 探测，
        // 避免把「宿主没建 LocalSet」变成构造期崩溃。
        let spawned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tokio::task::spawn_local(async move {
                let _guard = guard;
                // 心跳 future 永不完成，同时驱动 inner LocalSet。宿主停止驱动外层
                // executor 后不会再有心跳，`start_local` 据此拒绝创建后台记录。
                driver
                    .run_until(async move {
                        loop {
                            driver_heartbeat.set(Some(std::time::Instant::now()));
                            tokio::time::sleep(BRIDGE_HEARTBEAT_INTERVAL).await;
                        }
                    })
                    .await;
            });
        }));
        if spawned.is_err() {
            return None;
        }
        *slot.borrow_mut() = Some(Rc::clone(&local));
        BRIDGE_HEARTBEAT.with(|heartbeat_slot| {
            *heartbeat_slot.borrow_mut() = Some(heartbeat);
        });
        Some(local)
    })
}

/// 会话线程的常驻 `LocalSet` 句柄（后台 `!Send` Work 的执行器）。
///
/// 在 `LocalSet` 上下文内首次调用时会安装常驻派发表；不在其中时返回 `None`。
/// `BackgroundTaskManager::start_local` 用它把任务钉在会话自己的执行器上，而不是
/// 调用点恰好处于的临时 `LocalSet`。
pub(crate) fn session_local_set() -> Option<Rc<tokio::task::LocalSet>> {
    bridge_local()
}

/// 常驻 driver 是否仍在被宿主驱动。
///
/// 等一个短窗口让 driver 更新心跳：调用发生在会话 turn 内时，宿主正在驱动该
/// `LocalSet`，下一次 tick 会把心跳刷新；若宿主只持有但不再驱动这个 executor
/// （例如 per-turn 临时 `LocalSet`），心跳不会更新，返回 `false`。
pub(crate) async fn session_local_driver_is_live() -> bool {
    let Some(heartbeat) = BRIDGE_HEARTBEAT.with(|slot| slot.borrow().clone()) else {
        return false;
    };
    let deadline = std::time::Instant::now() + BRIDGE_HEARTBEAT_WAIT;
    loop {
        if heartbeat
            .get()
            .is_some_and(|at| at.elapsed() <= BRIDGE_HEARTBEAT_FRESH)
        {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
}

/// 在常驻派发表上运行 `!Send` future，`Send` 侧等待结果。
///
/// 返回的 future 只持有 `oneshot::Receiver`（`T: Send` 时为 `Send`），因此满足
/// [`Agent`] 钩子的 `Send` 约束。没有安装派发表时退化为同步轮询。
pub(super) fn dispatch_local<F, T>(future: F) -> futures::future::BoxFuture<'static, Option<T>>
where
    F: std::future::Future<Output = T> + 'static,
    T: Send + 'static,
{
    match bridge_local() {
        Some(local) => {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            local.spawn_local(async move {
                let _ = sender.send(future.await);
            });
            Box::pin(async move { receiver.await.ok() })
        }
        None => {
            let value = run_local_blocking(future);
            Box::pin(async move { value })
        }
    }
}

/// 与 [`dispatch_local`] 相同，但调用方丢弃返回的 future 时中止派发任务。
///
/// 工具执行不能因为 agent run 被取消而继续在 LocalSet 上产生副作用：旧的直接
/// `await tool.execute` 会随调用方 drop 而停止，桥不能削弱这个语义。
pub(super) fn dispatch_local_abortable<F, T>(
    future: F,
) -> futures::future::BoxFuture<'static, Option<T>>
where
    F: std::future::Future<Output = T> + 'static,
    T: Send + 'static,
{
    match bridge_local() {
        Some(local) => {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let task = local.spawn_local(async move {
                let _ = sender.send(future.await);
            });
            let abort = task.abort_handle();
            Box::pin(async move {
                struct AbortOnDrop(tokio::task::AbortHandle);
                impl Drop for AbortOnDrop {
                    fn drop(&mut self) {
                        self.0.abort();
                    }
                }
                let _guard = AbortOnDrop(abort);
                receiver.await.ok()
            })
        }
        None => {
            let value = run_local_blocking(future);
            Box::pin(async move { value })
        }
    }
}

/// 把一段需要扩展运行时（`!Send`）的异步工作投到会话线程的常驻派发表上，从 `Send`
/// 上下文安全等待结果。
///
/// 供宿主/测试 harness 转发 `transformContext` 一类由 agent-core 在 `Send` future 里
/// 调用的钩子。没有安装派发表时返回 `None`（同步轮询失败时同样）。
pub fn run_on_session_thread<F, T>(future: F) -> futures::future::BoxFuture<'static, Option<T>>
where
    F: std::future::Future<Output = T> + 'static,
    T: Send + 'static,
{
    dispatch_local(future)
}

/// 把一段需要扩展运行时的异步工作投到会话线程上 **fire-and-forget**（TS 的
/// `void runner.emit(...)`）。
pub fn spawn_on_session_thread<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    spawn_local_dispatch(future);
}

/// [`run_on_session_thread`] 的同步形态：在调用线程上同步驱动（用于 `onPayload` 一类
/// 签名是同步、返回值必须立刻可用的钩子）。没有常驻派发表时同步轮询。
pub fn run_on_session_thread_blocking<F, T>(future: F) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    run_local_blocking(future)
}

/// 在常驻派发表上派生一个 fire-and-forget future（TS 的 `void fn()`）。
pub(super) fn spawn_local_dispatch<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    match bridge_local() {
        Some(local) => {
            local.spawn_local(future);
        }
        None => {
            let _ = run_local_blocking(future);
        }
    }
}

/// 在同一个线程的 `LocalSet` 上**同步**驱动一个非 `Send` future（退化路径）。
///
/// 只在没有常驻派发表时使用（调用方不在 `LocalSet` 上下文）。与 TS 一样不设超时：
/// 需要定时器/IO 的 future 在这里无法推进，属于宿主必须建立 `LocalSet` 的约束。
pub(super) fn run_local_blocking<F, T>(future: F) -> Option<T>
where
    F: std::future::Future<Output = T>,
{
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    /// 让 `wake` 真正唤醒被 park 的线程，而不是依赖固定间隔的忙轮询。
    struct ThreadWake(std::thread::Thread);

    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    // 在临时 LocalSet 上驱动：`RunUntil::poll` 会进入 LocalSet 上下文，因此扩展派发里
    // 的 `spawn_local`（handler 执行、宿主异步）落到这个 LocalSet，并在后续轮询里由
    // `RunUntil` 的 tick 驱动。waker 只负责唤醒当前线程，不改变 future 的 `Send` 约束。
    let local = tokio::task::LocalSet::new();
    let mut future = std::pin::pin!(local.run_until(future));
    let waker = Waker::from(Arc::new(ThreadWake(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return Some(value),
            // 正常由 waker 唤醒（例如权限确认从其它线程回复）；100ms 只是没有 waker
            // 时的兜底，不再每秒空转上万次。
            Poll::Pending => std::thread::park_timeout(std::time::Duration::from_millis(100)),
        }
    }
}
