//! Inline 和 remote 服务端使用相同的 QuickJS 启动器。
//!
//! VM 在专用线程运行，启动和结果投递异步等待。每轮 VM 消息交付后才放开取消监听。
//! 脚本 deadline 可在计算期间触发。
//! QuickJS 的中断处理器和 promise job 批次共用确定性轮询预算；Wasmtime epoch
//! 只读取宿主停止标志。脚本使用独立的 Inline wasm 栈档。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::runtime::execution::{
    CodemodeSandboxBase, CodemodeToolCallLimits, HostEventLoop, StartError, VmChannel, VmEvents,
    VmLauncher,
};
use crate::runtime::protocol::{HostToWorkerMessage, VmStartData, WorkerToHostMessage};
use crate::runtime::vm::{StartVmOptions, VmSession, start_vm_with_ready};
use crate::types::{
    BoxFuture, CodemodeError, CodemodeErrorKind, CodemodeExecuteOptions, CodemodeResult,
    CodemodeRun, CodemodeRunOptions, CodemodeSandboxBaseOptions, CodemodeTool,
};
use crate::wasm::CodemodeWasmModule;

/// 一次执行可以用的中断轮询次数；超过即 `kind: "timeout"`。
///
/// 这是**次数**不是时间：实际墙钟取决于代码与机器（模块文档给出上游的实测区间）。
/// [`InlineCodemodeSandbox::new`] 在 `interrupt_budget: None` 时取它；
/// `CodemodeServeOptions::max_interrupt_budget` 为 `None` 时，`serve_codemode_remote` 用它作为
/// 服务端预算上限与请求缺省值（见 `runtime/remote.rs`）。`RemoteCodemodeSandbox` 自己的
/// `interrupt_budget` 保持 `None`，交给远端默认值。
///
/// TS: `inline.ts#DEFAULT_INTERRUPT_BUDGET`。
pub const DEFAULT_INTERRUPT_BUDGET: u32 = 100_000;

/// 约 1,000 层递归，且远早于 1 MB 宿主栈溢出就触发。
///
/// 它作为 `StartVmOptions::max_stack_size` 交给 `start_vm`，约束的是 QuickJS 自己的 JS 递归
/// 守卫；wasm 帧的预算由 [`inline_launcher`] 通过 `with_inline_stack()` 选择的 Engine 决定
/// （`runtime/vm.rs` 的 `INLINE_WASM_STACK_SIZE`，1_100_000 字节，约 1.1 MB）。两者独立标定：
/// JS 递归先撞可捕获的 `RangeError`，C 递归（解析器、`JSON.stringify`）先撞 wasm 预算并以
/// crash 结束。
///
/// TS: `inline.ts#INLINE_MAX_STACK_SIZE`。
pub const INLINE_MAX_STACK_SIZE: usize = 256 * 1024;

/// [`InlineCodemodeSandbox`] 的选项。
///
/// TS: `inline.ts#InlineCodemodeSandboxOptions`（`extends CodemodeSandboxBaseOptions`；
/// 基类字段在 [`base`](Self::base) 里，与 [`crate::types::CodemodeSandboxOptions`] 的布局一致）。
#[derive(Clone)]
pub struct InlineCodemodeSandboxOptions {
    /// 基类选项（工具、全局函数、默认 deadline、内存上限）。
    pub base: CodemodeSandboxBaseOptions,
    /// 编译好的 `quickjs-wasi/quickjs.wasm`（Rust 侧是同一次编译的 `wasmtime::Module`）。
    ///
    /// TS 允许 `Promise<CodemodeWasmModule>`；Rust 里模块必须先加载完（见模块文档的已知偏差）。
    pub wasm: CodemodeWasmModule,
    /// 一次执行在失败为 `kind: "timeout"` 之前可以用的中断轮询次数。
    ///
    /// 默认 [`DEFAULT_INTERRUPT_BUDGET`]。
    pub interrupt_budget: Option<u32>,
}

impl std::fmt::Debug for InlineCodemodeSandboxOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InlineCodemodeSandboxOptions")
            .field("base", &self.base)
            .field("wasm", &"<CodemodeWasmModule>")
            .field("interrupt_budget", &self.interrupt_budget)
            .finish()
    }
}

