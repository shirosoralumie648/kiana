//! 提供各沙箱后端共用的执行入口、工具注册和关闭管理。
//! 在启动脚本前校验全局声明与确定性运行参数，并准备本次执行的配置。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_json::js_num::is_js_integer;
use serde_json::Value;

use crate::runtime::protocol::VmDeterministic;
use crate::types::{
    BoxFuture, CodemodeDeclaredGlobal, CodemodeDeclaredTool, CodemodeExecuteOptions,
    CodemodeResult, CodemodeRun, CodemodeRunOptions, CodemodeSandboxBaseOptions, CodemodeTool,
};

use super::{
    CodemodeEventHandler, CodemodeToolCallLimits, Control, Execution, ExecutionOptions, Executors,
    VmLauncher,
};

/// 默认总 deadline（毫秒）：300000。
///
/// [`CodemodeSandboxBase::new`] 在 `options.timeout_ms` 缺省时用它作为 sandbox 的默认值，
/// `execute()` 未另给 `timeout_ms` 时沿用该值；`start()` 的默认不是它，而是无 deadline
/// （`INFINITY`）。
///
/// TS: `execution.ts#DEFAULT_TIMEOUT_MS`。
pub const DEFAULT_TIMEOUT_MS: f64 = 300_000.0;

/// 单个全局名的标识符形态：`^[A-Za-z_$][A-Za-z0-9_$]*$`（JS 正则，ASCII 类）。
///
/// TS: `execution.ts#IDENTIFIER`。
fn is_identifier(part: &str) -> bool {
    let mut chars = part.chars();
    match chars.next() {
        None => false,
        Some(first) => {
            (first.is_ascii_alphabetic() || first == '_' || first == '$')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        }
    }
}

/// 脚本不得遮蔽的内建全局。
///
/// TS: `execution.ts#RESERVED_GLOBALS`。
const RESERVED_GLOBALS: [&str; 10] = [
    "tools",
    "ALL_TOOLS",
    "console",
    "text",
    "image",
    "exit",
    "globalThis",
    "store",
    "load",
    "sleep",
];

fn is_reserved_global(name: &str) -> bool {
    RESERVED_GLOBALS.contains(&name)
}

/// `store` 的序列化快照：`key -> JSON 文本`。
///
/// TS: `execution.ts#serializeStore`（`JSON.stringify(value)` 为 `undefined` 的条目跳过）。
/// Rust 的输入是 `serde_json::Value`，无法表示 JS 的 `undefined`/函数/`Symbol`，因此每个条目
/// 都能序列化、没有条目会被跳过（`NaN`/`Infinity` 同样不可表达）。
fn serialize_store(store: Option<&IndexMap<String, Value>>) -> IndexMap<String, String> {
    let mut serialized = IndexMap::new();
    if let Some(store) = store {
        for (key, value) in store {
            serialized.insert(key.clone(), kiana_json::js_object::stringify(value));
        }
    }
    serialized
}

/// 校验全局名：标识符或 `namespace.member`，不得遮蔽内建全局，也不得彼此冲突。
///
/// TS: `execution.ts#checkGlobals`。检查顺序：先逐项校验，再校验命名空间冲突。
///
/// 命名空间用 `IndexMap`（插入序）而不是 `HashSet`：TS 的 `Set` 按插入序迭代，第二个循环因此
/// 总是报**注册序里第一个**冲突的命名空间；`HashSet` 的迭代序随进程随机，同一个输入会在
/// `a`/`c` 之间摇摆。
fn check_globals(globals: &[CodemodeDeclaredGlobal]) -> Result<(), String> {
    let mut names: HashSet<String> = HashSet::new();
    let mut namespaces: IndexMap<String, ()> = IndexMap::new();
    for global in globals {
        let parts: Vec<&str> = global.name.split('.').collect();
        if parts.len() > 2
            || !parts.iter().all(|part| is_identifier(part))
            || is_reserved_global(parts[0])
        {
            return Err(format!("Invalid global name \"{}\"", global.name));
        }
        if names.contains(&global.name) {
            return Err(format!("Global \"{}\" is already registered", global.name));
        }
        if parts.len() == 2 {
            namespaces.insert(parts[0].to_string(), ());
        }
        names.insert(global.name.clone());
    }
    for name in namespaces.keys() {
        if names.contains(name) {
            return Err(format!(
                "Global \"{name}\" conflicts with the namespace \"{name}\""
            ));
        }
    }
    Ok(())
}

