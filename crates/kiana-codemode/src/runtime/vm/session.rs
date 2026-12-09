//! 管理会话内的 Wasm 实例、QuickJS 句柄及确定性投递队列。
//! 依次完成实例化、prelude 与脚本启动，并处理结果投递及微任务。

mod rejections;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use wasmtime::{Linker, Store, TypedFunc};

use super::clock::{js_math_max, js_number_to_string, js_to_int32};
use super::errors::{
    Failure, HostFailure, crash_message, describe_exception, start_error, wasm_failure,
};
use super::exports::{Exports, require_handle};
use super::host::VmState;
use super::imports::{BRIDGE_NAME, install_imports};
use super::{
    DETERMINISTIC_INTRINSICS, DETERMINISTIC_VERSION, JOBS_PER_POLL, QUICKJS_WASI_VERSION,
    StartVmError, StartVmOptions,
};
use crate::runtime::diagnostics::{MEMORY_FAILURE, MICROTASK_FAILURE};
use crate::runtime::prelude_source::{PRELUDE_HASH, PRELUDE_SOURCE};
use crate::runtime::protocol::{HostResult, HostToWorkerMessage, WorkerToHostMessage};

/// 脚本源码的文件名：前缀与脚本共处第 1 行，报错行号与脚本原文一致。
const SCRIPT_FILENAME: &str = "codemode.js";

/// prelude 的文件名（prelude 的栈帧据此被过滤）。
const PRELUDE_FILENAME: &str = "codemode-prelude.js";

/// `JSON.stringify(value)`：走 JS 的数字格式与整数键序（ARCHITECTURE §4.3）。
///
/// tools / globals / store 三份数据都经它变成 prelude 的字符串实参。`to_value` 失败时退回
/// `null` 文本，而不是让启动段 panic。
fn js_stringify<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(value) => kiana_json::js_object::stringify(&value),
        Err(_) => "null".to_string(),
    }
}

// ---- 会话 ----