/// 执行是否已到终态（`done` 或 `crash`）。
///
/// `done` 包含成功与失败两种结果（`WorkerDoneOutcome` 的 `ok` 字段），两者都表示脚本已经
/// 结算；`started`/`output`/`call` 都不是终态。
fn is_terminal(message: &WorkerToHostMessage) -> bool {
    matches!(
        message,
        WorkerToHostMessage::Done(_) | WorkerToHostMessage::Crash { .. }
    )
}

/// 转发队列的一项。
enum ForwardItem {
    /// VM 在宿主线程上产生的一条消息。先攒着，等这一轮同步执行结束再批量交付
    /// （`queueMicrotask` 的语义：计算中途不跑宿主代码）。
    Message(WorkerToHostMessage),
    /// VM 让出了宿主（`startVm` 或 `deliver` 返回）。处理到这里时把这一轮的消息按序交给宿主，
    /// 然后放开宿主事件循环闸门——微任务先于定时器与 abort 事件。
    ///
    /// 值是这次占用闸门的令牌：并发的下一段执行可能已经重新占住闸门，只有令牌仍是最新时才
    /// 能放开（[`HostEventLoop::set_idle`]）。`None` 表示 `events.host_event_loop()` 没有
    /// 提供闸门（非 inline 的 `VmEvents`），此时无需放开。
    Yield(Option<u64>),
    /// `stop()` 已 dispose VM：转发任务丢弃排队项并退出。
    ///
    /// 退出即释放转发任务持有的 `events`。这一步必须显式做：`Execution` 反过来持有本 channel
    /// （channel 里有队列的发送端），而 `events` 又持有 `Execution`；只要转发任务还堵在
    /// `recv()` 上，这个环就永不释放（TS 里排队的微任务跑完后整个对象图不可达，V8 可以回收）。
    Shutdown,
}

