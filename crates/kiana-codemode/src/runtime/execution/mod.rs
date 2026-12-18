//! 一次脚本执行的宿主侧，对应 `packages/codemode/src/runtime/execution.ts`。
//! 1. [`CodemodeSandboxBase`] 创建执行并安排超时与取消监听。
//! 2. [`VmLauncher`] 启动 VM，宿主处理消息并投递调用结果。
//! 3. 首个终态事件决定结果。宿主取消在途调用，等待停止请求完成后广播结果。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use indexmap::IndexMap;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::runtime::protocol::{
    HostToWorkerMessage, VmDeterministic, VmGlobalInfo, VmStartData, VmToolInfo,
};
use crate::types::{
    BoxFuture, CodemodeCall, CodemodeDeclaredGlobal, CodemodeDeclaredTool, CodemodeDuring,
    CodemodeError, CodemodeErrorKind, CodemodeOutputItem, CodemodeResult, CodemodeStoreWrites,
    CodemodeTool,
};

mod admission;
mod bridge;
mod calls;
mod deadline;
mod events;
mod launcher;
mod progress;
mod queue;
mod sandbox;
mod sleep;

pub use admission::CodemodeToolCallLimits;
use events::EventEmitter;
pub use events::{CodemodeEvent, CodemodeEventHandler};
pub use launcher::{HostEventLoop, VmChannel, VmEvents, VmLauncher, error_message};
use progress::Shared;
pub use sandbox::{CodemodeSandboxBase, DEFAULT_TIMEOUT_MS, SandboxClosed, StartError};

/// 宿主与 VM 之间的通道状态：channel 未就绪前回复排队。
#[derive(Default)]
struct ChannelState {
    /// launcher 返回的 VM 句柄；`None` 表示 channel 尚未安装——launcher 仍在启动，或启动
    /// 失败/执行已结束而从未安装。
    channel: Option<Arc<dyn VmChannel>>,
    /// channel 就绪前产生的宿主消息，按产生顺序保存。
    unsent: Vec<HostToWorkerMessage>,
}

/// 从 `catch_unwind` 的载荷里取文本：`panic!("literal")` 的载荷是 `&str`，
/// `panic!("{x}")` 与 `std::panic::panic_any(String)` 是 `String`，其它类型回落到
/// `"an unknown error"`。
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "an unknown error".to_string()
    }
}

/// 轮询一个 future，把**轮询期间的 panic** 折成 `Err(payload)`。
///
/// TS 的 `try { await tool.execute(...) } catch` 覆盖的是工具的整个生命周期；Rust 里「异步
/// 工具抛错」的惯用写法就是 panic，因此在 `.await` 上也要接住（只在创建 future 时
/// `catch_unwind` 不够：panic 发生在 `poll` 里，会直接杀掉宿主任务）。
///
/// `Pin<Box<F>>` 是 `Unpin`，所以投影不需要 unsafe；捕获到 panic 后立即返回 `Ready`，不会再
/// 轮询已经 panic 的 future。
struct CatchUnwind<F: std::future::Future>(std::pin::Pin<Box<F>>);

impl<F: std::future::Future> CatchUnwind<F> {
    fn new(future: F) -> Self {
        CatchUnwind(Box::pin(future))
    }
}

impl<F: std::future::Future> std::future::Future for CatchUnwind<F> {
    type Output = Result<F::Output, Box<dyn std::any::Any + Send>>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let this = self.get_mut();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            this.0.as_mut().poll(context)
        })) {
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Ok(std::task::Poll::Ready(value)) => std::task::Poll::Ready(Ok(value)),
            Err(payload) => std::task::Poll::Ready(Err(payload)),
        }
    }
}

/// 执行宿主回调并把 panic 折成 `Sandbox host failed:` 的文本（TS 的 `throw` 在 `receive` 的 catch 里）。
fn call_host<F: FnOnce()>(callback: F) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback)).map_err(panic_message)
}

