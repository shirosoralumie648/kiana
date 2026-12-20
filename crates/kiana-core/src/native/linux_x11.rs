//! `native/linux/src/{clipboard-worker.h,linux-platform-x11.c}` 的 Rust 等价物。
//!
//! 行为契约（`docs/wiki/reference/spec/tui-core.md` §2.16.3/§2.16.4）：
//!
//! - **一个私有工作线程**，忙时其它调用**立即返回不可用**（不排队、不阻塞事件循环）；
//! - 硬 deadline **3 秒**（Rust 侧是 `crate::sleep::sleep_for` 的线程 + waker 定时器，等价于
//!   `pthread_cond_timedwait`；**不使用** `tokio::time::timeout`——没有 Tokio time driver 时
//!   后者 poll 会 panic，见 `await_read` 的注释与测试
//!   `clipboard_futures_do_not_require_a_tokio_runtime`），
//!   transfer 层面的 2000 ms 错误优先上报；
//! - `MAX_CLIPBOARD_BYTES = 50 MiB`；
//! - 超时后到达的结果**丢弃**；
//! - 无 `DISPLAY` → `get_native_clipboard()` 返回 `None`（由父模块在**每次调用**时检查）。
//!
//! ## 实现映射
//!
//! | C（libxcb） | Rust |
//! |---|---|
//! | `pthread_cond_timedwait` + `worker_busy`/`waiting`/`finished` | `WorkerState` 的三个标志 + `tokio::sync::oneshot` |
//! | `xcb_poll_for_reply` / `xcb_poll_for_event` 的 deadline 循环 | `DeadlineStream`：把 2000 ms deadline 塞进 x11rb 的 `Stream::poll` |
//! | `xcb_connect` + `xcb_get_setup` | `parse_display` + `DefaultStream::connect` + `get_auth` + `RustConnection::connect_to_stream_with_auth_info` |
//! | `xcb_atom_t*` 强转（本机序） | `u32::from_ne_bytes`（x11rb 按连接字节序解析，与本机一致） |
//!
//! 三态语义与 `clipboard.h` 一致：`open`/连接失败 → `Unavailable`；selection 读取失败 →
//! `Err("Could not read X11 clipboard")`；没有收到属性（`data == NULL`，Rust 里 `data == None`）
//! → `Empty`；收到零长度属性 → 空值（`Latin1`/`Utf8`/`Buffer`），不是 `Empty`。
//!
//! ## 设计原因
//!
//! X11 的 selection 读取是一段同步握手：`ConvertSelection` → 等 `SelectionNotify` →
//! `GetProperty`，大内容还要多轮 INCR。TUI 事件循环不能被对端 owner（可能卡死）拖住，所以
//! 整段握手放在私有线程，调用方只拿一个 `oneshot` future。私有线程最多被等 3 秒；超时后
//! 结果丢弃，worker 要等线程真正结束才重新可用（`worker_busy` 语义）。2000 ms 的 X11 deadline
//! 与 3 秒的等待是两层独立预算：前者让“传输失败”先以 `Err("Could not read X11 clipboard")`
//! 上报，后者是最后兜底。
//!
//! `DeadlineStream` 把**同一个** 2000 ms deadline 叠在已经建立的 x11rb 连接上，因此 X11 协议
//! 握手（`connect_to_stream_with_auth_info` 的 setup 交换）、TARGETS 查询、
//! `SelectionNotify`/`PropertyNotify` 等待与 INCR 分块共享同一预算；超过之后任何
//! `Stream::poll` 都返回 `TimedOut`，x11rb 把它当连接错误，读取路径随之中止。底层 socket 的
//! 阻塞连接（`DefaultStream::connect`）发生在 `DeadlineStream` 构造之前，不会被该 deadline
//! 中断，只由 OS 的 connect 行为决定（它花掉的时间仍计入同一份预算，因为 deadline 的时间点
//! 在循环之前就已固定）；它若迟迟不返回，外层 3 秒等待只能让调用方先拿到 `Unavailable`，
//! 私有线程仍会卡在 connect 里、`busy` 保持置位。
//!
//! ## 执行流程
//!
//! 1. `get_text`/`get_image` 在**返回 future 之前**调用 `read_job` → `begin_read_with`：
//!    加锁检查 `ready`/`busy`，置 `busy`/`waiting`、递增 `epoch`，再 `spawn` 私有线程。
//!    因此“发起调用”本身就占住 worker；忙时直接得到 `Unavailable`。
//! 2. 私有线程执行 `read_clipboard`：`X11Clipboard::open`（连接 + 建窗 + intern atoms）→
//!    `preferred_target`（查 TARGETS，按表顺序选 target）→ `request_selection`（属性读取与
//!    INCR 累积）→ 归纳为 `ReadAttempt::{Unavailable, Value, Failed}`。
//! 3. 线程结束时若 `epoch` 未变：置 `finished`；若调用方已超时（`waiting == false`）则丢弃
//!    结果并清 `busy`，否则通过 `oneshot` 把结果交给等待者。
//! 4. `await_read` 让 `oneshot` 与 3 秒定时器竞争；之后再次校验 `epoch` 并复位
//!    `waiting`/`busy`。
//! 5. `text_value`/`image_value` 把 `ReadAttempt` 映射成三态或 `Err`。
//!
//! ## 注意事项
//!
//! - **单 worker、无队列**：`busy` 期间所有调用立即 `Unavailable`；这是 `clipboard-worker.h`
//!   的契约，不要改成排队或阻塞等待。
//! - **future 可能从未被 poll**：`ReadJob` 在 future 创建时就存在，Drop 时按 `epoch` 释放
//!   worker；没有它会让 `busy` 永久泄漏（见测试
//!   `dropping_an_unpolled_read_releases_the_worker`）。
//! - 线程捕获读取操作中的 panic，返回 `Unavailable` 并完成作业状态更新。
//! - **`epoch` 防止跨作业误清理**：旧作业的 Drop 或迟到线程只能修改属于自己 `epoch` 的状态。
//! - 锁中毒：`is_ready` 返回 `false`、`begin_read_with` 返回 `None`（都当作不可用）；线程收尾、
//!   `await_read` 与 `ReadJob::drop` 则用 `into_inner` 继续执行，不 panic。
//! - `MAX_CLIPBOARD_BYTES` 是**累积**上限（单块与 INCR 总量都受限）；超限走读取失败 `Err`，
//!   不是 `Empty`。
//! - 无 `DISPLAY` 的判定在父模块 `native::get_native_clipboard` 中**每次调用**执行；本模块
//!   `X11Clipboard::open` 内部再解析一次 `$DISPLAY`，直接构造本类型时同样适用。
//!
//! ## 阅读顺序
//!
//! `DeadlineStream`（超时如何注入 x11rb）→ `WorkerState`/`begin_read_with`/`ReadJob`/
//! `await_read`（线程与状态机）→ `X11Clipboard`（协议握手）→ `PropertyData`（属性校验与
//! INCR 合并）→ `text_value`/`image_value`（三态映射）→ 文件末尾的单元测试。

