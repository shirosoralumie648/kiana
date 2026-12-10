//! `kiana-host` 本地会话主机的进程入口。
//!
//! # 这个 crate 解决什么问题
//! 为主机库建立进程级诊断入口，把服务或命令的结果传递给启动方。
//!
//! # 在系统中的位置
//! 桌面将其作为本地 HTTP 子进程启动，IDE 和命令行可以使用标准输入输出模式。
//! [`kiana_host::run`] 负责参数、传输选择、运行时和会话生命周期。
//!
//! # 核心概念与类型
//! 入口初始化 `kiana_core` 的 stderr tracing，返回主机库产生的 `ExitCode`。
//!
//! # 一次典型调用
//! `main` 安装 tracing 后调用 [`kiana_host::run`]。服务命令由主机库在单线程
//! Tokio 运行时中驱动，进程退出码沿原调用返回。
//!
//! # 边界与失败模式
//! 参数错误返回 2，初始化失败由主机库报告。选定传输自行写出协议记录，入口的诊断走 stderr。
//!
//! # 阅读顺序
//! 从这里跳到 [`kiana_host::run`]，再看主机库的 `cli` 和 `lifecycle`。

#![deny(clippy::print_stdout)]

fn main() -> std::process::ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    kiana_host::run()
}
