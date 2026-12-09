//! Worker 沙箱的准入、启动、终止和退出记账。
//!
//! 先加载 wasm，再申请准入。配额在构造失败或 worker 退出时释放一次。执行结果只等停止
//! 请求发出，`on_worker_started` 收到的 future 等待 worker 真正退出。

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::oneshot;

use crate::runtime::execution::{
    CodemodeSandboxBase, CodemodeToolCallLimits, StartError, VmChannel, VmEvents, VmLauncher,
};
use crate::runtime::protocol::{HostToWorkerMessage, VmStartData};
use crate::types::{
    BoxFuture, CodemodeError, CodemodeErrorKind, CodemodeExecuteOptions, CodemodeResult,
    CodemodeRun, CodemodeRunOptions, CodemodeSandboxOptions, CodemodeTool, CodemodeWorkerHooks,
};

/// 启动 worker 后可投递/终止的句柄（TS 的 `Worker` 对象在本单元用到的那一面）。
///
/// # 与 TS 的对应
///
/// - `post` ↔ `worker.postMessage`；
/// - `terminate` ↔ `worker.terminate()`（请求终止；**可能不返回**，因此调用方不等它）；
/// - `unref` ↔ `worker.unref()`（`terminate()` 内部会 ref，所以随后必须 unref）。
pub trait WorkerHandle: Send + Sync {
    /// 宿主 → worker 的消息。
    ///
    /// 实现必须容忍终止之后仍被调用（`runtime/worker.rs` 的线程句柄会静默丢弃）。
    fn post(&self, message: HostToWorkerMessage);
    /// 请求终止。只请求，不等待。
    fn terminate(&self);
    /// 释放宿主对 worker 的引用（Rust 里是 detach，不 join）。
    fn unref(&self);
}

/// worker 向宿主报告的回调（TS 的 `worker.on("message" | "error" | "exit")`）。
///
/// 这些方法由 spawner 在 worker 侧调用：正常启动的 worker 路径在 worker 线程上调用；
/// 入口文件缺失时由 `MissingWorker::report` 在 Tokio 任务（能取到运行时时）或 `spawn` 的
/// 调用线程上报告，没有 worker 线程。实现必须满足 `Send + Sync`，且不能假设自己跑在 Tokio
/// 任务里。`exit` 应报告线程的真实结束——宿主靠它释放准入配额并 resolve
/// `on_worker_started` 的 `exited`。重复调用 `exit` 不会重复 release（`ReleaseOnce`），但会
/// 让 [`VmEvents::failure`] 再收到一次「Worker exited …」。
pub trait WorkerObserver: Send + Sync {
    /// The native VM has finished preparation and is about to execute the script.
    fn script_ready(&self) {}
    /// 一条 worker → 宿主消息（已过滤 Node `--watch` 的依赖报告）。
    fn message(&self, message: Value);
    /// worker 报告了一个错误。
    fn error(&self, error: CodemodeError);
    /// worker 退出，`code` 是退出码。
    fn exit(&self, code: i32);
}

/// 编译好的 wasm 模块在 spawner 接缝上的不透明句柄。
///
/// 默认 spawner 里它是 `CodemodeWasmModule`（feature `wasm` 时即 `Arc<wasmtime::Module>`）；
/// 测试里的假 spawner 可以忽略它。这样启动与生命周期逻辑在 feature `wasm` 关闭时也能被测试覆盖。
pub type WorkerWasm = Arc<dyn std::any::Any + Send + Sync>;

/// 启动一个 worker 的工厂。
///
/// TS 里这些步骤分散在 `workerLauncher` 中（`loadQuickJSWasm()` 与 `new Worker(...)`）；拆成
/// trait 是为了让测试替换掉真正起线程/编译 wasm 的部分，从而逐条断言记账行为。
///
/// 调用契约（由 `launch_worker` 依赖）：
/// - `options.wasm` 为 `Some` 时**不会**调用 `load_wasm`；
/// - 调用 `spawn` 之前，宿主已经取得准入配额；`spawn` 返回 `Err` 时由宿主调用 release
///   （重复调用会被 `ReleaseOnce` 吞掉，实现不需要自己调用）；
/// - `spawn` 返回 `Ok` 后，实现必须在 worker 真实退出时调用 `observer.exit` 恰好一次，
///   否则 `on_worker_started` 的 `exited` 永远不会 resolve、release 也不会发生。
pub trait WorkerSpawner: Send + Sync {
    /// Whether the worker reports the exact script start via its observer.
    fn reports_script_ready(&self) -> bool {
        false
    }