/// 宿主的运行时句柄；调用方不在 Tokio 运行时内时退回到进程级运行时（见模块文档）。
///
/// 兜底运行时是 `static` 的 multi-thread runtime（2 个 worker 线程、`enable_all`），第一次
/// 需要时创建、进程结束前不关闭，因此本模块 `spawn` 的任务不会因为调用方没有 runtime 而
/// 无处执行。
fn runtime_handle() -> tokio::runtime::Handle {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return handle;
    }
    static FALLBACK: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    FALLBACK
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("codemode: building the fallback Tokio runtime")
        })
        .handle()
        .clone()
}

/// `Execution.executors`：已注册工具与全局函数的查找表。
///
/// TS 里 `tools` 是执行开始时的快照、`globals` 是 sandbox 的活表（构造后新注册的全局函数
/// 能被在途执行看到）——两者语义不同，因此这里分别是不可变快照与共享的可变表。
pub(crate) struct Executors {
    pub(crate) tools: Arc<IndexMap<String, CodemodeTool>>,
    pub(crate) globals: Arc<Mutex<IndexMap<String, CodemodeTool>>>,
}

/// 宿主控制的 run 的回调（`start()` 路径）。
///
/// TS: `execution.ts#Control`。
#[derive(Clone)]
pub(crate) struct Control {
    /// VM 报告指纹时调用，参数是 `message.fingerprint`。
    pub(crate) on_started: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// VM 发起调用时调用；宿主已经在 `pending` 里登记，回答走 `CodemodeRun::deliver`。
    pub(crate) on_call: Option<Arc<dyn Fn(crate::types::CodemodeHostCall) + Send + Sync>>,
    /// VM 处理完结果 `seq` 并再次等待时调用，第二个参数是到那时为止发出的调用数。
    pub(crate) on_idle: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
}

/// [`Execution`] 的构造参数。
///
/// TS: `execution.ts#ExecutionOptions`。
pub(crate) struct ExecutionOptions {
    pub(crate) code: String,
    pub(crate) tools: Vec<CodemodeDeclaredTool>,
    pub(crate) globals: Vec<CodemodeDeclaredGlobal>,
    pub(crate) executors: Executors,
    pub(crate) timeout_ms: f64,
    pub(crate) signal: Option<CancellationToken>,
    /// `signal.reason` 的 `message`（TS: `reason instanceof Error ? reason.message : undefined`）。
    pub(crate) abort_reason: Option<String>,
    pub(crate) memory_limit_bytes: Option<f64>,
    pub(crate) tool_call_limits: CodemodeToolCallLimits,
    /// `load()` 的初值快照：key → JSON 文本（`serialize_store` 的输出）。
    pub(crate) store: IndexMap<String, String>,
    /// `Some` = `start()` 的确定性 run；`None` = `execute()`。
    pub(crate) deterministic: Option<VmDeterministic>,
    /// `start()` 的宿主回调；`None` 表示 `execute()`（宿主自己执行工具）。
    pub(crate) control: Option<Control>,
    pub(crate) on_event: Option<CodemodeEventHandler>,
    /// VM 启动器：由具体 sandbox 子类（host/inline/remote）注入。
    pub(crate) launch: VmLauncher,
}