use std::io;
use std::os::unix::io::AsRawFd;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use x11rb::rust_connection::{DefaultStream, PollMode, Stream};
use x11rb::utils::RawFdContainer;

use super::{ClipboardError, ClipboardFuture, ClipboardValue, NativeClipboard};

pub(super) mod connection;
mod selection;
use selection::{ReadAttempt, image_value, read_clipboard, text_value};

/// `clipboard-worker.h` 的 3 秒等待（“Allow the two-second transfer deadline to report its own
/// error first”）。
///
/// 与 `CLIPBOARD_TIMEOUT_MS` 是两层预算：2000 ms 的 X11 deadline 先让传输错误以 `Err` 上报，
/// 这里的 3 秒只兜底“线程完全卡死/连接不返回”的情况，超时结果是 `Unavailable`。
const WORKER_TIMEOUT: Duration = Duration::from_secs(3);

// ---------------------------------------------------------------------------
// 带 deadline 的 x11rb stream
// ---------------------------------------------------------------------------

/// 在 x11rb 的 `Stream` 上叠加一个硬 deadline：`poll` 最多等到 `deadline`，超时返回
/// `TimedOut`（x11rb 会把它当作连接错误上报，等价于 C 里 `wait_for_input` 返回 false）。
///
/// 为什么需要它：`Stream::poll` 只承诺“阻塞到可读/可写或出错”，没有超时参数；x11rb 的连接
/// 握手、`get_property` 的回复等待和 `wait_for_event` 都会走到这里，所以在这一层加超时能
/// 同时覆盖所有阻塞点。剪贴板传输共用一个截止时间，终端按键查询则每次单独计时。
///
/// `read`/`write` 直接转发给内部的 `DefaultStream`：本类型只改变“等多久”，不改变字节搬运。
struct DeadlineStream {
    inner: DefaultStream,
    deadline: Mutex<Instant>,
}