    /// 加载（并编译）QuickJS 模块。失败文本进入 `Failed to load QuickJS: ${message}`。
    ///
    /// TS: `options.wasm ?? loadQuickJSWasm()`。
    fn load_wasm(&self) -> BoxFuture<'static, Result<WorkerWasm, String>>;
    /// 构造 worker。失败文本进入 `Failed to start worker: ${message}`。
    ///
    /// `interrupt` 是宿主在终止前设为非零、VM 轮询的中断标志（TS: `SharedArrayBuffer(4)` +
    /// `Atomics`）；`observer` 是 worker 向宿主报告消息/错误/退出的回调。
    fn spawn(
        &self,
        worker_url: Option<&str>,
        start: VmStartData,
        wasm: WorkerWasm,
        interrupt: Arc<AtomicI32>,
        observer: Arc<dyn WorkerObserver>,
    ) -> Result<Arc<dyn WorkerHandle>, String>;
}

/// Node 24/26 的 `--watch` 会把依赖报告泄露到 worker 通道上（nodejs/node#65044）。
///
/// TS: `typeof message === "object" && message !== null && ("watch:import" in message || "watch:require" in message)`。
pub fn is_watch_notification(message: &Value) -> bool {
    // `typeof message === "object" && message !== null`：数组也通过，但只有对象能有这些键。
    let Value::Object(object) = message else {
        return false;
    };
    // `"watch:import" in message`：键存在即命中（`in` 沿原型链查找；JSON 对象没有原型链，
    // 继承来的键不可能叫这两个名字，因此 `contains_key` 与 TS 的 `in` 在这里等价）。
    object.contains_key("watch:import") || object.contains_key("watch:require")
}

/// 默认 worker 入口（编译进本 crate 的线程入口；`worker_url` 见模块文档）。
///
/// TS: `defaultWorkerUrl()`（`.ts` 源码跑 `./worker.ts`，发布版跑 `./worker.js`）。Rust 侧没有
/// 「从 URL 载入模块」的等价物，入口恒为 [`crate::runtime::worker::run_worker`]。本常量当前
/// 只作为公开标识与测试断言存在，不参与 spawn 路径。
pub const DEFAULT_WORKER_ENTRY: &str = "kiana-codemode/worker";

/// 为每次执行构造一个 worker。
pub fn worker_launcher(options: CodemodeSandboxOptions) -> VmLauncher {
    worker_launcher_with(options, default_spawner())
}

/// 支持注入 worker spawner 的启动器。
pub fn worker_launcher_with(
    options: CodemodeSandboxOptions,
    spawner: Arc<dyn WorkerSpawner>,
) -> VmLauncher {
    worker_launcher_with_hooks(options, spawner, CodemodeWorkerHooks::default())
}

fn worker_launcher_with_hooks(
    mut options: CodemodeSandboxOptions,
    spawner: Arc<dyn WorkerSpawner>,
    mut hooks: CodemodeWorkerHooks,
) -> VmLauncher {
    // 适配现有直接构造 options 的下游。新回调直接通过 Result 报告拒绝或失败。
    if hooks.acquire_worker.is_none()
        && let Some(acquire) = options.acquire_worker.take()
    {
        hooks.acquire_worker = Some(Arc::new(move || catch_legacy_worker_hook(|| acquire())));
    }
    if hooks.on_worker_started.is_none()
        && let Some(started) = options.on_worker_started.take()
    {
        hooks.on_worker_started = Some(Arc::new(move |exited| {
            catch_legacy_worker_hook(|| started(exited))
        }));
    }
    Arc::new(move |data, events| {
        let options = options.clone();
        let spawner = Arc::clone(&spawner);
        let hooks = hooks.clone();
        Box::pin(async move { launch_worker(options, spawner, hooks, data, events).await })
    })
}

