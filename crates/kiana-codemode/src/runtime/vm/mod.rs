//! runtime/vm.ts：驱动一个 QuickJS VM 跑完一个脚本，与把它接到宿主的传输方式无关。
//!
//! TS 源：`packages/codemode/src/runtime/vm.ts`（341 行）。
//!
//! worker 线程、调用线程内的 launcher、远端服务器都通过这一份实现跑 VM，prelude 与宿主之间的
//! 桥因此只有一份。
//!
//! # 与调用方的契约（当前稳定契约，改动需同步调用方与测试）
//!
//! - [`StartVmOptions::post`] 在 VM 回调内**同步**收到发往宿主的每条消息。调用方**不得**从
//!   `post` 重入 VM（不 `deliver`、不 `dispose`）：worker 把消息投给另一个线程，in-thread
//!   launcher 则把投递推迟到微任务。
//! - [`VmSession::deliver_async`] 把一条工具结果交给 VM 并等待它再次停住。同步调用方可用
//!   [`VmSession::deliver`]。同一会话上的投递按顺序处理，禁止从 `post` 重入。
//! - [`StartVmOptions::should_interrupt`] 由 QuickJS 在脚本运行时轮询，这里也在每批 promise
//!   job 之间轮询（`JOBS_PER_POLL = 50`）。返回 `true` 会在脚本里抛出一个不可 catch 的错误，
//!   VM 随后报 `crash` 或失败的 `done`。
//! - Wasmtime 的 epoch 回调只检查 [`StartVmOptions::force_stop`]。
//! - VM **不会**自行决定何时结束：`done`/`crash` 之后它仍活着，直到调用方 dispose 或终止
//!   宿主它的线程。
//!
//! VM 存在之后的失败都以 `crash` 消息报告；[`start_vm`] 只在 VM 根本创建不出来时返回 `Err`。
//!
//! # 确定性模式（`data.deterministic`，`CodemodeSandboxBase::start()` 使用）
//!
//! 同一脚本在同一份结果下必须每次做出同样的调用、得到同样的输出，宿主才能在重启后重放它。
//! VM 本身已经是确定的（只在宿主投递东西时运行，没有 timer）；剩下在这里固定：
//! - **时间**：每个 WASI 时钟读虚拟时间——`startedAt`，以及正在处理的那条结果的 `now`，绝不
//!   倒退。创建上下文期间 realtime 时钟读一个由种子派生的值，因为 QuickJS 用第一次时钟读
//!   来播种 `Math.random()`，而哪次读先发生是引擎的事。
//! - **随机**：`random_get` 从种子上的 PRNG 取数。
//! - **时区**：UTC，不是宿主的。
//! - **GC**：没有 `WeakRef` 与 `FinalizationRegistry`（`Intrinsics::ALL & !WEAK_REF`），
//!   回收时机不可观察。
//! - **投递顺序**：结果带 `seq`，严格按序应用，早到的先缓冲——传输（RPC 回复）可能以不同于
//!   宿主发送的顺序送达。
//!
//! VM 在脚本运行前报 `started`（带指纹），每次 drain 之后报 `idle`（带已发出的调用数），
//! 好让宿主逐步核对重放。
//!
//! # Rust 侧实现（wasmtime 嵌入同一份 `quickjs-wasi` 3.6.2 的 wasm）
//!
//! `quickjs-wasi` 的 JS 层只是这份 core module 的一层薄绑定（`QuickJSOptions` →
//! `_initialize` + `qjs_init2` + `qjs_set_*`，`JSValueHandle` → `qjs_*_value` 的堆盒）。
//! 这里按 ABI 重新实现 vm.ts 用到的那一小撮绑定（本模块的 Wasm 后端），不依赖 npm 包：
//! - 12 个 import：`env.{host_call, host_interrupt, host_promise_rejection,
//!   host_module_normalize, host_module_load, host_get_timezone_offset}` 与
//!   `wasi_snapshot_preview1.{clock_time_get, fd_close, fd_fdstat_get, fd_seek, fd_write,
//!   random_get}`；
//! - 引擎版本从 `qjs_get_quickjs_version()` 读（`0.17.0`），包版本固定为常量 `3.6.2`；
//! - `Intrinsics::ALL & !WEAK_REF` = `0xFFFF_FDFF` 传给 `qjs_init2`；
//! - `timezoneOffset: 0` → `host_get_timezone_offset` 恒返回 0。
//!
//! prelude 的文本逐字节进入 VM，哈希纳入指纹，不注入 `Math.random`——引擎的
//! 播种链（时钟 → xorshift64* → `(out >> 12) * 2^-52`）在虚拟时钟下就是确定性值，见
//! spec §2.2.8 与 `tests/vm.rs` 的 pinned 断言。
//!
//! WASI 函数的字节序（spec 附录 A.6 第 11 条）：`clock_time_get` 写**小端 u64**；
//! `random_get` 按 4 字节一组小端写（最后一组按需截断）；`fd_write` 的 iovec 是每 8 字节的
//! `(ptr: u32, len: u32)`，`nwritten` 为小端 u32。
//!
//! # 已知偏差：孤立 UTF-16 代理项 → U+FFFD
//!
//! quickjs-wasi 的 `JSValueHandle.toString()` 用 WTF-8 解码，孤立代理项（`"\uD800"`）作为
//! 单个 UTF-16 码元原样保留在一个 JS 字符串里；Rust 的 `String` 装不下代理项。桥的**每个**
//! 字符串出口因此都换成一个 U+FFFD（`host` 的 `decode_wtf8` / `host_to_string`）：
//! `text()`/`console.log()` 的输出文本、脚本返回值/工具参数等经 `JSON.stringify` 的桥文本
//! （再由 `kiana_json::js_parse::parse` 按 ARCHITECTURE §8 第 31 条换成 U+FFFD）、以及脚本错误的
//! `name`/`message`/`stack`。TS 侧这些位置都保留代理项（例如 `["\uD800"]` 的返回值仍是
//! `["\ud800"]`，输出文本长度为 1）。这与 §8 第 31 条对 `kiana-json` 的既定决定同一族、同样
//! 是 Rust `String` 的被迫偏差；要消除它需要在公开类型里引入 WTF-8/UTF-16 字符串，超出本
//! crate 的冻结面。
//!
//! # 一次运行的生命周期
//!
//! [`VmSession`] 背后是一个专用 OS 线程（创建见 [`start_vm`]，线程主体见 `wasm_impl` 的
//! `Handle`/`run_vm_thread`）。时序是：
//!
//! 1. **创建**：`start_vm` 校验 `max_stack_size`、启动 VM 线程，再用 `oneshot` 异步等待就绪。
//!    返回时 VM 已停在第一次等待或已结束。
//! 2. **初始化**（VM 线程，`Session::create`）：实例化 wasm → `_initialize` → `qjs_init`
//!    （确定性模式用 `qjs_init2` 去掉 `WeakRef`/`FinalizationRegistry`）→ 读导出表 → 缓存
//!    `undefined` 单例 → 应用内存/栈/中断限制 → 结束虚拟时钟的 `creating` 阶段。这一段的失败
//!    全部是 [`StartVmError`]，此时还没有任何 `post`。
//! 3. **启动段**（VM 线程，`Session::preamble`，即 TS `startVm` 的 try 块）：注册 `bridge` →
//!    求值并调用 prelude 得到 `{ settle, run, stalled }` → 确定性模式先报 `started` 指纹 →
//!    求值用户脚本 → 调 `run` → `drain` 到空 → 确定性模式报 `idle{seq:0}`。这一段的普通错误
//!    变成消息（`done` 或 `crash`），**不是** [`StartVmError`]；例外是宿主回调的 panic，见
//!    下节「失败的出口」第 4 条（`catch_unwind` 把它转成 `StartVmError` 经就绪通道返回）。
//! 4. **投递**：把一条 `HostResult` 送进 VM，跑到它再次等待或结束才回复。异步投递各有一个
//!    `oneshot`，取消等待后 VM 仍会处理相应结果。
//! 5. **销毁**：[`VmSession::dispose_async`] 设置强停标志并发 `Stop`，等 VM 线程释放实例；
//!    同步的 [`VmSession::dispose`] 则 `join` VM 线程。此后投递返回而不发送命令。
//!
//! 宿主能看到的消息：`call`/`output` 由 `bridge` 在脚本运行时发出，`done`/`crash` 由 prelude
//! 或本模块的失败路径发出，`started`/`idle` 只在确定性模式出现。
//!
//! # 线程与并发
//!
//! - VM 线程独占 `wasmtime::Store`。调用方可跨线程移动 `VmSession`。VM 的命令循环逐条处理结果。
//! - `post` 在 VM 线程上被同步调用（多数来自 VM 回调内部，`started`/`idle` 来自启动段与
//!   `deliver` 之后）：回调返回前 VM 不会前进。**不要**从 `post` 里再进同一会话的
//!   `deliver`/`dispose`（见本文件开头的契约）。
//!
//! # 失败的出口
//!
//! 1. `Session::create` 阶段（实例化、`qjs_init`、读导出、线程起不来）→ `Err(StartVmError)`，
//!    没有任何消息被 `post` 过。
//! 2. 脚本求值抛出 guest 异常 → 一条失败的 `done`（TS 也把它当脚本错误，不是 crash），
//!    `start_vm` 仍返回 `Ok`。
//! 3. 其它运行期失败（prelude、`run`、trap、`should_interrupt` 命中、确定性模式下 `seq`
//!    缺失/重复/回退）→ `crash`。启动段的这类失败会先 `post` 一条 `crash`、再让 `start_vm`
//!    返回 `Ok`（会话对象仍然存在）；`deliver` 段的失败只 `post`，函数本身没有返回值。
//! 4. 宿主回调里的 panic：启动段（`Session::preamble`）被 `catch_unwind` 转成 `StartVmError`
//!    （`QuickJS panicked while starting: …`）；`deliver` 段把 panic 载荷交回调用线程重新
//!    抛出，不吞掉。`Session::create` 没有包 `catch_unwind`，那里的 panic 会让 VM 线程直接
//!    退出，调用方只看到 `Failed to start QuickJS`（通道关闭）。
//!
//! # 阅读顺序
//!
//! [`StartVmOptions`] → [`start_vm`] → 下节的句柄所有权说明 →
//! `Session::create` → `Session::preamble` → `Session::drain` / `Session::apply` /
//! `Session::deliver_result`。WASI 与 `env` 导入函数只在排查时钟、随机数、崩溃文本时需要。
//!
//! # Wasm 后端的分层与所有权
//!
//! wasm 后端实现：把 `quickjs.wasm` 当成一个普通的 wasm core module 驱动。
//!
//! 分层（自下而上）：
//!
//! - WASI / `env` 导入函数：替代 TS 的 `createWasiShim`、`deterministicWasi` 与
//!   `QuickJS.handleHostCall` 三个 shim；
//! - `Exports`：按 ABI 从实例取导出函数并做类型检查，`HostApi` 是它给宿主回调用的一小撮
//!   可克隆句柄；
//! - `VmState`：`Store` 的附带数据（`post`、中断闭包、虚拟时钟/PRNG、`undefined` 单例）；
//! - `Session`：一个 VM 的全部可变状态（store、导出句柄、prelude 的 `api`/`settle`/
//!   `stalled` 句柄、确定性模式的 seq 队列）；
//! - `Handle`：`VmSession` 的内部表示，持有 VM 命令发送端、线程句柄与退出接收端。每次投递
//!   的命令携带自己的回复通道。
//!
//! # guest 句柄的所有权（改这里最容易出错的地方）
//!
//! wasm 边界上的 `i32` 是 QuickJS 堆里的**引用**，不是 Rust 指针：
//!
//! - 每个从导出读出的 guest **值句柄**（属性值、函数调用结果、`qjs_new_*` 的产物）都要
//!   `qjs_free_value` 恰好一次（主要出口是 `Exports::free` 与 `host_free`；
//!   Promise 拒绝处理器在捕获时持有的两个句柄由回调或检查点释放）；例外是与 VM 同寿的那几个
//!   句柄（`undefined` 单例、`bridge`、prelude 的 `api`/`settle`/`run`/`stalled`），它们
//!   从不单独释放。传入导出函数的实参句柄仍由调用方持有：被调者只借用、不接管所有权，
//!   宿主在 `qjs_call`/`qjs_eval` 返回后必须释放自己创建的实参（见 `Session::apply` 与
//!   `eval_prelude` 在调用返回后逐个 `free`）。
//! - `qjs_get_string_len` 返回的 C 字符串由引擎分配，用 `qjs_free_cstring` 释放；它写入的
//!   长度缓冲是宿主用 `wasm_malloc` 分配的，用 `wasm_free` 释放。二者成对出现，漏一个就是
//!   wasm 线性内存泄漏——不是 Rust 堆泄漏，Rust 的所有权检查看不见它。
//! - `host_call` 的返回值归调用它的 C 跳板所有，宿主必须交出一份**新的**引用；
//!   `host_return_undefined` 因此 `qjs_dup_value` 缓存的单例，而单例本身永不释放。
//! - 每个 `wasm_malloc` 出来的缓冲（字符串、argv、属性名）都由调用方 `wasm_free`。
//!
//! # 宿主函数如何报告失败
//!
//! 宿主函数无法像 JS 那样直接 `throw`，只有两条路：
//!
//! - 返回哨兵值，同时用 `qjs_throw` 把异常挂进 VM（`host_throw`，返回 `0`）；
//! - 返回 `Err` 中止整个 wasm 调用（`HostThrown`，WASI 时钟的 `RangeError` 走这条）。
//!
//! 两条路径的可观察行为不同：
//!
//! - `qjs_throw` 挂起的异常是普通的 JS 异常，脚本可以 `try/catch`；没被接住时它经
//!   `qjs_call`/`qjs_eval` 返回给宿主，变成 `done` 的 `error` 或 `crash` 文本。
//! - 返回 `Err` 会直接中止这次 wasm 调用，guest 接不住，由 `wasm_failure` 变成 `crash`。
//!
//! WASI 时钟的 `RangeError` 走第二条，`bridge` 的错误走第一条。

mod api;
#[cfg(feature = "wasm")]
mod clock;
mod constants;
#[cfg(feature = "wasm")]
mod errors;
#[cfg(feature = "wasm")]
mod exports;
#[cfg(feature = "wasm")]
mod host;
#[cfg(feature = "wasm")]
mod imports;
#[cfg(feature = "wasm")]
mod session;
#[cfg(feature = "wasm")]
mod wasm_impl;

pub(crate) use api::start_vm_with_ready;
pub use api::{StartVmError, StartVmOptions, VmSession, start_vm};
#[cfg(feature = "wasm")]
pub(crate) use constants::DETERMINISTIC_INTRINSICS;
#[cfg(feature = "wasm")]
use constants::VM_THREAD_STACK_SIZE;
pub use constants::{
    DETERMINISTIC_VERSION, JOBS_PER_POLL, MAX_STACK_SIZE, QUICKJS_VERSION, QUICKJS_WASI_VERSION,
};
#[cfg_attr(not(feature = "wasm"), allow(unused_imports))]
pub(crate) use constants::{INLINE_WASM_STACK_SIZE, WASM_STACK_SIZE};
