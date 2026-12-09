//! 定义 QuickJS 栈预算、引擎版本和确定性运行参数。
//! 同时保存 VM 专用线程的栈大小与上下文初始化需要的掩码。

/// `MAX_STACK_SIZE`：QuickJS 自己栈守卫的默认上限（512 KiB，quickjs-wasi 的默认值）。
///
/// TS: `quickjs-wasi` 的 `MAX_STACK_SIZE`。它不只是 QuickJS 的数字：wasm 帧也用宿主线程的
/// 原生栈，守卫必须在原生栈耗尽之前触发。
///
/// # 它与 wasmtime 的栈上限是两个数
///
/// 这个值经 `qjs_set_max_stack_size` 交给 QuickJS，决定 **JS 递归**在哪一层抛出可 catch 的
/// `RangeError`（worker 约 2180 层、inline 的 256 KiB 约 1090 层）；`wasmtime::Config::
/// max_wasm_stack` 决定 wasm **帧**能占多少原生栈，超了就是 trap（crash）。两者独立标定：
/// 每档 wasm 预算都远大于该档守卫换算出的 wasm 帧用量，所以 JS 递归先撞 `RangeError`；
/// 而 C 递归（解析器、`JSON.stringify`）几乎不耗 QuickJS 的守卫，先撞 wasm 预算。见
/// `WASM_STACK_SIZE` 与 `INLINE_WASM_STACK_SIZE`。
pub const MAX_STACK_SIZE: usize = 512 * 1024;

/// wasmtime 的 wasm 栈预算（`Config::max_wasm_stack`），worker 后端。
///
/// 与 [`MAX_STACK_SIZE`]（QuickJS 自己的守卫）是两个数：后者决定深递归在哪一层抛可 catch 的
/// `RangeError`，前者决定 wasm **帧**能用多少原生栈，超了是 trap（`crash`）。
///
/// # 取值依据（与 TS worker 的逐点对齐）
///
/// TS 的 worker 线程默认 4 MB 原生栈；V8 在那上面跑到 `JSON.stringify` 22000 层成功、
/// 23000 层 trap，嵌套数组字面量 2600 层成功、2800 层 trap。quickjs.wasm 在 wasmtime 里
/// 每层 C 递归占的 wasm 帧略大于 V8，启用 epoch 中断后，6 050 000 字节让 Rust worker 后端落在同一组
/// 阈值上（`crates/kiana-codemode/tests/vm.rs` 的深递归测试钉住这些点）。
///
/// 这个预算必须小于运行 VM 的线程真实可用的栈：见 [`VM_THREAD_STACK_SIZE`]。
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) const WASM_STACK_SIZE: usize = 6_050_000;

/// wasmtime 的 wasm 栈预算，inline/remote 后端（[`crate::wasm::inline_engine`]）。
///
/// TS 的 inline/remote launcher 把 VM 跑在**调用线程**上，Node 主线程只有约 1 MB 原生栈：
/// 深 C 递归（解析器、`JSON.stringify`）在 600 层嵌套字面量 / 6000 层 `JSON.stringify` 处
/// 耗尽它，V8 抛宿主 `RangeError`，`startVm` 把它当 crash 上报（`kind: "sandbox"`）。
/// wasmtime 的 wasm 帧比 V8 略大，实测 1 100 000 字节落在同一组阈值上：500 层嵌套字面量与
/// 4000 层 `JSON.stringify` 成功，600 层与 6000 层变成
/// `RangeError: Maximum call stack size exceeded` 的 crash。
///
/// 这一档不能复现 TS 的**全部**边界：wasmtime 的「解析器帧 / JSON.stringify 帧」比值（约
/// 8）比 V8（约 10）小，所以同一个预算下 `JSON.stringify` 的边界比 TS 早约 15%（TS 在
/// 5500 层仍成功，这里在 5000 层就 trap）。两档之间没有能同时对齐两条曲线的取值；这里按
/// 审查给出的可观察点（600 / 6000 层）取值。
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) const INLINE_WASM_STACK_SIZE: usize = 1_100_000;

/// VM 专用线程的原生栈大小。
///
/// wasm 栈预算（[`WASM_STACK_SIZE`] / [`INLINE_WASM_STACK_SIZE`]）之外还要留给宿主函数、
/// wasmtime 的 trampoline 和 `post` 回调；16 MiB 对两档预算都有充足余量（真正决定深递归
/// 行为的是 wasmtime 的 `max_wasm_stack`，不是这个数：它只是一道「绝不让原生栈先于 wasm
/// 预算耗尽」的保险）。
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(super) const VM_THREAD_STACK_SIZE: usize = 16 * 1024 * 1024;

/// 本模块或 prelude 改变确定性脚本可观察行为时递增（指纹的一部分）。
///
/// TS: `DETERMINISTIC_VERSION`。
pub const DETERMINISTIC_VERSION: u32 = 1;

/// drain 时每两个 `should_interrupt` 轮询之间跑多少个 promise job。
///
/// TS: `JOBS_PER_POLL`。
pub const JOBS_PER_POLL: u32 = 50;

/// `quickjs-wasi` npm 包的版本（指纹的第一段）。
///
/// TS: `vm.versions["quickjs-wasi"]`（quickjs-wasi 的 `VERSION` 常量，随包固定为 3.6.2）。
pub const QUICKJS_WASI_VERSION: &str = "3.6.2";

/// 嵌入的 `quickjs.wasm` 里 `qjs_get_quickjs_version()` 报告的引擎版本。
///
/// 指纹里的这一段仍**从 wasm 读**（`session::Session::fingerprint` 调
/// `qjs_get_quickjs_version`），这个常量只用于文档与测试。
pub const QUICKJS_VERSION: &str = "0.17.0";

/// `Intrinsics.WEAK_REF`（`1 << 9`）：确定性模式把它从全集中去掉。
#[cfg(feature = "wasm")]
const INTRINSICS_WEAK_REF: u32 = 1 << 9;

/// `Intrinsics.ALL`：quickjs-wasi 的「全部 intrinsics」掩码。
#[cfg(feature = "wasm")]
const INTRINSICS_ALL: u32 = 0xFFFF_FFFF;

/// 确定性模式传给 `qjs_init2` 的掩码：`Intrinsics.ALL & ~Intrinsics.WEAK_REF`（`0xFFFF_FDFF`）。
///
/// 效果是 `typeof WeakRef === "undefined"` **且** `typeof FinalizationRegistry ===
/// "undefined"`（spec 附录 A.6 第 2 条）；必须在**创建上下文时**去掉，而不是在 prelude 里删除
/// （prelude 的 `lockdown` 只冻结，不删除）。
#[cfg(feature = "wasm")]
pub(crate) const DETERMINISTIC_INTRINSICS: u32 = INTRINSICS_ALL & !INTRINSICS_WEAK_REF;