/// 让 release 只发生一次（`worker.once("exit", release)` 或构造失败时的一次调用）。
///
/// 内部的 `Arc` 会在 `launch_worker` 与 [`HostObserver`] 之间共享：worker 的 `exit` 与构造
/// 失败这两条路径即使都尝试调用，`take()` 也只会让其中一次拿到回调。
#[derive(Clone, Default)]
struct ReleaseOnce {
    release: Arc<Mutex<Option<crate::types::CodemodeWorkerRelease>>>,
}

impl ReleaseOnce {
    fn new(release: Option<crate::types::CodemodeWorkerRelease>) -> Self {
        ReleaseOnce {
            release: Arc::new(Mutex::new(release)),
        }
    }

    /// 调用并拿走 release（`release` 回调不得抛错；抛错被吞掉，与 TS 的 `?.()` 一致地不传播）。
    fn call(&self) {
        let release = self.release.lock().expect("release mutex").take();
        if let Some(release) = release {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(release));
        }
    }
}

/// worker 事件 → 宿主 [`VmEvents`]，并负责 release-on-exit 与 `exited` 通知。
///
/// 事件映射：`message` 先过滤 Node `--watch` 报告再交给 [`VmEvents::message`]；`error` 直接
/// 转给 [`VmEvents::failure`]；`exit` 的顺序是「release → resolve `exited` → `failure`」，
/// 因此即使执行早已结算，release 与 `exited` 仍会按 worker 的真实退出发生。
struct HostObserver {
    events: Arc<dyn VmEvents>,
    release: ReleaseOnce,
    exited: Mutex<Option<oneshot::Sender<()>>>,
    /// worker 真正退出后置位。
    ///
    /// 本 crate 内没有其它读取点：已决结果的保护由 `execution.rs` 的 `finished` 标志负责，
    /// 本字段只记录状态。
    exited_flag: AtomicBool,
}

impl WorkerObserver for HostObserver {
    fn script_ready(&self) {
        self.events.script_ready();
    }

    fn message(&self, message: Value) {
        // Node `--watch` 的依赖报告（nodejs/node#65044）不交给宿主。
        if is_watch_notification(&message) {
            return;
        }
        self.events.message(message);
    }

    fn error(&self, error: CodemodeError) {
        self.events.failure(error);
    }

    fn exit(&self, code: i32) {
        self.release.call();
        if let Some(sender) = self.exited.lock().expect("exited mutex").take() {
            let _ = sender.send(());
        }
        self.exited_flag.store(true, Ordering::SeqCst);
        self.events.failure(CodemodeError::new(
            CodemodeErrorKind::Sandbox,
            format!("Worker exited with code {code} before the script settled"),
        ));
    }
}

/// 宿主对 worker 的 channel（TS: `{ post, stop }`）。
struct WorkerChannel {
    /// spawner 返回的底层句柄；`post`/`terminate`/`unref` 都转发给它。
    worker: Arc<dyn WorkerHandle>,
    /// 与 worker 共享的中断标志：VM 侧的 `should_interrupt` 在脚本运行时轮询它
    /// （`runtime/worker.rs` 的 `interrupted`）。
    interrupt: Arc<AtomicI32>,
    /// `stop()` 只调用一次 terminate/unref 的幂等开关（`Execution` 只调一次，这里是保险）。
    stopped: AtomicBool,
}

impl VmChannel for WorkerChannel {
    fn post(&self, message: HostToWorkerMessage) {
        self.worker.post(message);
    }