/// 一个绑定到某次脚本运行的 VM。
///
/// TS: `QuickJS` 实例 + `startVm` 闭包里的状态（`issued`、`nextSeq`、`current`、`early`）。
pub(super) struct Session {
    store: Store<VmState>,
    exports: Exports,
    /// `bridge` 宿主函数（prelude 闭包引用它，活得和 VM 一样长）。
    bridge: i32,
    /// prelude 返回的对象 `{ settle, run, stalled }`。
    api: i32,
    settle: i32,
    stalled: i32,
    describe_rejection: i32,
    /// `api`/`settle`/`stalled` 是否都已拿到。
    ///
    /// TS 里它们是 `let` 变量：`prelude` 求值失败时仍是 `undefined`，此后 `deliver` 调用
    /// `vm.callFunction(settle, api, …)` 会先读 `settle.ptr`，抛
    /// `TypeError: Cannot read properties of undefined (reading 'ptr')`。
    ready: bool,
    disposed: bool,
    /// 确定性模式（投递按 seq 排队，drain 后报 `idle`）。
    deterministic: bool,
    /// 下一个要应用的结果号（确定性模式）。
    next_seq: u64,
    /// 早到、还在等前序结果的消息（确定性模式）。
    early: BTreeMap<u64, HostResult>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("disposed", &self.disposed)
            .field("deterministic", &self.deterministic)
            .field("next_seq", &self.next_seq)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// `QuickJS.create({…})`：实例化、初始化、应用限制，然后 `clock.creating = false`。
    pub(super) fn create(
        options: &StartVmOptions,
        max_stack_size: usize,
    ) -> Result<Self, StartVmError> {
        // 实例必须在模块自己的 Engine 上创建（`max_wasm_stack` 随句柄的栈档走，见
        // `crate::wasm::CodemodeWasmModule`）。
        let engine = options.wasm.engine();
        let module = options.wasm.module();
        let mut store = Store::new(engine, VmState::new(options));
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(1);
        let force_stop = Arc::clone(&options.force_stop);
        store.epoch_deadline_callback(move |_| {
            if force_stop.load(Ordering::Relaxed) {
                return Err(wasmtime::Error::msg("codemode execution interrupted"));
            }
            Ok(wasmtime::UpdateDeadline::Continue(1))
        });
        let mut linker: Linker<VmState> = Linker::new(engine);
        install_imports(&mut linker)?;
        // 阶段 1：实例化。12 个导入必须先全部注册，否则 instantiate 直接失败（错误经
        // `start_error` 压成一行文本）。
        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(start_error)?;
        // 阶段 2：模块启动导出。顺序固定为 `_initialize` → `qjs_init*`；本文件没有绕过
        // `_initialize` 的路径。
        let initialize: TypedFunc<(), ()> = instance
            .get_typed_func(&mut store, "_initialize")
            .map_err(start_error)?;
        initialize.call(&mut store, ()).map_err(start_error)?;
        let deterministic = options.data.deterministic.is_some();
        // 阶段 3：QuickJS 引擎初始化。确定性模式走带 intrinsics 掩码的 `qjs_init2`，
        // 其余走无参 `qjs_init`；返回非 0 是引擎自己的初始化失败（消息由下面统一给出）。
        let init_result = if deterministic {
            let init2: TypedFunc<i32, i32> = instance
                .get_typed_func(&mut store, "qjs_init2")
                .map_err(start_error)?;
            init2.call(&mut store, DETERMINISTIC_INTRINSICS as i32)
        } else {
            let init: TypedFunc<(), i32> = instance
                .get_typed_func(&mut store, "qjs_init")
                .map_err(start_error)?;
            init.call(&mut store, ())
        }
        .map_err(start_error)?;
        if init_result != 0 {
            return Err(StartVmError::new("Failed to initialize QuickJS runtime"));
        }
        // 阶段 4：读导出表，并把其中一小撮可克隆句柄挂到 `VmState::host`。之后的运行期
        // 回调（bridge、WASI 字符串/值转换）全部从这里取导出。
        let exports = Exports::load(&mut store, &instance)?;
        store.data_mut().memory = Some(exports.memory);
        store.data_mut().host = Some(Arc::new(exports.host_api()));
        // npm 的 `vm.undefined` 是缓存单例：`host_call` 每次 dup 它，绝不 free 它。
        let undefined = exports
            .qjs_get_undefined
            .call(&mut store, ())
            .map_err(start_error)?;
        if undefined == 0 {
            return Err(StartVmError::new(
                "qjs_get_undefined returned a null handle",
            ));
        }
        store.data_mut().undefined = undefined;
        // `applyLimits`：内存上限、栈上限、interrupt handler。
        //
        // 必须在任何脚本代码之前生效：prelude 与用户脚本都在返回之后才求值。
        if let Some(limit) = options.data.memory_limit_bytes {
            exports
                .qjs_set_memory_limit
                .call(&mut store, js_to_int32(limit))
                .map_err(start_error)?;
        }
        exports
            .qjs_set_max_stack_size
            .call(&mut store, js_to_int32(max_stack_size as f64))
            .map_err(start_error)?;
        exports
            .qjs_set_interrupt_handler
            .call(&mut store, 1)
            .map_err(start_error)?;
        exports
            .qjs_set_promise_rejection_handler
            .call(&mut store, 1)
            .map_err(start_error)?;
        // 上下文创建结束。在此之前时钟读的是由种子派生的值（QuickJS 用第一次时钟读播种
        // `Math.random()`），此后才是虚拟时间；两者不能对调。
        if let Some(clock) = store.data_mut().clock.as_mut() {
            clock.creating = false;
        }
        Ok(Session {
            store,
            exports,
            bridge: 0,
            api: 0,
            settle: 0,
            stalled: 0,
            describe_rejection: 0,
            ready: false,
            disposed: false,
            deterministic,
            next_seq: 1,
            early: BTreeMap::new(),
        })
    }