/// `inlineLauncher(wasm, interruptBudget)`：在专用 VM 线程运行脚本。
///
/// `interrupt_budget` 是每次执行的轮询次数上限（不是毫秒）：QuickJS 的 interrupt handler 与
/// `drain()` 每 50 个 promise job 一次的轮询共用同一个计数，计数超过预算后下一次轮询中断脚本，
/// 执行以 `kind: "timeout"` 结束。`0` 表示第一次轮询就中断。
///
/// 返回的 launcher 可以多次调用：每次新建一个 VM 与一个转发任务。inline 栈档在首次需要时准备。
///
/// TS: `inline.ts#inlineLauncher`。
pub fn inline_launcher(wasm: CodemodeWasmModule, interrupt_budget: u32) -> VmLauncher {
    Arc::new(move |data: VmStartData, events: Arc<dyn VmEvents>| {
        let wasm = wasm.clone();
        Box::pin(async move {
            events.preparing_sandbox();
            let wasm = wasm
                .with_inline_stack()
                .await
                .map_err(|error| format!("Failed to load QuickJS: {error}"))?;
            let stopped = Arc::new(AtomicBool::new(false));
            let force_stop = events
                .force_stop()
                .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
            let settled = Arc::new(AtomicBool::new(false));
            let exhausted = Arc::new(AtomicBool::new(false));
            let polls = Arc::new(AtomicU64::new(0));
            // TS 的 VM 跑在调用线程上，宿主事件循环在计算期间不跑。Rust 的 VM 在自己的线程上，
            // 所以用 `execution.rs` 的闸门显式表达「宿主线程被占住」（spec §A.5.2）。
            let host_event_loop = events.host_event_loop();
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<ForwardItem>();

            // `shouldInterrupt`：两条取得控制权的路径（引擎的 interruptHandler 与 `drain()` 每
            // 50 个 job 一次）都调它，因此计数是共用的。
            let should_interrupt = {
                let stopped = Arc::clone(&stopped);
                let settled = Arc::clone(&settled);
                let exhausted = Arc::clone(&exhausted);
                let polls = Arc::clone(&polls);
                Arc::new(move || {
                    if stopped.load(Ordering::SeqCst)
                        || settled.load(Ordering::SeqCst)
                        || exhausted.load(Ordering::SeqCst)
                    {
                        return true;
                    }
                    // `++polls <= interruptBudget`：JS 的 number 不会溢出；Rust 用 u64 + 显式
                    // wrapping，避免 debug 构建在极端长跑时 panic。
                    let count = polls.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
                    if count <= u64::from(interrupt_budget) {
                        return false;
                    }
                    exhausted.store(true, Ordering::SeqCst);
                    true
                })
            };

            // `post`：VM 回调里**只**入队。宿主的处理在转发任务里，VM 回调返回之后才运行。
            let post = {
                let settled = Arc::clone(&settled);
                let force_stop = Arc::clone(&force_stop);
                let sender = sender.clone();
                Arc::new(move |message: WorkerToHostMessage| {
                    let terminal = is_terminal(&message);
                    // 只有第一条终态消息算数：中断一个已结算 VM 造成的 crash 是噪声。
                    if terminal && settled.load(Ordering::SeqCst) {
                        return;
                    }
                    if terminal {
                        settled.store(true, Ordering::SeqCst);
                        force_stop.store(true, Ordering::SeqCst);
                    }
                    let _ = sender.send(ForwardItem::Message(message));
                })
            };

            // 闸门保持本次执行的事件顺序，Tokio 在等待初始段时仍可调度其他任务。
            let token = host_event_loop.as_ref().map(|gate| gate.set_busy());
            let ready_events = Arc::clone(&events);
            let stream_calls = data.deterministic.is_none();
            tokio::spawn(forward_messages(
                receiver,
                events,
                Arc::clone(&stopped),
                exhausted,
                host_event_loop.clone(),
                interrupt_budget,
                stream_calls,
            ));
            let session = match start_vm_with_ready(
                StartVmOptions {
                    data,
                    wasm,
                    max_stack_size: Some(INLINE_MAX_STACK_SIZE),
                    interrupt_budget: Some(interrupt_budget),
                    post,
                    should_interrupt,
                    force_stop: Arc::clone(&force_stop),
                },
                Some(Arc::new(move || ready_events.script_ready())),
            )
            .await
            {
                Ok(session) => session,
                // TS：`await startVm({…})` 的拒绝直接冒泡，`Execution` 取 `errorMessage`.
                Err(error) => {
                    if let (Some(gate), Some(token)) = (&host_event_loop, token) {
                        gate.set_idle(token);
                    }
                    return Err(error.message().to_string());
                }
            };
            // 初始段结束：这一轮的消息已在队列里，转发任务处理到标记时会先交完它们再放开闸门。
            let _ = sender.send(ForwardItem::Yield(token));

            let (inbound, deliveries) = tokio::sync::mpsc::unbounded_channel();
            let task = tokio::spawn(deliver_results(
                session,
                deliveries,
                sender,
                host_event_loop,
                Arc::clone(&stopped),
            ));
            Ok(Arc::new(InlineChannel {
                stopped,
                force_stop,
                delivery: Mutex::new(Some((inbound, task))),
            }) as Arc<dyn VmChannel>)
        })
    })
}