    fn stop(&self) -> BoxFuture<'static, ()> {
        // `stop()` 只会被 `Execution` 调一次；幂等只是保险（测试断言 terminate/unref 各一次）。
        if self.stopped.swap(true, Ordering::SeqCst) {
            return Box::pin(async {});
        }
        // 1. 设置中断标志：Bun 的 `terminate()` 停不住正在 wasm 里自旋的线程。
        self.interrupt.store(1, Ordering::SeqCst);
        // 2. 请求终止；不等待退出（`terminate()` 可能一直挂着）。
        self.worker.terminate();
        // 3. `terminate()` 内部会 ref，这里 unref 掉；不 join。
        self.worker.unref();
        Box::pin(async {})
    }
}

/// 加载 wasm，申请准入，构造 worker，再发送启动通知。
async fn launch_worker(
    options: CodemodeSandboxOptions,
    spawner: Arc<dyn WorkerSpawner>,
    hooks: CodemodeWorkerHooks,
    data: VmStartData,
    events: Arc<dyn VmEvents>,
) -> Result<Arc<dyn VmChannel>, String> {
    events.preparing_sandbox();
    let module = match options.wasm {
        Some(module) => Arc::new(module) as WorkerWasm,
        None => spawner
            .load_wasm()
            .await
            .map_err(|error| format!("Failed to load QuickJS: {error}"))?,
    };
    if events
        .force_stop()
        .is_some_and(|stop| stop.load(Ordering::SeqCst))
    {
        return Err("The script already settled".to_owned());
    }
    let release = ReleaseOnce::new(hooks.acquire_worker.map(|acquire| acquire()).transpose()?);

    let interrupt = Arc::new(AtomicI32::new(0));
    let (exited_tx, exited_rx) = oneshot::channel();
    if !spawner.reports_script_ready() {
        events.script_ready();
    }
    let observer: Arc<dyn WorkerObserver> = Arc::new(HostObserver {
        events,
        release: release.clone(),
        exited: Mutex::new(Some(exited_tx)),
        exited_flag: AtomicBool::new(false),
    });
    let worker = spawner
        .spawn(
            options.worker_url.as_deref(),
            data,
            module,
            Arc::clone(&interrupt),
            observer,
        )
        .map_err(|error| {
            release.call();
            format!("Failed to start worker: {error}")
        })?;
    let channel = Arc::new(WorkerChannel {
        worker,
        interrupt,
        stopped: AtomicBool::new(false),
    });

    if let Some(started) = hooks.on_worker_started {
        let exited = Box::pin(async move {
            let _ = exited_rx.await;
        });
        if let Err(error) = started(exited) {
            tokio::spawn(channel.stop());
            return Err(error);
        }
    }
    Ok(channel)
}

fn catch_legacy_worker_hook<T>(callback: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback)).map_err(|payload| {
        if let Some(text) = payload.downcast_ref::<&str>() {
            (*text).to_string()
        } else if let Some(text) = payload.downcast_ref::<String>() {
            text.clone()
        } else {
            "an unknown error".to_string()
        }
    })
}

// ---------------------------------------------------------------------------
// 默认 spawner：std::thread + worker 入口
// ---------------------------------------------------------------------------

/// 默认 spawner：每个 worker 一个 `std::thread`，线程入口是
/// [`crate::runtime::worker::run_worker`]。
///
/// `spawn` 先做 `worker_url` 的同步校验（非法形态直接 `Err`）；文件缺失时返回 `MissingWorker`
/// 句柄（异步 `error` + `exit`）；文件存在时仍启动编译进二进制的入口，不读取该文件的内容。
///
/// feature `wasm` 关闭时它也**存在**（测试仍可构造与注入），只是 `load_wasm` 立刻返回
/// [`crate::wasm::load_quickjs_wasm`] 的「后端已禁用」错误，thus 每次执行以
/// `Failed to load QuickJS: …` 的 sandbox 错误结束——与 TS 在加载失败时的可观察行为一致。
pub struct ThreadSpawner;

impl WorkerSpawner for ThreadSpawner {
    fn reports_script_ready(&self) -> bool {
        true
    }