/// sandbox 已关闭（TS: `new Error("Sandbox is closed")`）。
///
/// 零大小错误类型，只用作 `execute*` 的 `Err` 变体；文本由 `Display` 固定给出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxClosed;

impl std::fmt::Display for SandboxClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sandbox is closed")
    }
}

impl std::error::Error for SandboxClosed {}

/// `start()` 的同步校验错误（TS 里是同步 `throw new Error(...)`）。
///
/// 公开字段 `.0` 是错误文本，`Display` 逐字输出它（与 TS 的 `Error.message` 相同）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartError(/** 错误文本。 */ pub String);

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StartError {}

impl StartError {
    fn new(message: impl Into<String>) -> Self {
        StartError(message.into())
    }
}

/// 工具表、默认值与在途执行；所有 sandbox 共享的行为。子类只通过 [`VmLauncher`] 选择 VM 在哪跑。
///
/// 脚本看到 `tools.<name>(args)`、`ALL_TOOLS`、输出辅助 `text`/`image`/`exit`，以及
/// `console.*`、`store`/`load`、`sleep` 与配置的全局函数。每次 `execute()` 都有自己的 VM，
/// sandbox 只持有工具表与默认值。
/// `close()` 取消在途执行。
///
/// 所有方法都只借用 `&self`：工具表与在途列表在 `std::sync::Mutex` 后面，因此实例可以放进
/// `Arc` 在多个任务间共享（`tests/execution.rs` 的
/// `close_never_leaves_a_concurrent_execution_running` 并发调用 `execute()` 与 `close()`）。
///
/// TS: `execution.ts#CodemodeSandboxBase`。
pub struct CodemodeSandboxBase {
    tools_by_name: Mutex<IndexMap<String, CodemodeTool>>,
    globals_by_name: Arc<Mutex<IndexMap<String, CodemodeTool>>>,
    timeout_ms: f64,
    memory_limit_bytes: Option<f64>,
    tool_call_limits: Mutex<CodemodeToolCallLimits>,
    launch: VmLauncher,
    running: Mutex<Vec<Arc<Execution>>>,
    closed: AtomicBool,
}

impl CodemodeSandboxBase {
    /// 构造：注册工具、校验全局名、存入全局函数。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.constructor`。固定顺序为：先注册 tools，
    /// 再 `checkGlobals`，最后填 globals——因此非法 global 让构造函数失败（Rust 里是 `Err`）。
    /// `timeout_ms` 缺省时取 [`DEFAULT_TIMEOUT_MS`]；失败时不产生 sandbox，也不启动任何 VM。
    pub fn new(
        options: CodemodeSandboxBaseOptions,
        launch: VmLauncher,
    ) -> Result<Self, StartError> {
        let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        let mut tools_by_name = IndexMap::new();
        for tool in options.tools.unwrap_or_default() {
            if tools_by_name.contains_key(&tool.name) {
                return Err(StartError::new(format!(
                    "Tool \"{}\" is already registered",
                    tool.name
                )));
            }
            tools_by_name.insert(tool.name.clone(), tool);
        }
        let globals = options.globals.unwrap_or_default();
        let declared: Vec<CodemodeDeclaredGlobal> = globals.iter().map(declared_global).collect();
        check_globals(&declared).map_err(StartError::new)?;
        let mut globals_by_name = IndexMap::new();
        for global in globals {
            globals_by_name.insert(global.name.clone(), global);
        }
        Ok(CodemodeSandboxBase {
            tools_by_name: Mutex::new(tools_by_name),
            globals_by_name: Arc::new(Mutex::new(globals_by_name)),
            timeout_ms,
            memory_limit_bytes: options.memory_limit_bytes,
            tool_call_limits: Mutex::new(CodemodeToolCallLimits::default()),
            launch,
            running: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
        })
    }

    /// 设置调用限额。`execute()` 和 `start()` 各自在开始时读取配置，运行中的执行保留原限额。
    pub fn set_tool_call_limits(&self, limits: CodemodeToolCallLimits) {
        *self
            .tool_call_limits
            .lock()
            .expect("tool call limits mutex") = limits;
    }

