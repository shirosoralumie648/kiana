//! `exec.rs`：Durable `NodeExecutionEnv.exec` 的语义（docs/semantics.md），输出以 `output` 事件流式发送。
//!
//! TS 源：packages/env/daemon/src/exec.rs（原 daemon 本身就是 Rust；逐字移植）。
//! `exec`: Durable's `NodeExecutionEnv.exec` semantics (docs/semantics.md), output streamed as `output` events.
//!
//! # 这个模块负责什么
//! 收到一个 `exec` 请求后：按 `command`（字符串，交给 shell）或 `argv`（数组，直接执行）启动子进程，
//! 把 stdout/stderr 的字节流解码成文本、以 `EVENT` 帧流式发出，等待进程退出后返回 `{ exitCode }`。
//! 期间支持超时、取消（abort / kill）、完整输出的溢写（spill）和输出窗口合并（`window.rs`）。
//! 入口是 `run`：由 `main.rs` 的 `Server::dispatch` 在收到 `exec` 操作时调用；事件帧经 `Output`
//! 交给唯一的 stdout 写线程；取消来自 `main.rs` 对 CANCEL 帧的处理（`Control::cancel`）。
//!
//! # 一次执行的阶段
//! 1. 解析请求（`ExecRequest::from_json`）并注册取消通道（`Control::attach`）；若已 abort 直接返回 `aborted`；
//! 2. 确定程序与参数：`command` 走平台 shell（`sys::shell_config`），`argv` 直接执行；
//! 3. 校验工作目录存在，否则 `spawn_error`；
//! 4. 启动子进程；stdout/stderr 各由一个读线程读取，另有一个线程等待退出状态；
//! 5. 主循环从 mpsc 通道收集数据 / EOF / 退出 / 取消消息，负责解码、spill 与按窗口投递事件；
//! 6. 进程退出且两个管道 EOF 后（或静默宽限期到）收尾：停止读线程、冲刷解码器、按优先级判定结果。
//!
//! # 输出如何变成事件
//! 原始字节按流解码为 UTF-8（`crate::decode::StreamDecoder`，每条流一个，丢弃流开头的 BOM）。
//! 没有 `window` 时每块文本立即作为一个 `bulk` 事件；有 `window` 时先进入 `crate::window::Pending`，
//! 由窗口按字节/行合并、裁剪，并把被裁掉的量报告为 `skipped`。
//!
//! # 并发模型
//! - 两个管道各有一个读线程，使用有界通道向请求线程发送输出。单条流内部顺序固定。
//! - 请求线程检查取消标志，通过受保护的进程组（Unix）或独立 Job Object（Windows）终止命令。
//! - 独立等待线程发布退出状态。Unix 通过 waitid 保留进程身份直到收尾，信号投递与回收由同一锁保护。
//! - 只有请求线程发送输出事件和调用 spill，stdout 仍由 Output 的单一写线程负责。
//!
//! # 结果的判定顺序
//! 超时 > abort（`aborted`）> 等待进程失败（`spawn_error`）> 正常退出码。
//! 被信号杀死的进程按 `128 + signal` 报告 `exitCode`（Unix；Windows 直接使用进程的 32 位退出码）；
//! kill（而非 abort）不改变结果的成功语义。
//!
//! # 注意事项
//! - `timeoutMs` 用 `Duration::try_from_secs_f64` 换算：负数、NaN 或过大的值返回
//!   `EINVAL`，不会 panic（守护进程不能因单个畸形请求退出）。
//! - 超时从子进程启动后开始计时，并且在命令结算前一直有效，包括退出后的输出收尾阶段。
//! - spill 在输出“超过”任一阈值时才启动（恰好等于不算）；启动前的块保存在内存 `prefix` 中，
//!   启动时先写入它们，因此文件包含从第一个字节起的完整原始输出。
//! - spill 截断时保留已写入的日志并报告截断统计，命令继续运行。

mod control;
mod groups;
mod process;
mod request;
mod run;
mod spill;
mod stdin;

pub use control::{Control, DEFAULT_TERMINATION_GRACE, Signal, grace_period};
pub(crate) use control::{ExitDrain, Message, OUTPUT_QUEUE, PROCESS_POLL, Termination};
pub use groups::Groups;
pub(crate) use groups::{ProcessChild, ProcessStatus, RunningGroup};
pub use request::ExecRequest;
pub use run::run;

#[cfg(test)]
#[path = "tests.rs"]
mod exec_tests;