    fn load_wasm(&self) -> BoxFuture<'static, Result<WorkerWasm, String>> {
        Box::pin(async move {
            match crate::wasm::load_quickjs_wasm(None).await {
                Ok(module) => Ok(Arc::new(module) as WorkerWasm),
                Err(error) => Err(error.to_string()),
            }
        })
    }

    fn spawn(
        &self,
        worker_url: Option<&str>,
        start: VmStartData,
        wasm: WorkerWasm,
        interrupt: Arc<AtomicI32>,
        observer: Arc<dyn WorkerObserver>,
    ) -> Result<Arc<dyn WorkerHandle>, String> {
        let path = check_worker_url(worker_url)?;
        if let Some(path) = path
            && !path.exists()
        {
            // Missing files are reported after launch, unlike invalid path syntax.
            let worker = Arc::new(MissingWorker {
                observer: Arc::clone(&observer),
                message: format!("Worker entry file not found at {:?}.", resolved_path(&path)),
                reported: AtomicBool::new(false),
            });
            let reported = Arc::clone(&worker);
            // 借用调用方的 Tokio 运行时投递；没有运行时就同步报告（测试路径）。
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn(async move { reported.report() });
                }
                Err(_) => worker.report(),
            }
            return Ok(worker);
        }
        crate::runtime::worker::spawn_worker_thread(start, wasm, interrupt, observer)
    }
}

/// 默认 spawner（见 [`ThreadSpawner`]）：[`CodemodeSandbox::new`] 不带注入时用它。
pub fn default_spawner() -> Arc<dyn WorkerSpawner> {
    Arc::new(ThreadSpawner)
}

/// Validate the worker entry's path syntax before launch. The spawner handles missing files.
/// An unset path selects the built-in worker.
fn check_worker_url(worker_url: Option<&str>) -> Result<Option<std::path::PathBuf>, String> {
    let Some(url) = worker_url else {
        return Ok(None);
    };
    if url.starts_with('/') {
        return Ok(Some(absolute(std::path::Path::new(url))));
    }
    // `RegExpPrototypeExec(/^\.\.?[\\/]/, filename)`。
    let bytes = url.as_bytes();
    let relative = match bytes.first() {
        Some(b'.') => match bytes.get(1) {
            Some(b'/') | Some(b'\\') => true,
            // `./` 与 `../`
            Some(b'.') => matches!(bytes.get(2), Some(b'/') | Some(b'\\')),
            _ => false,
        },
        _ => false,
    };
    if relative {
        return Ok(Some(absolute(std::path::Path::new(url))));
    }
    Err(format!(
        "CodemodeSandboxOptions::worker_url must be an absolute path starting with '/' or a relative path starting with './' or '../'. Received {url:?}."
    ))
}

/// Resolve relative paths against the current working directory when available.
fn absolute(path: &std::path::Path) -> std::path::PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path.to_path_buf(),
    }
}