impl Stream for DeadlineStream {
    fn poll(&self, mode: PollMode) -> io::Result<()> {
        loop {
            let remaining = self
                .deadline
                .lock()
                .map_err(|_| io::Error::other("X11 deadline"))?
                .saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "X11 request deadline exceeded",
                ));
            }
            let mut events: libc::c_short = 0;
            if mode.readable() {
                events |= libc::POLLIN;
            }
            if mode.writable() {
                events |= libc::POLLOUT;
            }
            let mut descriptor = libc::pollfd {
                fd: self.inner.as_raw_fd(),
                events,
                revents: 0,
            };
            let timeout = remaining.as_millis().max(1).min(i32::MAX as u128) as libc::c_int;
            // SAFETY: 单个 pollfd，指针与长度一致；fd 在 self 存活期间有效。
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            if ready > 0 {
                // 不区分 revents：可读、可写与 POLLERR/POLLHUP 都交回上层，真正的错误由随后
                // 的 read/write 返回（与 x11rb 对 Stream 的用法一致）。
                return Ok(());
            }
            if ready == 0 {
                // 超时：回到循环顶部触发 deadline 检查。
                continue;
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                // 信号打断不算超时，用剩余预算重试；否则会把 EINTR 误报成连接失败。
                continue;
            }
            return Err(error);
        }
    }

    fn read(&self, buf: &mut [u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
        self.inner.read(buf, fds)
    }

    fn write(&self, buf: &[u8], fds: &mut Vec<RawFdContainer>) -> io::Result<usize> {
        self.inner.write(buf, fds)
    }
}

// ---------------------------------------------------------------------------
// 工作线程状态（clipboard-worker.h 的静态变量）
// ---------------------------------------------------------------------------

/// `worker_ready` / `worker_busy` / `worker_waiting` / `worker_finished` 的等价物。
///
/// 所有读写都在 `LinuxX11Clipboard::state` 的 `Mutex` 下；临界区只做标志位判断与赋值，
/// 不持锁执行 I/O（I/O 在私有线程里）。`is_ready`/`begin_read_with` 把锁中毒当作不可用；
/// 线程收尾、`await_read` 与 `ReadJob::drop` 则用 `into_inner` 继续，因为这里的状态只是几个
/// 布尔标志，不会出现半更新。
#[derive(Debug)]
struct WorkerState {
    /// `worker_ready`：工作线程可用。Rust 侧没有 `pthread_condattr_setclock` 失败路径
    /// （用 `Instant` + `crate::sleep::sleep_for` 的后台线程 + waker 定时器），构造后恒为
    /// `true`。
    ready: bool,
    /// `worker_busy`：私有线程正在读，其它调用立即返回 `Unavailable`。
    busy: bool,
    /// `worker_waiting`：调用方仍在等待（超时后置 `false`，迟到的结果被丢弃）。
    waiting: bool,
    /// `worker_finished`：私有线程已写完结果。
    finished: bool,
    /// 作业代号。C 里每个 job 由 `clipboard_execute` 独占，清理只可能属于当前 job；Rust 的
    /// future 可能被丢弃，旧作业的迟到清理（Drop/线程收尾）不能影响已经开始的新作业。
    /// 只有 `epoch` 与作业自身一致的清理才会修改 `busy`/`waiting`/`finished`。
    epoch: u64,
}