/// 按 VM 让出边界交付消息，再释放本次执行的宿主闸门。
async fn forward_messages(
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<ForwardItem>,
    events: Arc<dyn VmEvents>,
    stopped: Arc<AtomicBool>,
    exhausted: Arc<AtomicBool>,
    host_event_loop: Option<Arc<HostEventLoop>>,
    interrupt_budget: u32,
    stream_calls: bool,
) {
    let live = events.wants_live_events();
    let mut batch: Vec<WorkerToHostMessage> = Vec::new();
    // 已经交付过终态消息（done/crash 或预算耗尽造成的 failure）：这次执行的
    // 结果已定，之后的消息都会被宿主丢弃，转发任务不再需要 `events`，就此退出。
    let mut finished = false;
    while let Some(item) = receiver.recv().await {
        match item {
            ForwardItem::Message(message)
                if !stopped.load(Ordering::SeqCst)
                    && ((live && matches!(message, WorkerToHostMessage::Output { .. }))
                        || (stream_calls
                            && matches!(message, WorkerToHostMessage::Call { .. }))) =>
            {
                events.message(
                    serde_json::to_value(message).expect("WorkerToHostMessage serializes"),
                );
            }
            ForwardItem::Message(message) => batch.push(message),
            ForwardItem::Yield(token) => {
                for message in batch.drain(..) {
                    // TS：`queueMicrotask(() => { if (stopped) return; … })`——
                    // 停下之后排队的微任务整条丢弃。
                    if stopped.load(Ordering::SeqCst) {
                        continue;
                    }
                    // 中断最终表现为 crash；报告真正的原因。
                    if exhausted.load(Ordering::SeqCst) && is_terminal(&message) {
                        events.failure(CodemodeError::new(
                            CodemodeErrorKind::Timeout,
                            format!(
                                "JavaScript CPU budget exhausted after {interrupt_budget} interrupt checks."
                            ),
                        ));
                        finished = true;
                        continue;
                    }
                    // `post` 只放行第一条终态消息，因此这里最多遇到一次。
                    if is_terminal(&message) {
                        finished = true;
                    }
                    events.message(
                        serde_json::to_value(&message).expect("WorkerToHostMessage serializes"),
                    );
                }
                // 这一轮的微任务交付完，宿主的定时器与 abort 事件才可以跑。
                if let (Some(gate), Some(token)) = (&host_event_loop, token) {
                    gate.set_idle(token);
                }
                if finished {
                    break;
                }
            }
            // `stop()`：执行已经结束（或宿主不再要结果），排队的消息按 `stopped`
            // 丢弃，然后退出并释放 `events`（见 `ForwardItem::Shutdown`）。
            ForwardItem::Shutdown => break,
        }
    }
}

async fn deliver_results(
    mut session: VmSession,
    mut inbound: tokio::sync::mpsc::UnboundedReceiver<HostToWorkerMessage>,
    outbound: tokio::sync::mpsc::UnboundedSender<ForwardItem>,
    host_event_loop: Option<Arc<HostEventLoop>>,
    stopped: Arc<AtomicBool>,
) {
    while let Some(message) = inbound.recv().await {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        let token = host_event_loop.as_ref().map(|gate| gate.set_busy());
        session.deliver_async(message).await;
        let _ = outbound.send(ForwardItem::Yield(token));
    }
    session.dispose_async().await;
    let _ = outbound.send(ForwardItem::Shutdown);
}

type InlineDelivery = (
    tokio::sync::mpsc::UnboundedSender<HostToWorkerMessage>,
    tokio::task::JoinHandle<()>,
);

struct InlineChannel {
    stopped: Arc<AtomicBool>,
    force_stop: Arc<AtomicBool>,
    delivery: Mutex<Option<InlineDelivery>>,
}

impl VmChannel for InlineChannel {
    fn post(&self, message: HostToWorkerMessage) {
        if let Some((sender, _)) = self
            .delivery
            .lock()
            .expect("inline delivery mutex")
            .as_ref()
        {
            let _ = sender.send(message);
        }
    }

    fn stop(&self) -> BoxFuture<'static, ()> {
        self.stopped.store(true, Ordering::SeqCst);
        self.force_stop.store(true, Ordering::SeqCst);
        let delivery = self.delivery.lock().expect("inline delivery mutex").take();
        Box::pin(async move {
            if let Some((sender, task)) = delivery {
                drop(sender);
                let _ = task.await;
            }
        })
    }
}

/// 在专用线程运行 QuickJS，按执行轮次异步交付消息的沙箱。
pub struct InlineCodemodeSandbox {
    base: Arc<CodemodeSandboxBase>,
}