/// Normalize the absolute path lexically for the error message.
fn resolved_path(path: &std::path::Path) -> std::path::PathBuf {
    let absolute = absolute(path);
    let mut out = std::path::PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 入口文件缺失时的句柄：安静地 post 失败、terminate/unref 都是 no-op。
///
/// `ThreadSpawner::spawn` 在存在性检查失败时返回它而不是 `Err`，因为 Node 的
/// `new Worker('./missing.js')` 是**先成功构造、再异步发 `error`/`exit`**（同步抛出的只有
/// 非法路径形态）。没有真实 VM，所以宿主后续的 `post` 只能丢弃；执行会在
/// [`MissingWorker::report`] 的失败事件里结算。
struct MissingWorker {
    observer: Arc<dyn WorkerObserver>,
    message: String,
    reported: std::sync::atomic::AtomicBool,
}

impl MissingWorker {
    /// 复刻 Node 的事件顺序：`error` 之后 `exit` 1（两者都在 worker 线程启动后异步发生）。
    ///
    /// Node 的 `error` 事件携带一个普通 `Error`（`name === "Error"`），`host.ts` 的
    /// `worker.on("error", …)` 因此报出 `{ kind: "sandbox", name: "Error", message }`；
    /// 冻结的 [`CodemodeError`] 有 `name` 字段，缺了它就与 TS 的结果 JSON 不同。
    fn report(&self) {
        if self.reported.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut error = CodemodeError::new(CodemodeErrorKind::Sandbox, self.message.clone());
        error.name = Some("Error".to_string());
        self.observer.error(error);
        self.observer.exit(1);
    }
}

impl WorkerHandle for MissingWorker {
    fn post(&self, _message: HostToWorkerMessage) {}
    fn terminate(&self) {}
    fn unref(&self) {}
}

// ---------------------------------------------------------------------------
// CodemodeSandbox
// ---------------------------------------------------------------------------

/// 在 worker 线程里的 QuickJS VM 中运行 JavaScript（独立的 wasm 实例）。
///
/// worker 让脚本执行离开宿主线程：QuickJS 同步运行，自旋脚本在宿主线程上会卡住事件循环。
/// 每次实际启动的 `execute()`/`start()` 新建一个 worker（sandbox 已关闭或 signal 已预先取消
/// 时不启动；见模块文档的生命周期）；worker 线程不 join，所以 `close()` 返回时线程可能仍在
/// 收尾。
///
/// TS: `host.ts#CodemodeSandbox extends CodemodeSandboxBase`。
pub struct CodemodeSandbox {
    base: Arc<CodemodeSandboxBase>,
}

impl CodemodeSandbox {
    /// 构造：用 [`worker_launcher`] 起 VM。
    ///
    /// TS: `new CodemodeSandbox(options = {})`。Rust 侧构造可能因非法全局名失败（TS 里是
    /// 构造函数抛错），因此返回 `Result`。构造本身不启动任何 worker；worker 在每次实际启动的
    /// `execute()`/`start()` 时创建（sandbox 已关闭或 signal 已预先取消时不创建）。
    pub fn new(options: CodemodeSandboxOptions) -> Result<Self, StartError> {
        Self::with_spawner(options, default_spawner())
    }

    /// 用注入的 spawner 构造（测试用；与 [`Self::new`] 走同一条启动逻辑）。
    pub fn with_spawner(
        options: CodemodeSandboxOptions,
        spawner: Arc<dyn WorkerSpawner>,
    ) -> Result<Self, StartError> {
        Self::with_spawner_and_worker_hooks(options, spawner, CodemodeWorkerHooks::default())
    }

    /// 构造沙箱。类型化回调优先于 `options` 中对应的旧版回调。
    pub fn with_worker_hooks(
        options: CodemodeSandboxOptions,
        hooks: CodemodeWorkerHooks,
    ) -> Result<Self, StartError> {
        Self::with_spawner_and_worker_hooks(options, default_spawner(), hooks)
    }

    /// 构造带自定义 spawner 和类型化回调的沙箱。
    pub fn with_spawner_and_worker_hooks(
        options: CodemodeSandboxOptions,
        spawner: Arc<dyn WorkerSpawner>,
        hooks: CodemodeWorkerHooks,
    ) -> Result<Self, StartError> {
        let base_options = options.base.clone();
        let launch = worker_launcher_with_hooks(options, spawner, hooks);
        let base = CodemodeSandboxBase::new(base_options, launch)?;
        Ok(CodemodeSandbox {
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
    /// 每次实际启动的 `execute()`/`start()` 新建一个 worker；sandbox 已关闭或 signal 已预先
    /// 取消时不会启动 worker（前者以 `SandboxClosed` 失败，后者直接以 `aborted` 结算）。
    /// 脚本自身的失败以 `CodemodeResult::Err` 返回，不通过 `Result` 传播。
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
    /// 参数校验在启动 worker 之前完成（`started_at`、`seed`、工具/脚本名唯一、全局名），失败
    /// 返回 [`StartError`]；默认 deadline 是无穷，与 `execute()` 的 300000 ms 不同。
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
    /// 可以重复调用（第二次没有在途执行可取消）。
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

impl std::fmt::Debug for CodemodeSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodemodeSandbox")
    }
}