impl Default for WorkerState {
    fn default() -> Self {
        WorkerState {
            ready: true,
            busy: false,
            waiting: false,
            finished: false,
            epoch: 0,
        }
    }
}

/// `linux-platform-x11.node` 的等价物。
///
/// 一个实例代表**一个可复用的工作线程槽位**，不是一条 X11 连接：每次读取都由私有线程新建
/// 连接（`X11Clipboard::open`），线程结束即释放。本类型只持有共享状态
/// `Arc<Mutex<WorkerState>>`，可以跨线程共享；父模块用 `Arc` 把它缓存成进程级单例
/// （`native::linux_clipboard`）。
///
/// 构造不做任何 I/O，也不探测 `DISPLAY`。`is_ready()` 只有在锁中毒时才可能返回 `false`
/// （`ready` 标志本身没有置 false 的代码路径）。
pub struct LinuxX11Clipboard {
    state: Arc<Mutex<WorkerState>>,
}

impl Default for LinuxX11Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxX11Clipboard {
    /// `pthread_once(initialize_worker_condition)` 的等价物。
    ///
    /// 只初始化共享状态，不做 I/O、不探测 X server；构造后 `is_ready()` 为 `true`。
    pub fn new() -> Self {
        LinuxX11Clipboard {
            state: Arc::new(Mutex::new(WorkerState::default())),
        }
    }

    /// `worker_ready`：工作线程是否可用。锁中毒按“不可用”处理（不 panic，与三态语义一致）。
    pub fn is_ready(&self) -> bool {
        self.state.lock().map(|state| state.ready).unwrap_or(false)
    }

    /// `clipboard_execute` 的前半段：占住 worker，起私有线程执行一次读取。
    ///
    /// `None` 表示忙 / 不可用（TS 里 `job->format` 保持 `CLIPBOARD_UNAVAILABLE`）。
    ///
    /// 占位发生在**返回 future 之前**：TS 的 `getText()` 调用即执行 `queue_clipboard`，busy
    /// 判定在调用时刻完成；若把占位推迟到首次 poll，连续两次调用都会成功，破坏“忙时立即
    /// 不可用”的契约（见测试 `a_busy_worker_returns_unavailable_without_queueing`）。
    ///
    /// 线程 spawn 失败时回滚 `busy`/`waiting` 并返回 `None`，调用方据此得到 `Unavailable`。
    /// `epoch` 在锁内递增并随作业传递，使迟到的清理只能作用于本作业。
    fn begin_read_with<F>(&self, work: F) -> Option<(u64, oneshot::Receiver<ReadAttempt>)>
    where
        F: FnOnce() -> ReadAttempt + Send + 'static,
    {
        let epoch = {
            let mut state = self.state.lock().ok()?;
            if !state.ready || state.busy {
                return None;
            }
            state.epoch = state.epoch.wrapping_add(1);
            state.busy = true;
            state.waiting = true;
            state.finished = false;
            state.epoch
        };

        let shared = Arc::clone(&self.state);
        let (sender, receiver) = oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("kiana-tui-x11-clipboard".to_string())
            .spawn(move || {
                // 先完成状态更新，再在闭包退出时丢弃 panic payload。
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
                let attempt = match outcome {
                    Ok(attempt) => attempt,
                    Err(_) => ReadAttempt::Unavailable,
                };
                let mut late = true;
                {
                    let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                    if state.epoch == epoch {
                        state.finished = true;
                        // 调用方已超时：丢弃迟到结果并释放 worker。
                        late = !state.waiting;
                        if late {
                            state.busy = false;
                        }
                    }
                }
                if !late {
                    // 调用方丢弃了 future（等价于超时）：同样释放 worker，避免永久 busy。
                    if sender.send(attempt).is_err() {
                        let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                        if state.epoch == epoch {
                            state.busy = false;
                        }
                    }
                }
            });
        if spawned.is_err() {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if state.epoch == epoch {
                state.busy = false;
                state.waiting = false;
            }
            return None;
        }
        Some((epoch, receiver))
    }