    /// `startVm` 的 try 块：bridge、prelude、指纹、脚本、`run`、drain、`idle`。
    ///
    /// 返回 `Err(None)` 表示失败已作为 `done` 报过（脚本编译失败）；`Err(Some(..))` 要由
    /// 调用方报 `crash`。
    pub(super) fn preamble(
        &mut self,
        options: &StartVmOptions,
        max_stack_size: usize,
        on_ready: Option<&(dyn Fn() + Send + Sync)>,
    ) -> Result<(), Option<Failure>> {
        // 阶段 1：注册 `bridge`。它是 prelude 与宿主之间唯一的通道；prelude 闭包会持有它，
        // 所以这个句柄活得和 VM 一样长，之后不再释放。
        self.bridge = self.make_bridge().map_err(Some)?;
        // 阶段 2：求值并调用 prelude，得到它的返回值 `{ settle, run, stalled }`。
        let api = self.eval_prelude(&options.data).map_err(Some)?;
        self.api = api;
        // 阶段 3：取三个函数句柄。属性读取失败属于宿主侧的 wasm 错误（不是 guest 异常），
        // 由调用方转成 `crash`。
        let settle = self
            .exports
            .get_prop(&mut self.store, api, "settle")
            .map_err(Some)?;
        self.settle = settle;
        let run = self
            .exports
            .get_prop(&mut self.store, api, "run")
            .map_err(Some)?;
        let stalled = self
            .exports
            .get_prop(&mut self.store, api, "stalled")
            .map_err(Some)?;
        self.stalled = stalled;
        self.describe_rejection = self
            .exports
            .get_prop(&mut self.store, api, "describeRejection")
            .map_err(Some)?;
        // `settle`/`stalled` 都拿到了才算「startVm 的 try 块成功走到这里」；之后 `deliver`
        // 才能像 TS 一样 `vm.callFunction(settle, api, …)`（否则是 `settle.ptr` 的
        // TypeError，见 `apply`）。
        self.ready = true;
        // 阶段 4：确定性模式在脚本运行前报指纹，宿主从这里开始就能核对重放。
        if self.deterministic {
            let fingerprint = self.fingerprint(options, max_stack_size);
            self.post(WorkerToHostMessage::Started { fingerprint });
        }
        // 阶段 5：求值用户脚本（包成箭头函数）。
        //
        // guest 抛出的异常就是脚本错误 → 一条失败的 `done`；只有宿主侧失败（wasm_malloc、
        // trap）才交给调用方报 `crash`。这条区分沿用 TS：编译/求值错误不算 VM 崩溃。
        // 前缀与脚本共处第 1 行：报错行号与脚本原文一致。
        if let Some(on_ready) = on_ready {
            on_ready();
        }
        let function = match self.compile_script(&options.data.code) {
            Ok(function) => function,
            Err(Failure::Js(error)) => {
                self.post(WorkerToHostMessage::done_error(
                    describe_exception(&error),
                    None,
                ));
                return Err(None);
            }
            Err(failure) => return Err(Some(failure)),
        };
        // 阶段 6：`run(api, function)` 启动脚本，跑到它第一次 await 或结束；返回值只是
        // 一个句柄，没有任何语义，读出来释放即可。
        let run_result = self.exports.call(&mut self.store, run, api, &[function]);
        self.exports.free(&mut self.store, function);
        match run_result {
            Ok(value) => self.exports.free(&mut self.store, value),
            Err(_) if self.store.data().exit_requested => {}
            Err(failure) => return Err(Some(failure)),
        }
        // 阶段 7：跑空 promise 队列，然后报首次的 `idle`（此时还没有任何结果被应用，
        // 所以 seq 是 0）。
        self.drain().map_err(Some)?;
        if self.deterministic {
            let issued = self.store.data().issued;
            self.post(WorkerToHostMessage::Idle { seq: 0, issued });
        }
        Ok(())
    }

    /// Parse scripts without top-level `await` as synchronous functions so the prelude can
    /// see their raw return, before an async function automatically adopts returned promises.
    fn compile_script(&mut self, code: &str) -> Result<i32, Failure> {
        // Keep the original first-line column offset when removing the `async` prefix.
        let synchronous = format!("(      (tools, console) => {{{code}\n}})");
        let asynchronous = || format!("(async (tools, console) => {{{code}\n}})");
        match self
            .exports
            .validate_syntax(&mut self.store, &synchronous, SCRIPT_FILENAME)
        {
            Ok(()) => {
                // `await` is a legal identifier in a synchronous function. Check the original
                // syntax when it might be present, including an escaped identifier spelling.
                if code.contains('\\') || code.contains("await") {
                    self.exports.validate_syntax(
                        &mut self.store,
                        &asynchronous(),
                        SCRIPT_FILENAME,
                    )?;
                }
                self.exports
                    .eval(&mut self.store, &synchronous, SCRIPT_FILENAME)
            }
            Err(Failure::Js(_)) => {
                // Scripts that require async syntax use QuickJS's native Promise adoption.
                // The engine delivers the settled value; the original return is unavailable.
                self.exports
                    .eval(&mut self.store, &asynchronous(), SCRIPT_FILENAME)
            }
            Err(failure) => Err(failure),
        }
    }