    /// 注册一个工具；重名 → `Tool "<name>" is already registered`。
    ///
    /// 只影响之后开始的 `execute()`：每次执行在调用 `execute()` 时克隆一份工具表快照。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.registerTool`。
    pub fn register_tool(&self, tool: CodemodeTool) -> Result<(), String> {
        let mut tools = self.tools_by_name.lock().expect("tools mutex");
        if tools.contains_key(&tool.name) {
            return Err(format!("Tool \"{}\" is already registered", tool.name));
        }
        tools.insert(tool.name.clone(), tool);
        Ok(())
    }

    /// 注销一个工具，返回它是否存在。
    ///
    /// 不影响已经在途的执行：它们持有自己的工具表快照。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.unregisterTool`。
    pub fn unregister_tool(&self, name: &str) -> bool {
        self.tools_by_name
            .lock()
            .expect("tools mutex")
            .shift_remove(name)
            .is_some()
    }

    /// TS 的 `get tools()`：注册顺序的快照。
    pub fn tools(&self) -> Vec<CodemodeTool> {
        self.tools_by_name
            .lock()
            .expect("tools mutex")
            .values()
            .cloned()
            .collect()
    }

    /// TS 的 `get globals()`：注册顺序的快照。
    pub fn globals(&self) -> Vec<CodemodeTool> {
        self.globals_by_name
            .lock()
            .expect("globals mutex")
            .values()
            .cloned()
            .collect()
    }