/// 在独立 VM 里跑一次脚本。
///
/// TS: `execution.ts#Execution`。
pub(crate) struct Execution {
    /// 所有后台任务的 Tokio 句柄（deadline、abort 监听、launcher、工具调用、`stop`）。
    handle: tokio::runtime::Handle,
    /// 结果广播通道：`finish()` 写入一次，所有 `result_future` 读同一份。
    result_tx: watch::Sender<Option<CodemodeResult>>,
    /// 常驻接收端：保证 `result_tx.send` 永不因「暂无接收者」而丢弃结果（TS 的 Promise 与是否
    /// 有人 await 无关）。字段本身不被读取，存在即用途。
    _result_keepalive: watch::Receiver<Option<CodemodeResult>>,
    /// 终态标志：`finish()` 以 `swap` 决胜；置位后消息、`deliver` 与后续终态事件都被丢弃。
    finished: Arc<AtomicBool>,
    force_stop: Arc<AtomicBool>,
    /// 工具/全局函数查找表（`execute` 路径使用；`start` 路径是空表，调用全走 `control`）。
    executors: Executors,
    /// `start` 路径的宿主回调；`None` 表示 `execute` 路径（宿主自己执行工具）。
    control: Option<Control>,
    events: Option<EventEmitter>,
    /// 调用队列同步查看这次执行的取消请求，监听任务负责最终结算。
    abort_signal: Option<CancellationToken>,
    /// `signal.reason` 是 `Error` 时的 `message`（TS: `Execution.onAbort`）。
    abort_reason: Option<String>,
    /// launcher 返回的 VM 句柄，以及 channel 就绪前的待发回复。
    channel: Mutex<ChannelState>,
    /// `deliver` 已用过的结果号与在途调用（id → 调用）。
    shared: Mutex<Shared>,
    /// 累积的输出项，`finish` 时克隆进结果。
    output: Mutex<Vec<CodemodeOutputItem>>,
    /// 按登记顺序累积的工具调用记录（全局调用不记账），`finish` 时克隆进结果。
    calls: Mutex<Vec<CodemodeCall>>,
    /// deadline 任务句柄；`finish`（或 `Drop`）时 abort。
    timer: Mutex<Option<JoinHandle<()>>>,
    timeout_ms: f64,
    preparing: AtomicBool,
    script_started: watch::Sender<Option<tokio::time::Instant>>,
    /// abort 监听任务句柄；`finish`（或 `Drop`）时 abort，等价 TS 的 `{once:true}` 移除。
    abort_listener: Mutex<Option<JoinHandle<()>>>,
    /// Inline VM 占住宿主事件循环时，abort 通知等它让出。
    host_event_loop: Arc<HostEventLoop>,
}