    /// `vm.newFunction("bridge", …)`。
    fn make_bridge(&mut self) -> Result<i32, Failure> {
        let name = BRIDGE_NAME;
        let name_ptr = self.exports.write_c_string(&mut self.store, name)?;
        let result = self
            .exports
            .qjs_new_host_function
            .call(&mut self.store, (name_ptr, name.len() as i32, 0));
        let _ = self.exports.wasm_free.call(&mut self.store, name_ptr);
        require_handle(result.map_err(wasm_failure)?, "qjs_new_host_function")
    }

    /// 求值 prelude 并调用它，返回 `{ settle, run, stalled }` 对象。
    ///
    /// 调用形状是 `prelude(bridge, toolsJson, globalsJson, storeJson, optionsJson)`：数据参数都是
    /// JSON **文本**（prelude 自己 `JSON.parse`），`bridge` 是宿主函数句柄，`this` 用
    /// `undefined` 单例。函数句柄与数据实参都由这里释放；`bridge` 交给 prelude 持有。
    fn eval_prelude(
        &mut self,
        data: &crate::runtime::protocol::VmStartData,
    ) -> Result<i32, Failure> {
        let function = self
            .exports
            .eval(&mut self.store, PRELUDE_SOURCE, PRELUDE_FILENAME)
            .map_err(|failure| failure.during_prelude(data.memory_limit_bytes))?;
        let mut args = [self.bridge, 0, 0, 0, 0];
        let result = (|| {
            args[1] = self
                .exports
                .new_string(&mut self.store, &js_stringify(&data.tools))?;
            args[2] = self
                .exports
                .new_string(&mut self.store, &js_stringify(&data.globals))?;
            args[3] = self
                .exports
                .new_string(&mut self.store, &js_stringify(&data.store))?;
            let options = (
                self.deterministic,
                crate::source::source_header_options(&data.code)
                    .and_then(|options| options.max_output_tokens),
            );
            args[4] = self
                .exports
                .new_string(&mut self.store, &js_stringify(&options))?;
            let undefined = self.store.data().undefined;
            self.exports
                .call(&mut self.store, function, undefined, &args)
        })();
        self.exports.free(&mut self.store, function);
        for &handle in &args[1..] {
            self.exports.free(&mut self.store, handle);
        }
        result
    }

    /// 确定性指纹（`started` 载荷）。
    ///
    /// 文本形状是重放契约的一部分：`tests/vm.rs` 用逐字字符串断言它（包括 `heap none` /
    /// `budget none` 这两个字面量）。`qjs_get_quickjs_version` 失败（返回 0）时退回编译期
    /// 常量 `QUICKJS_VERSION`，不让它变成启动失败。
    fn fingerprint(&mut self, options: &StartVmOptions, max_stack_size: usize) -> String {
        let version_ptr = self
            .exports
            .qjs_get_quickjs_version
            .call(&mut self.store, ())
            .unwrap_or(0);
        let quickjs = if version_ptr == 0 {
            super::QUICKJS_VERSION.to_string()
        } else {
            self.exports.read_c_string(&mut self.store, version_ptr)
        };
        let heap = match options.data.memory_limit_bytes {
            Some(bytes) => js_number_to_string(bytes),
            None => "none".to_string(),
        };
        let budget = match options.interrupt_budget {
            Some(budget) => budget.to_string(),
            None => "none".to_string(),
        };
        format!(
            "quickjs-wasi {QUICKJS_WASI_VERSION}, quickjs {quickjs}, prelude {PRELUDE_HASH}, deterministic {DETERMINISTIC_VERSION}, stack {max_stack_size}, heap {heap}, budget {budget}"
        )
    }