    /// 一次读取的 future：`work` 在私有线程执行，最多等 3 秒，结果按三态映射。
    ///
    /// `work` 是 `Send + 'static`（要搬进线程）；`map` 是函数指针，在 future 被 poll 的线程上
    /// 执行，把 `ReadAttempt` 转成三态。`begin_read_with` 返回 `None` 时直接给一个已完成的
    /// `Unavailable` future，不创建线程。
    fn read_job<T, F>(
        &self,
        work: F,
        map: fn(ReadAttempt) -> Result<ClipboardValue<T>, ClipboardError>,
    ) -> ClipboardFuture<'_, T>
    where
        T: Send + 'static,
        F: FnOnce() -> ReadAttempt + Send + 'static,
    {
        match self.begin_read_with(work) {
            Some((epoch, receiver)) => {
                let state = Arc::clone(&self.state);
                // 守卫必须在 **future 创建时**就存在：调用方可能从未 poll 就丢弃 future，
                // 此时只有 Drop 能释放 worker（C 的 promise 总会 settle，不存在这种状态）。
                let job = ReadJob {
                    state: Arc::clone(&state),
                    epoch,
                };
                Box::pin(async move {
                    let _job = job;
                    map(await_read(&state, receiver, epoch).await)
                })
            }
            None => Box::pin(async { Ok(ClipboardValue::Unavailable) }),
        }
    }
}

impl NativeClipboard for LinuxX11Clipboard {
    /// 读取 X11 `CLIPBOARD` 的文本。
    ///
    /// 返回：worker 忙 / 无 `DISPLAY` / 连接失败 / 等待超时（3 秒）→ `Unavailable`；owner 没有
    /// 提供文本 target → `Empty`；读取失败 → `Err("Could not read X11 clipboard")`；成功时
    /// `STRING` 按 Latin-1 解码，其余按 UTF-8（非法序列替换为 U+FFFD）。
    fn get_text(&self) -> ClipboardFuture<'_, String> {
        self.read_job(|| read_clipboard(false), text_value)
    }

    /// 读取 X11 `CLIPBOARD` 的图片。三态语义与 `get_text` 相同，成功时返回原始字节
    /// （不做解码或格式转换）。
    fn get_image(&self) -> ClipboardFuture<'_, Vec<u8>> {
        self.read_job(|| read_clipboard(true), image_value)
    }
}

/// 一次读取的所有权守卫：future 被丢弃（未 poll 或等待中被丢弃）时释放 worker。
///
/// 没有它时，若调用方创建 future 后从不 poll 就丢弃，私有线程仍会 `send` 成功（接收端当时
/// 还活着），`waiting` 保持 `true` → `busy` 永远不被清除，之后所有读取都返回 `Unavailable`。
///
/// `epoch` 匹配时，Drop 总是清 `waiting`；只有 `finished` 为真时才同时清 `busy`——线程仍在
/// 运行时 `busy` 必须保持置位，否则会出现两个线程同时执行 X11 读取（见测试
/// `worker_wait_gives_up_after_three_seconds` 的断言）。`epoch` 不匹配（新作业已经开始）时
/// Drop 直接返回，不修改任何标志。
struct ReadJob {
    state: Arc<Mutex<WorkerState>>,
    epoch: u64,
}

impl Drop for ReadJob {
    fn drop(&mut self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if state.epoch != self.epoch {
            return;
        }
        state.waiting = false;
        if state.finished {
            state.busy = false;
        }
    }
}