impl Execution {
    /// 启动准备计时和 abort 监听，然后请求 launcher 启动 VM。
    ///
    /// TS: `execution.ts#Execution.constructor`。
    fn start(options: ExecutionOptions) -> Arc<Execution> {
        let handle = runtime_handle();
        let code = crate::source::strip_markdown_code_fence(options.code);
        let timeout_ms = if options.control.is_none() {
            crate::source::source_header_options(&code)
                .and_then(|header| header.timeout_ms)
                .filter(|header| options.timeout_ms.is_infinite() || *header < options.timeout_ms)
                .unwrap_or(options.timeout_ms)
        } else {
            options.timeout_ms
        };
        let (result_tx, _result_keepalive) = watch::channel(None);
        let (script_started, script_start) = watch::channel(None);
        let execution = Arc::new(Execution {
            handle: handle.clone(),
            result_tx,
            _result_keepalive,
            finished: Arc::new(AtomicBool::new(false)),
            force_stop: Arc::new(AtomicBool::new(false)),
            executors: options.executors,
            control: options.control,
            events: options.on_event.map(EventEmitter::new),
            abort_signal: options.signal,
            abort_reason: options.abort_reason,
            channel: Mutex::new(ChannelState::default()),
            shared: Mutex::new(Shared::with_limits(options.tool_call_limits)),
            output: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
            timer: Mutex::new(None),
            timeout_ms,
            preparing: AtomicBool::new(false),
            script_started,
            abort_listener: Mutex::new(None),
            host_event_loop: Arc::new(HostEventLoop::new()),
        });

        let mut timer = execution.timer.lock().expect("timer mutex");
        *timer = Some(handle.spawn(Arc::clone(&execution).watch_deadlines(script_start)));
        drop(timer);

        // 2. abort：已取消则立即结束，否则挂一个监听（`{once:true}`，finish 时移除）。
        if let Some(signal) = &execution.abort_signal {
            if signal.is_cancelled() {
                execution.on_abort();
            } else {
                let this = Arc::clone(&execution);
                let signal = signal.clone();
                let host_event_loop = Arc::clone(&execution.host_event_loop);
                let mut listener = execution.abort_listener.lock().expect("abort mutex");
                *listener = Some(handle.spawn(async move {
                    signal.cancelled().await;
                    // abort 事件同样要等宿主事件循环能跑（inline 的 VM 计算期间不行）。
                    host_event_loop.wait_until_idle().await;
                    this.on_abort();
                }));
            }
        }
        if execution.finished.load(Ordering::SeqCst) {
            // 已经终态（信号在构造时就已取消 → `on_abort` → `finish`）：不再启动 VM。
            // TS 的构造函数在这里直接 return，launcher 根本不会被调用（tests/execution.rs 的
            // `an_already_cancelled_signal_finishes_before_launching` 锁定这一点）。
            return execution;
        }

        let data = VmStartData {
            code,
            tools: options
                .tools
                .iter()
                .map(|tool| VmToolInfo {
                    name: tool.name.clone(),
                    js_name: tool.script_name(),
                    description: tool.description.clone().unwrap_or_default(),
                })
                .collect(),
            globals: options
                .globals
                .iter()
                .map(|global| VmGlobalInfo {
                    name: global.name.clone(),
                    spread: global.spread == Some(true),
                })
                .collect(),
            memory_limit_bytes: options.memory_limit_bytes,
            store: options.store,
            deterministic: options.deterministic,
        };
        let events: Arc<dyn VmEvents> = Arc::new(ExecutionEvents(Arc::clone(&execution)));
        let launch = options.launch;
        let this = Arc::clone(&execution);
        handle.spawn(async move {
            // TS: `new Promise(resolve => resolve(options.launch(data, events))).then(…, error =>
            // finish({kind:"sandbox", message: errorMessage(error)}))`——launcher 的同步 throw 与
            // future 的 reject 是同一条路径。Rust 的 launcher 只有 panic 能表达 throw，因此创建
            // 与轮询两处都接住，统一落到 `finish(...)`；否则任务直接消失，执行永远不结算。
            let started = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                launch(data, events)
            })) {
                Ok(future) => match CatchUnwind::new(future).await {
                    Ok(started) => started,
                    Err(payload) => Err(panic_message(payload)),
                },
                Err(payload) => Err(panic_message(payload)),
            };
            match started {
                Ok(channel) => {
                    if !this.preparing.load(Ordering::Acquire) {
                        this.script_ready();
                    }
                    if this.finished.load(Ordering::SeqCst) {
                        channel.stop().await;
                        return;
                    }
                    this.install_channel(channel);
                }
                Err(message) => this.finish(
                    Some(CodemodeError::new(CodemodeErrorKind::Sandbox, message)),
                    None,
                    None,
                    None,
                ),
            }
        });
        execution
    }

    /// 结果 future（多个调用方共享同一份结果）。
    ///
    /// 返回的 future 自己持有 `Arc<Execution>`（TS 的 Promise 由 `Execution` 对象上的闭包
    /// `resolveResult` 支撑，只要有人在等就已经存在）。因此宿主丢掉 `CodemodeSandbox` 时，
    /// 在途执行的 result future 仍能正常结算，不会看到「发送方先消失」。
    fn result_future(self: &Arc<Self>) -> BoxFuture<'static, CodemodeResult> {
        let mut receiver = self.result_tx.subscribe();
        let keepalive = Arc::clone(self);
        Box::pin(async move {
            // 保活：sender 由 `Execution` 持有，`keepalive` 让 `Execution` 至少活到这个 future
            // 被 drop 或结算。
            let _keepalive = keepalive;
            loop {
                if let Some(result) = receiver.borrow_and_update().clone() {
                    return result;
                }
                if receiver.changed().await.is_err() {
                    // sender 随 `_keepalive` 一起存续；只有 `Execution` 被回收才可能到这里，
                    // 而那时结果必然已经写过（`finish` 在同一个 `Execution` 上）。
                    return receiver.borrow().clone().unwrap_or_else(|| {
                        CodemodeResult::failure(
                            CodemodeError::new(
                                CodemodeErrorKind::Sandbox,
                                "the execution was dropped before it settled",
                            ),
                            Vec::new(),
                            Vec::new(),
                            None,
                        )
                    });
                }
            }
        })
    }

    fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    /// `abort(message)`：以 `kind: "aborted"` 结束，返回结果 future。
    fn abort(self: &Arc<Self>, message: &str) -> BoxFuture<'static, CodemodeResult> {
        self.finish(
            Some(CodemodeError::new(CodemodeErrorKind::Aborted, message)),
            None,
            None,
            None,
        );
        self.result_future()
    }

    /// 调用方 abort 的监听回调。
    ///
    /// TS: `execution.ts#Execution.onAbort`：`signal.reason instanceof Error ? reason.message :
    /// "Execution aborted"`。`signal.reason` 在 Rust 侧由 [`ExecutionOptions::abort_reason`] 承载
    /// （冻结的 `signal` 只有 [`CancellationToken`]，见模块文档）：显式 reason 走
    /// `Some(reason)`；`None` 对应「调用方无参 `abort()`」——Node/Bun 把 `reason` 设成
    /// `message` 为 `This operation was aborted` 的 DOMException，且它 `instanceof Error`，
    /// 所以可观察文本就是 `This operation was aborted`。
    fn on_abort(self: &Arc<Self>) {
        let message = match &self.abort_reason {
            Some(reason) => reason.clone(),
            None => "This operation was aborted".to_string(),
        };
        self.finish(
            Some(CodemodeError::new(CodemodeErrorKind::Aborted, message)),
            None,
            None,
            None,
        );
    }

    /// 有 channel 直接投递，否则排队等 channel 到达。
    fn post(&self, message: HostToWorkerMessage) {
        let mut state = self.channel.lock().expect("channel mutex");
        if self.calls_stopped() {
            return;
        }
        match &state.channel {
            Some(channel) => {
                let channel = Arc::clone(channel);
                drop(state);
                channel.post(message);
            }
            None => state.unsent.push(message),
        }
    }

    /// launcher 返回 channel：已结束则直接请它停止，否则装上并把排队的回复冲洗出去。
    fn install_channel(self: &Arc<Self>, channel: Arc<dyn VmChannel>) {
        let mut state = self.channel.lock().expect("channel mutex");
        if self.is_finished() {
            // `finish()` 在 channel 装上之前就跑完了：它看到的 channel 是 `None`，因此这里负责
            // 请求停止（TS 在构造函数里用 `finished` 检查覆盖同一条路径）。
            drop(state);
            self.stop_channel(channel);
            return;
        }
        state.channel = Some(Arc::clone(&channel));
        let unsent = std::mem::take(&mut state.unsent);
        drop(state);
        for message in unsent {
            if self.calls_stopped() {
                break;
            }
            channel.post(message);
        }
    }

    /// 不阻塞地请求 channel 停止；`stop()` 里 panic 只会让任务以 `JoinError` 结束，结果照常结算
    /// （TS 的 `.catch(() => undefined)`）。
    fn stop_channel(&self, channel: Arc<dyn VmChannel>) {
        self.handle.spawn(async move {
            channel.stop().await;
        });
    }

    /// 结束一次执行：第一个终态事件获胜，之后的事件被忽略。
    ///
    /// TS: `execution.ts#Execution.finish`。
    fn finish(
        self: &Arc<Self>,
        mut error: Option<CodemodeError>,
        value: Option<Value>,
        writes: Option<CodemodeStoreWrites>,
        during: Option<CodemodeDuring>,
    ) {
        if self.finished.swap(true, Ordering::SeqCst) {
            return;
        }
        self.force_stop.store(true, Ordering::SeqCst);
        // 决胜之后立刻停掉两个监听任务：它们各自持有 `Arc<Execution>`，且不应再产生终态事件。
        if let Some(task) = self.timer.lock().expect("timer mutex").take() {
            task.abort();
        }
        if let Some(task) = self.abort_listener.lock().expect("abort mutex").take() {
            task.abort();
        }

        // 排空在途调用：记录在登记时已初始化为 `Cancelled`，这里只补 `duration_ms`；控制器在
        // 释放 `shared` 锁之后才 cancel。
        let now = Instant::now();
        let cancelled: Vec<_> = {
            let mut shared = self.shared.lock().expect("shared mutex");
            if let Some(error) = error.as_mut() {
                shared.describe_failure(error, now);
            }
            shared.queued.clear();
            let pending = std::mem::take(&mut shared.pending);
            pending
                .into_iter()
                .map(|(id, call)| {
                    let record = call.record.map(|index| {
                        let duration = now.saturating_duration_since(call.started_at);
                        let mut calls = self.calls.lock().expect("calls mutex");
                        let record = &mut calls[index];
                        record.duration_ms = duration.as_secs_f64() * 1000.0;
                        record.clone()
                    });
                    (id, call, record)
                })
                .collect()
        };
        for (id, call, record) in cancelled {
            call.controller.cancel();
            if call.running
                && let Some(record) = record
            {
                self.emit(|| CodemodeEvent::ToolCallFinish { id, call: record });
            }
        }
        // 执行已结束：丢弃尚未投递的回复；若 channel 已经装好，留到下面的任务里 `stop()`。
        let channel = {
            let mut state = self.channel.lock().expect("channel mutex");
            state.unsent.clear();
            state.channel.clone()
        };

        let output = self.output.lock().expect("output mutex").clone();
        let calls = self.calls.lock().expect("calls mutex").clone();
        let result = match error {
            Some(error) => CodemodeResult::failure(error, output, calls, during),
            None => {
                CodemodeResult::success(value, output, calls, writes.unwrap_or_default(), during)
            }
        };
        // 结算任务：先 `stop()` 再写结果（模块文档的生命周期第 3 步）。`close()` 会等每个执行
        // 的 result future，因此一个永不完成的 `stop()` 会拖住 `close()`——TS 的 Promise.all
        // 同样如此（tests/execution.rs 的 `close_aborts_every_execution_before_awaiting_any_of_them`）。
        let this = Arc::clone(self);
        let handle = self.handle.clone();
        handle.spawn(async move {
            if let Some(channel) = channel {
                // TS 的 `.catch(() => undefined)`：`stop()` 自己 panic 也不能让结果挂住。
                let _ = tokio::spawn(async move { channel.stop().await }).await;
            }
            // 接收端可能已全部丢弃（`close()` 之后没人 await 结果）；发送失败不影响状态。
            let _ = this.result_tx.send(Some(result));
        });
    }
}