    /// 把一条消息交给宿主（`StartVmOptions::post` 的转发）。
    ///
    /// 在 VM 线程上同步调用：回调返回之前 VM 不会继续执行。调用方必须遵守
    /// `StartVmOptions::post` 的「不得重入」契约。
    pub(super) fn post(&self, message: WorkerToHostMessage) {
        let post = Arc::clone(&self.store.data().post);
        post(message);
    }

    /// 跑排队中的 promise job，然后调用 `stalled()` 检测永远等不到的等待。
    ///
    /// TS: `drain`。`executePendingJobs()` 会一口气跑空队列、没有中断的机会，所以逐个
    /// job 走内部导出，并每 [`JOBS_PER_POLL`] 个 job 轮询一次 `should_interrupt`。
    fn drain(&mut self) -> Result<(), Failure> {
        let result = self.drain_pending_jobs();
        // An immediate terminal interrupts user code, but warning formatting still needs the VM.
        self.store.data_mut().exit_requested = false;
        self.post_rejection_warnings();
        if let Some(done) = self.store.data_mut().deferred_done.take()
            && result.is_ok()
        {
            self.post(done);
        }
        result
    }

    fn drain_pending_jobs(&mut self) -> Result<(), Failure> {
        let mut jobs: u32 = 0;
        while !self.store.data().exit_requested {
            let pending = self
                .exports
                .qjs_is_job_pending
                .call(&mut self.store, ())
                .map_err(wasm_failure)?;
            if pending == 0 {
                break;
            }
            // QuickJS leaves the exception pending when executing a job fails.
            let result = self
                .exports
                .qjs_execute_pending_job
                .call(&mut self.store, ());
            if self.store.data().exit_requested {
                break;
            }
            let result = result.map_err(wasm_failure)?;
            if result < 0 {
                let error = self.exports.take_exception(&mut self.store)?;
                return Err(Failure::Host(HostFailure::new(format!(
                    "{MICROTASK_FAILURE}: {}: {}",
                    error.name, error.message,
                ))));
            }
            jobs += 1;
            if jobs.is_multiple_of(JOBS_PER_POLL) {
                let should_interrupt = Arc::clone(&self.store.data().should_interrupt);
                if should_interrupt() {
                    return Err(Failure::Host(HostFailure::new("Execution interrupted")));
                }
            }
        }
        if self.store.data().exit_requested {
            return Ok(());
        }
        // 队列空了不代表脚本健康：还要问一次 prelude 的 `stalled()`，让「等待一个永远
        // 不会来的结果」的脚本在那里失败；返回值是一个句柄，释放即可。
        let stalled = self.stalled;
        let api = self.api;
        let value = self.exports.call(&mut self.store, stalled, api, &[])?;
        self.exports.free(&mut self.store, value);
        Ok(())
    }

    /// `apply(message)`：把一条结果交给 prelude 的 `settle`，然后 drain。
    ///
    /// 调用形状是 `settle.call(api, id, ok, payload, properties)`：`payload` 是结果的
    /// JSON 文本（失败时是错误消息），`properties` 是失败时 `Error` 要带的自有属性
    /// （见 `HostResult` 的字段文档）。两个可选值缺失时以 `undefined` 传入。
    fn apply(&mut self, message: &HostResult) -> Result<(), Failure> {
        if !self.ready {
            return Err(Failure::Host(HostFailure {
                name: "TypeError",
                message: "The JavaScript sandbox did not finish initializing before receiving a host result.".to_string(),
            }));
        }
        let state = self.store.data_mut();
        state.active_result = state.pending_calls.remove(&message.id);
        let undefined = self.store.data().undefined;
        let mut args = [0, 0, undefined, undefined];
        let result = (|| {
            let id = self
                .exports
                .qjs_new_number
                .call(&mut self.store, message.id as f64);
            args[0] = require_handle(id.map_err(wasm_failure)?, "qjs_new_number")?;
            let flag = if message.ok {
                &self.exports.qjs_get_true
            } else {
                &self.exports.qjs_get_false
            };
            let ok = flag.call(&mut self.store, ()).map_err(wasm_failure)?;
            args[1] = require_handle(ok, "qjs_get_bool constant")?;
            for (arg, text) in args[2..]
                .iter_mut()
                .zip([&message.payload, &message.properties])
            {
                if let Some(text) = text {
                    *arg = self.exports.new_string(&mut self.store, text)?;
                }
            }
            self.exports
                .call(&mut self.store, self.settle, self.api, &args)
        })();
        for handle in args.into_iter().filter(|&handle| handle != undefined) {
            self.exports.free(&mut self.store, handle);
        }
        let value = result?;
        self.exports.free(&mut self.store, value);
        self.drain()
    }