/// `clipboard_execute` 的后半段：最多等 3 秒；超时后结果丢弃、调用方拿到 `Unavailable`。
///
/// TS 的 promise 与 executor 无关；这里不用 `tokio::time::timeout`（没有 Tokio time driver
/// 时 poll 会 panic），改用 [`crate::sleep::sleep_for`] 的线程 + waker 定时器。
///
/// 两个事件源竞争，每次 poll 先看 `oneshot` 再看定时器：
/// - `oneshot` 就绪 → 采用结果；发送端断开时按 `Unavailable` 处理。
/// - 定时器就绪 → 用 `try_recv` 再取一次“刚好到达”的结果（对齐 C 中
///   `pthread_cond_timedwait` 返回 0 时取走结果的情形），取不到就是 `Unavailable`。
///
/// 无论哪条路径返回，都会在锁内按 `epoch` 复位 `waiting`；`finished` 为真才清 `busy`，
/// 保证私有线程还在跑时 worker 不会被第二次占用。
async fn await_read(
    shared: &Arc<Mutex<WorkerState>>,
    receiver: oneshot::Receiver<ReadAttempt>,
    epoch: u64,
) -> ReadAttempt {
    let mut receiver = receiver;
    let mut timer = crate::sleep::sleep_for(WORKER_TIMEOUT);
    let attempt = std::future::poll_fn(|context| {
        match Pin::new(&mut receiver).poll(context) {
            std::task::Poll::Ready(Ok(attempt)) => return std::task::Poll::Ready(attempt),
            std::task::Poll::Ready(Err(_)) => {
                return std::task::Poll::Ready(ReadAttempt::Unavailable);
            }
            std::task::Poll::Pending => {}
        }
        if Pin::new(&mut timer).poll(context).is_ready() {
            // TS：超时后即使结果刚好到达也不采用（`worker_finished` 为 false 时 job 保持空）；
            // 但若私有线程先完成，`pthread_cond_timedwait` 会返回 0 并取走结果。
            return std::task::Poll::Ready(match receiver.try_recv() {
                Ok(attempt) => attempt,
                Err(_) => ReadAttempt::Unavailable,
            });
        }
        std::task::Poll::Pending
    })
    .await;

    let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
    if state.epoch == epoch {
        state.waiting = false;
        if state.finished {
            state.busy = false;
        }
    }
    drop(state);
    attempt
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `clipboard-worker.h` 的 3 秒等待：超时 → `Unavailable`（不是错误），且 `waiting` 复位。
    #[tokio::test]
    async fn worker_wait_gives_up_after_three_seconds() {
        let shared = Arc::new(Mutex::new(WorkerState {
            ready: true,
            busy: true,
            waiting: true,
            finished: false,
            epoch: 1,
        }));
        let (sender, receiver) = oneshot::channel::<ReadAttempt>();
        let started = Instant::now();
        let attempt = await_read(&shared, receiver, 1).await;
        let elapsed = started.elapsed();

        assert!(matches!(attempt, ReadAttempt::Unavailable));
        assert!(
            elapsed >= WORKER_TIMEOUT - Duration::from_millis(50),
            "the wait must last the full 3 seconds, got {elapsed:?}"
        );
        assert!(
            elapsed < WORKER_TIMEOUT + Duration::from_secs(2),
            "the wait must be bounded, got {elapsed:?}"
        );
        let state = shared.lock().unwrap();
        assert!(!state.waiting);
        assert!(state.busy, "the worker is still running, so busy stays set");
        drop(sender); // 迟到的结果被丢弃。
    }

    /// 调用方创建 future 后从不 poll 就丢弃：私有线程完成时 `send` 成功（接收端当时还在），
    /// 若没有 Drop 清理，`waiting` 会一直为 `true`、`busy` 永不清除，后续读取全部变成
    /// `Unavailable`（C 里 promise 总会 settle，不存在这个状态）。
    #[test]
    fn dropping_an_unpolled_read_releases_the_worker() {
        let clipboard = LinuxX11Clipboard::new();
        let future = clipboard.read_job(|| panic!("X11 clipboard failure"), text_value);

        // 等私有线程完成（结果已 send，但 future 从未 poll）。
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(2) {
            if clipboard
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .finished
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            clipboard
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .finished,
            "the private worker must have finished"
        );

        drop(future);

        let state = clipboard
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert!(
            !state.busy,
            "dropping an unpolled read must release the worker"
        );
        assert!(!state.waiting);
        drop(state);

        assert!(
            clipboard
                .begin_read_with(|| ReadAttempt::Unavailable)
                .is_some(),
            "a later read must not see a leaked busy worker"
        );
    }
}