    /// `code` 是 async 函数体：`return` 与顶层 `await` 可用。
    /// A first-line `// @options: {"max_output_tokens": 2000}` caps displayed output
    /// using four UTF-16 code units per token.
    ///
    /// 脚本失败不会 reject（返回 `{ ok: false }`）；只有 sandbox 已关闭时以
    /// `Sandbox is closed` 失败。脚本可以用 `store(key, value)` 与 `load(key)` 访问
    /// `options.store`。
    ///
    /// 本次执行的工具表是调用时的快照：之后的 `register_tool`/`unregister_tool` 不影响它。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.execute`。
    pub fn execute(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
    ) -> BoxFuture<'static, Result<CodemodeResult, SandboxClosed>> {
        self.execute_with_abort_reason(code, options, None)
    }

    /// [`execute`](Self::execute) 的带 `signal.reason` 版本（docs/wiki/reference/ARCHITECTURE.md §4.2 的
    /// `CancellationToken` + 可选 reason）。
    ///
    /// TS 的 `Execution.onAbort` 用 `signal.reason instanceof Error ? reason.message :
    /// "Execution aborted"`；`reason` 只能由调用方在取消时提供（`CancellationToken` 不带
    /// 载荷），因此这里显式接收。`reason` 为 [`None`] 对应无参 `abort()`：Node/Bun
    /// 把 `reason` 设成 `message` 为 `This operation was aborted` 的 DOMException，且
    /// `DOMException instanceof Error === true`，所以结果是 `This operation was aborted`。
    /// TS 里 `abort("why")` 这类「reason 不是 `Error`」的生产者要传
    /// `Some("Execution aborted".to_string())` 才能逐字复现 spec §3.4 的那一行。
    ///
    /// 冻结的 [`execute`](Self::execute) 等价于 `reason = None`。
    pub fn execute_with_abort_reason(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
        reason: Option<String>,
    ) -> BoxFuture<'static, Result<CodemodeResult, SandboxClosed>> {
        self.execute_inner(code, options, reason, None)
    }

    /// Execute with live sandbox, tool and console events.
    pub fn execute_with_events(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
        on_event: CodemodeEventHandler,
    ) -> BoxFuture<'static, Result<CodemodeResult, SandboxClosed>> {
        self.execute_inner(code, options, None, Some(on_event))
    }

    fn execute_inner(
        &self,
        code: &str,
        options: CodemodeExecuteOptions,
        reason: Option<String>,
        on_event: Option<CodemodeEventHandler>,
    ) -> BoxFuture<'static, Result<CodemodeResult, SandboxClosed>> {
        if self.closed.load(Ordering::SeqCst) {
            return Box::pin(async { Err(SandboxClosed) });
        }
        let tools = Arc::new(self.tools_by_name.lock().expect("tools mutex").clone());
        let globals = Arc::clone(&self.globals_by_name);
        let execution_options = ExecutionOptions {
            code: code.to_string(),
            tools: tools.values().map(declared_tool).collect(),
            globals: self
                .globals_by_name
                .lock()
                .expect("globals mutex")
                .values()
                .map(declared_global)
                .collect(),
            executors: Executors { tools, globals },
            timeout_ms: options.timeout_ms.unwrap_or(self.timeout_ms),
            signal: options.signal,
            abort_reason: reason,
            memory_limit_bytes: self.memory_limit_bytes,
            tool_call_limits: *self
                .tool_call_limits
                .lock()
                .expect("tool call limits mutex"),
            store: serialize_store(options.store.as_ref()),
            deterministic: None,
            control: None,
            on_event,
            launch: Arc::clone(&self.launch),
        };
        let Some(execution) = self.start_tracked(execution_options) else {
            return Box::pin(async { Err(SandboxClosed) });
        };
        let result = execution.result_future();
        Box::pin(async move { Ok(result.await) })
    }

    /// 确定性 run：调用方回答脚本的每一次调用。
    ///
    /// 相同的脚本、起点、seed、工具、全局函数与 store，按相同 `seq` 顺序给出相同结果，就在任何
    /// 同指纹的 VM 上产生相同的调用、参数与输出；宿主因此可以在重启后重放。VM 跑在 UTC，
    /// 时钟读取 `started_at`，之后读正在处理的结果的 `now`，随机数来自 `seed`，且不存在
    /// `WeakRef` 与 `FinalizationRegistry`。
    ///
    /// sandbox 自己的工具与全局函数不参与：run 声明自己的，所有调用都交给 `options.on_call`。
    /// 脚本失败不会 reject；用 `options.signal` 取消。`timeout_ms` 的默认是**无 deadline**
    /// （`INFINITY`），不是 sandbox 的默认 300000（`execute()` 才用后者）。
    ///
    /// 参数校验在启动 VM 之前完成（`started_at` 有限且非负、`seed` 是 32 位无符号整数、工具原名
    /// 唯一、定制别名无冲突、全局名合法），失败返回 [`StartError`]，不会产生在途执行。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.start`。
    pub fn start(
        &self,
        code: &str,
        options: CodemodeRunOptions,
    ) -> Result<CodemodeRun, StartError> {
        self.start_with_abort_reason(code, options, None)
    }

    /// [`start`](Self::start) 的带 `signal.reason` 版本（见
    /// [`execute_with_abort_reason`](Self::execute_with_abort_reason)）。
    pub fn start_with_abort_reason(
        &self,
        code: &str,
        options: CodemodeRunOptions,
        reason: Option<String>,
    ) -> Result<CodemodeRun, StartError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(StartError::new("Sandbox is closed"));
        }
        if !options.started_at.is_finite() || options.started_at < 0.0 {
            return Err(StartError::new(
                "startedAt must be a non-negative number of milliseconds since the epoch",
            ));
        }
        if !is_js_integer(options.seed)
            || options.seed < 0.0
            || options.seed > 0xffff_ffffu32 as f64
        {
            return Err(StartError::new("seed must be a 32-bit unsigned integer"));
        }
        let tools = options.tools.unwrap_or_default();
        let mut names = HashSet::new();
        for tool in &tools {
            if !names.insert(tool.name.clone()) {
                return Err(StartError::new("Tool names must be unique"));
            }
        }
        let mut script_names = IndexMap::new();
        for tool in &tools {
            let script_name = tool.script_name();
            let custom = script_name != crate::identifier::to_codemode_identifier(&tool.name);
            if let Some(previous_custom) = script_names.insert(script_name, custom)
                && (custom || previous_custom)
            {
                return Err(StartError::new("Tool script names must be unique"));
            }
        }
        let globals = options.globals.unwrap_or_default();
        check_globals(&globals).map_err(StartError::new)?;
        if options.on_call.is_none() && !(tools.is_empty() && globals.is_empty()) {
            return Err(StartError::new(
                "CodemodeRunOptions::on_call is required when a deterministic run declares tools or globals.",
            ));
        }
        let execution_options = ExecutionOptions {
            code: code.to_string(),
            tools,
            globals,
            executors: Executors {
                tools: Arc::new(IndexMap::new()),
                globals: Arc::new(Mutex::new(IndexMap::new())),
            },
            timeout_ms: options.timeout_ms.unwrap_or(f64::INFINITY),
            signal: options.signal,
            abort_reason: reason,
            memory_limit_bytes: self.memory_limit_bytes,
            tool_call_limits: *self
                .tool_call_limits
                .lock()
                .expect("tool call limits mutex"),
            store: serialize_store(options.store.as_ref()),
            deterministic: Some(VmDeterministic {
                started_at: options.started_at,
                seed: options.seed,
            }),
            control: Some(Control {
                on_started: options.on_started,
                on_call: options.on_call,
                on_idle: options.on_idle,
            }),
            on_event: None,
            launch: Arc::clone(&self.launch),
        };
        let Some(execution) = self.start_tracked(execution_options) else {
            return Err(StartError::new("Sandbox is closed"));
        };
        let finished = Arc::clone(&execution.finished);
        let result = execution.result_future();
        let deliver_execution = Arc::clone(&execution);
        Ok(CodemodeRun::new(
            result,
            finished,
            Arc::new(move |seq, now, id, outcome| deliver_execution.deliver(seq, now, id, outcome)),
        ))
    }

    /// 取消在途执行（它们以 `kind: "aborted"` 结束），并拒绝新的执行。
    ///
    /// 在途执行的结果消息是 `Sandbox closed`；关闭后 `execute()` 以 `SandboxClosed` 失败、
    /// `start()` 返回 `StartError("Sandbox is closed")`。本方法等所有结果 future 结算后才返回，
    /// 因此某个 `channel.stop()` 不完成会拖住它。
    ///
    /// TS: `execution.ts#CodemodeSandboxBase.close`。
    pub async fn close(&self) {
        let running: Vec<Arc<Execution>> = {
            // 置位与排空在同一把锁里：并发的 `execute()`/`start()` 因此有明确的先后——要么
            // 先登记（随后被这里取消），要么在 [`Self::start_tracked`] 的检查里看到已关闭。
            // TS 单线程里 `closed = true` 与 `[...running]` 本来就不可分割。
            let mut list = self.running.lock().expect("running mutex");
            self.closed.store(true, Ordering::SeqCst);
            std::mem::take(&mut *list)
        };
        // TS: `Promise.all([...running].map(e => e.abort("Sandbox closed")))`——`.map` 是**先**
        // 为每个执行调用 `abort()`（同步 finish，含请求 channel 停止）**再** `Promise.all` 等待。
        // 因此某一个 `channel.stop()` 若永不完成，其余执行仍已全部取消；这里同样先全部 abort，
        // 再逐个 await 结果 future。
        let results: Vec<BoxFuture<'static, CodemodeResult>> = running
            .into_iter()
            .map(|execution| execution.abort("Sandbox closed"))
            .collect();
        for result in results {
            result.await;
        }
    }

    /// 在 `running` 锁内检查关闭状态、启动并登记执行；返回 [`None`] 表示 sandbox 已关闭。
    ///
    /// TS 的 `execute()`/`start()` 是单线程的：`closed` 检查、构造 `Execution` 与
    /// `running.add(execution)` 同步完成，中间没有窗口，所以任何先于 `close()` 开始的执行都
    /// 会留在 `running` 里并被取消。Rust 侧若把检查与登记分成两步，并发的 `close()` 可以在
    /// 两步之间排空列表：这个执行既不进列表、也不会被取消，`execute()` 照样跑完，脚本甚至能
    /// 在 `close()` 返回后继续调用工具。这里共用 `running` 锁把「检查 → 启动 → 登记」串行化，
    /// [`Self::close`] 的「置位 → 排空」也在同一把锁里，两者因此有明确的先后。
    ///
    /// TS 的 Set 持有执行本身，直到它的 Promise settle 时才在 `.finally` 里删除；Rust 这边没有
    /// 「settle 时回调」的等价点，因此在这里顺手清掉已结束的项：引用数仍以「在途执行数 + 1」
    /// 为界，而 `close()` 总能取消在途执行。
    fn start_tracked(&self, options: ExecutionOptions) -> Option<Arc<Execution>> {
        let mut list = self.running.lock().expect("running mutex");
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let execution = Execution::start(options);
        list.retain(|execution| !execution.is_finished());
        list.push(Arc::clone(&execution));
        Some(execution)
    }
}

/// `CodemodeTool` → `CodemodeDeclaredTool`（`execute()` 路径的 `tools` 快照）。
fn declared_tool(tool: &CodemodeTool) -> CodemodeDeclaredTool {
    CodemodeDeclaredTool {
        name: tool.name.clone(),
        js_name: None,
        description: tool.description.clone(),
    }
}

/// `CodemodeTool` → `CodemodeDeclaredGlobal`。
fn declared_global(tool: &CodemodeTool) -> CodemodeDeclaredGlobal {
    CodemodeDeclaredGlobal {
        name: tool.name.clone(),
        spread: tool.spread,
    }
}