impl Drop for Execution {
    // 与 `finish()` 相同的清理：确保还没被取走的 deadline / abort 监听任务不会在
    // `Execution` 回收之后继续存在。正常路径由 `finish()` 先取走句柄，这里是兜底。
    fn drop(&mut self) {
        if let Some(task) = self.timer.get_mut().expect("timer mutex").take() {
            task.abort();
        }
        if let Some(task) = self.abort_listener.get_mut().expect("abort mutex").take() {
            task.abort();
        }
    }
}

/// 把 [`Arc<Execution>`] 暴露成 launcher 的 [`VmEvents`]。
struct ExecutionEvents(Arc<Execution>);

impl VmEvents for ExecutionEvents {
    fn message(&self, message: Value) {
        self.0.receive(message);
    }

    fn failure(&self, error: CodemodeError) {
        self.0.finish(Some(error), None, None, None);
    }

    fn preparing_sandbox(&self) {
        if !self.0.is_finished() && !self.0.preparing.swap(true, Ordering::AcqRel) {
            self.0.emit(|| CodemodeEvent::PreparingSandbox);
        }
    }

    fn script_ready(&self) {
        self.0.script_ready();
    }

    fn wants_live_events(&self) -> bool {
        self.0.events.is_some()
    }

    fn host_event_loop(&self) -> Option<Arc<HostEventLoop>> {
        Some(Arc::clone(&self.0.host_event_loop))
    }

    fn force_stop(&self) -> Option<Arc<AtomicBool>> {
        Some(Arc::clone(&self.0.force_stop))
    }
}

#[cfg(test)]
mod tests;