    /// `session.deliver(message)`：宿主回答一个调用。
    ///
    /// TS: `deliver`。非确定性直接 `apply`；确定性按 `seq` 排队、只按序应用，每应用一条就
    /// 报一次 `idle`。任何失败（包括坏 `seq`）都转成 `crash`，不返回错误。
    pub(super) fn deliver(&mut self, message: HostToWorkerMessage) {
        if self.disposed {
            return;
        }
        let HostToWorkerMessage::Result(result) = message;
        let outcome = self.deliver_result(result);
        if let Err(failure) = outcome {
            let mut message = crash_message(&failure);
            if (message.contains(MEMORY_FAILURE) || message.contains(MICROTASK_FAILURE))
                && let Some(site) = &self.store.data().active_result
            {
                use std::fmt::Write as _;
                let _ = write!(message, " While processing the result from {site}.");
            }
            self.post(WorkerToHostMessage::Crash { message });
        }
    }

    /// `deliver` 的实现：非确定性直接 `apply`；确定性按 `seq` 排队、只按序应用。
    ///
    /// 返回 `Err` 由调用方（`Session::deliver`）转成 `crash` 消息。坏 `seq` 的文本在这里
    /// 生成，因为只有这里知道「期望的下一个号」。
    fn deliver_result(&mut self, message: HostResult) -> Result<(), Failure> {
        if !self.deterministic {
            return self.apply(&message);
        }
        // 确定性模式的两条不变量：
        // 1. `seq` 必须 ≥ `next_seq` 且同一号只能出现一次；回退、重复、缺失都是宿主侧的
        //    协议错误 → crash（文案与 TS 相同）。
        // 2. 早到的结果先存进 `early`，只按 `next_seq` 连续应用；每应用一条报一次
        //    `idle{seq, issued}`，宿主据此确认重放进度。
        let seq = message.seq;
        let valid = match seq {
            Some(seq) => seq >= self.next_seq && !self.early.contains_key(&seq),
            None => false,
        };
        if !valid {
            let seq_text = match seq {
                Some(seq) => js_number_to_string(seq as f64),
                None => "undefined".to_string(),
            };
            let id_text = js_number_to_string(message.id as f64);
            return Err(Failure::Host(HostFailure::new(format!(
                "Result {id_text} has sequence number {seq_text}, expected {} or later, once",
                self.next_seq
            ))));
        }
        self.early.insert(seq.unwrap_or(0), message);
        while let Some(next) = self.early.remove(&self.next_seq) {
            // 绝不倒退：恢复的宿主的时钟可能落后于启动这次运行的时钟。
            // 用 JS 的 `Math.max`（NaN 传染），不是 `f64::max`（会吞掉 NaN）。
            if let Some(now) = next.now.filter(|now| now.is_finite())
                && let Some(clock) = self.store.data_mut().clock.as_mut()
            {
                clock.now = js_math_max(clock.now, now);
            }
            let seq = self.next_seq;
            self.store.data_mut().current = seq;
            self.apply(&next)?;
            let issued = self.store.data().issued;
            self.post(WorkerToHostMessage::Idle { seq, issued });
            self.next_seq += 1;
        }
        Ok(())
    }

    /// `session.dispose()`：只执行一次；之后的 `deliver` 静默忽略。
    ///
    /// 真正的释放由 [`super::VmSession::dispose`] 丢弃整个会话完成（清空对 wasm 实例的引用）。
    pub(super) fn dispose(&mut self) {
        self.disposed = true;
    }
}
