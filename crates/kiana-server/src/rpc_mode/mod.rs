//! modes/rpc/rpc-mode.ts：RPC 服务端（JSON stdin/stdout 协议）与扩展 UI 子协议。
//!
//! TS 源：`packages/coding-agent/src/modes/rpc/rpc-mode.ts`（819 行）；规范：
//! `docs/wiki/reference/spec/ca-rpc-print.md` §2.6、§4.4、§7.1、§8.3 步骤 5-7。
//!
//! # 形态
//!
//! TS 的 `runRpcMode(runtimeHost)` 是一个闭包工厂：`session`、`pendingExtensionRequests`、
//! `shutdownRequested` 等都是 `runRpcMode` 的局部变量。Rust 侧把同一份状态放进 [`RpcServer`]
//! （`Arc<Self>`），并把与 `AgentSession` / `AgentSessionRuntime` 的耦合抽成两个宿主 seam：
//!
//! - [`AgentSessionFacade`]：33 个命令用到的会话方法（默认实现全部委托给
//!   [`AgentSessionFacade::agent_session`]）；
//! - [`RpcSessionHost`]：会话替换（new/switch/fork）、rebind 回调注册与 dispose。
//!
//! 生产适配器是 `RuntimeHostAdapter`：`AgentSessionRuntime` 是 `!Send`（资源加载器 trait
//! 不带 `Send + Sync`），因此它只在线程本地注册表里持有 `Rc<AgentSessionRuntime>`，
//! 适配器本身只是 `u64` 句柄（`regression_2860` 的同一模式）。所有 future 都是 `!Send`
//! （扩展派发使用 `LocalBoxFuture`），调用方必须在 `tokio::task::LocalSet` 上运行。
//!
//! # 与 TS 的逐条对应
//!
//! - `handle_input_line` 不做任何 schema 校验：解析失败写 `command: "parse"` 错误；
//!   `extension_ui_response` 只按 `type`/`id` 查 pending map；其余按原始 [`serde_json::Value`] 的
//!   `type` 分发（未知/缺失 -> `Unknown command: <js_string>`；顶层 `null` -> 不写任何记录）。
//! - `success` / `error` 记录用 [`crate::rpc_types::RpcResponse`]（字段序与省略规则逐字一致）。
//! - 所有 stdout 记录都经 [`crate::json_event::serialize_wire_line`] /
//!   [`crate::json_event::serialize_event_line`]，绝不用 `serde_json 的直接字符串序列化`。
//! - 关停由 stdin EOF、SIGTERM/SIGHUP、扩展 `shutdownHandler`（延迟到 `agent_settled` 或
//!   当前命令处理完后）触发；`shutdown` 幂等，重入调用返回调用方自己的退出码。
//! - stdin EOF 立即 `void shutdown()`（TS 的 `onInputEnd`）：最后一段完整行仍会同步进入
//!   `handle_input_line`，但**不等待**命令完成——`dispose()` 中止在途命令。
//! - 信号用 `crate::signal` 的 `sigaction` + self-pipe 实现；`shutdown` 开头执行
//!   `process.off` 等价物（还原默认处置），dispose 期间的第二个信号因此按默认动作终止进程，
//!   `run_rpc_mode` 返回后也不再遗留进程级处理器。
//! - 会话事件订阅之外还订阅 `session.agent`（[`AgentSessionFacade::agent`]）：每个 agent
//!   事件后 `await` stdout 写链清空（背压）。
//! - `new_session` / `switch_session` / `fork` / `clone` 成功后调用两次 rebind
//!   （runtime 内部一次 + 本模块一次），这是 TS 现状，**不要**优化。
//!
//! # 执行流程
//!
//! 1. [`run_rpc_mode`] 让 [`crate::RawStdout`] 接管 stdout（普通输出改道 stderr，协议记录独占
//!    真实 stdout），把 `AgentSessionRuntime` 装进线程本地槽位，再构造 [`RpcServer`]；
//! 2. 输入循环先 `rebind_session()`（绑定扩展 UI/错误/关停回调、订阅会话事件与 agent
//!    背压），再注册 SIGTERM/SIGHUP 处理器（只注册一次）；
//! 3. 每读入一行就 `spawn_line`：先手动 poll 一次驱动同步前缀（解析、字段提取等），
//!    挂起则交给 `spawn_local` 并发处理——命令不排队，与 TS 的
//!    `void handleInputLine(line)` 一致；
//! 4. stdin EOF / 进程信号 / 扩展 `shutdownHandler` 任一触发 `shutdown`（幂等）：还原
//!    信号处置、退订、`dispose()` runtime、停止读 stdin、按需 flush；退出码默认取第一个
//!    触发者传入的码（EOF/扩展为 0，`SIGTERM` 143、`SIGHUP` 129），关停期间的重入
//!    `shutdown` 会以自己的码抢占（见 [`RpcServer`] 的三态说明）。
//!
//! # 调用方
//!
//! 上游是 `kiana-coding-agent` 的 RPC 分支（`app.rs` 的 `run_main` 分发步骤）与
//! `bin/kiana-rpc` 入口（经 `main(["--mode","rpc"])` 走同一分支）；SDK 面把
//! [`run_rpc_mode`] 再导出为 `runRpcMode`。测试直接构造 [`RpcServer`]（注入替身宿主与
//! 记录型 `RawStdout`）后用 `run_with_input` 注入 reader，不触碰进程级 stdout。
//!
//! # 注意事项
//!
//! - 本模块的 async trait 都是 `#[async_trait(?Send)]`，任务用 `spawn_local` 派发，
//!   因此 [`RpcServer`] 的入口必须在 tokio 的 `LocalSet`（或等价的本地任务集）上执行，
//!   否则 `spawn_local` 会 panic；`AgentSessionRuntime` 是 `!Send`，生产适配器因此走
//!   线程本地槽位而不是共享指针。
//! - 非 Unix 平台没有 `sigaction`/对应的 tokio 信号源，信号表为空：EOF 与扩展
//!   `shutdownHandler` 仍然工作（`register_signal_handlers` 的 cfg 分支）。

mod approval;
mod host;
mod js_values;
mod runtime;
mod server;
mod session_events;
mod ui;
mod wire;

#[cfg(test)]
#[path = "tests.rs"]
mod session_value_depth_tests;

pub use host::{AgentSessionFacade, RpcSessionHost};
pub use runtime::{
    run_rpc_mode, run_rpc_mode_with_host, run_rpc_mode_with_io, run_rpc_mode_with_token,
};
pub(crate) use server::checkpoint_action;
pub use server::{RpcServer, RunSignal};
pub(crate) use session_events::{
    publish_scoped_session_event, publish_session_event, sanitize_session_text,
};

// TS `rpc-mode.ts` 的再导出面：
// `export type { RpcCommand, RpcExtensionUIRequest, RpcExtensionUIResponse, RpcResponse, RpcSessionState } from "./rpc-types.ts";`
pub use crate::rpc_types::{
    RpcCommand, RpcExtensionUIRequest, RpcExtensionUIResponse, RpcResponse, RpcSessionState,
};

use std::sync::{Mutex, MutexGuard};

/// 解锁时统一忽略 poison（锁中毒）：本文件的锁只保护简单槽位，持锁期间 panic 后
/// 数据本身没有未定义行为（Rust 的 Mutex 只是标记 poison，值仍在），这里选择恢复继续
/// 服务，而不是让之后的每次访问都 panic。调用写法 `lock(&x)` 不绑定守卫，借用结束
/// 即释放。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