impl InlineCodemodeSandbox {
    /// 构造：用 [`inline_launcher`] 起 VM。
    ///
    /// TS 的构造函数会因非法全局名抛错，因此 Rust 侧返回 `Result`。`interrupt_budget` 缺省取
    /// [`DEFAULT_INTERRUPT_BUDGET`]；构造本身不启动 VM，VM 在每次实际启动的
    /// `execute()`/`start()` 时创建（sandbox 已关闭或 signal 已预先取消时不创建）。
    pub fn new(options: InlineCodemodeSandboxOptions) -> Result<Self, StartError> {
        let launch = inline_launcher(
            options.wasm.clone(),
            options.interrupt_budget.unwrap_or(DEFAULT_INTERRUPT_BUDGET),
        );
        let base = CodemodeSandboxBase::new(options.base, launch)?;
        Ok(InlineCodemodeSandbox {
            base: Arc::new(base),
        })
    }

    /// 基类（工具表、`execute`/`start`/`close`）。
    pub fn base(&self) -> &Arc<CodemodeSandboxBase> {
        &self.base
    }

    /// 配置后续执行的并发和总调用上限。已启动的执行保留启动时的限额。
    #[must_use]
    pub fn with_tool_call_limits(self, limits: CodemodeToolCallLimits) -> Self {
        self.base.set_tool_call_limits(limits);
        self
    }

    /// TS: `CodemodeSandboxBase.execute`。
    ///
    /// 每次实际启动的 `execute()`/`start()` 新建一个 VM；sandbox 已关闭或 signal 已预先取消
    /// 时不会启动 VM（前者以 `SandboxClosed` 失败，后者直接以 `aborted` 结算）。脚本自身的
    /// 失败以 `CodemodeResult::Err` 返回。纯计算的脚本会在 VM 线程上跑到结束或预算耗尽；
    /// 期间宿主事件闸门保持占用，abort 事件被推迟（见模块文档）。
    pub fn execute(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
    ) -> BoxFuture<'static, Result<CodemodeResult, crate::runtime::execution::SandboxClosed>> {
        self.base.execute(code, options)
    }

    /// Execute with live sandbox, tool and console events.
    pub fn execute_with_events(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
        on_event: crate::runtime::execution::CodemodeEventHandler,
    ) -> BoxFuture<'static, Result<CodemodeResult, crate::runtime::execution::SandboxClosed>> {
        self.base.execute_with_events(code, options, on_event)
    }

    /// TS: `CodemodeSandboxBase.start`。
    ///
    /// 参数校验在启动 VM 之前完成（`started_at`、`seed`、工具/脚本名唯一、全局名），失败返回
    /// [`StartError`]；默认 deadline 是无穷，与 `execute()` 的 300000 ms 不同。
    pub fn start(
        &self,
        code: &str,
        options: CodemodeRunOptions,
    ) -> Result<CodemodeRun, StartError> {
        self.base.start(code, options)
    }

    /// TS: `CodemodeSandboxBase.close`。
    ///
    /// 取消在途执行（它们以 `kind: "aborted"` 结算）并拒绝之后的新执行；等在途结果结算后返回。
    /// 可以重复调用。`stop()` 里的 `dispose` 是同步的，因此 `close()` 可能等待 VM 线程处理完
    /// Stop。
    pub async fn close(&self) {
        self.base.close().await;
    }

    /// TS: `CodemodeSandboxBase.registerTool`。
    ///
    /// 重名返回 `Tool "<name>" is already registered`；只影响之后调用的 `execute()`（每次
    /// `execute()` 取工具表快照）。`start()` 使用自己声明的 `tools`，不读 sandbox 的工具表，
    /// 因此不受这里影响。
    pub fn register_tool(&self, tool: CodemodeTool) -> Result<(), String> {
        self.base.register_tool(tool)
    }

    /// TS: `CodemodeSandboxBase.unregisterTool`。
    ///
    /// 返回该工具此前是否存在；不影响已在途的执行。
    pub fn unregister_tool(&self, name: &str) -> bool {
        self.base.unregister_tool(name)
    }

    /// TS: `get tools()`：注册顺序的快照。
    pub fn tools(&self) -> Vec<CodemodeTool> {
        self.base.tools()
    }

    /// TS: `get globals()`：注册顺序的快照。
    pub fn globals(&self) -> Vec<CodemodeTool> {
        self.base.globals()
    }
}

impl std::fmt::Debug for InlineCodemodeSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InlineCodemodeSandbox")
    }
}
