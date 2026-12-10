//! 将 Tauri Webview 命令接到 Kiana 本地主机与原生桌面服务。
//!
//! # 这个 crate 解决什么问题
//! 桌面窗口需要通过受控入口打开文件夹、读取诊断并调用会话服务。这里定义 Webview 可调用
//! 的命令、参数校验和原生实现，使界面与主机之间共用同一组协议入口。
//!
//! # 在系统中的位置
//! 上游是 Tauri Webview 和桌面二进制。下游是 `kiana-host` 子进程、`kiana-desktop-core`
//! 的共享服务和本地窗口能力。
//!
//! # 核心概念与类型
//! `commands::CommandName` 维护可调用命令，`ShellCommand` 携带解码后的参数。
//! `live_backend::LiveHostBackend` 连接主机，管理命令依赖的本地状态。
//!
//! # 一次典型调用
//! 二进制启动主机和界面后，Tauri 把 Webview 调用送到 [`commands`]。命令解码参数后，
//! 依据命令类型交给后端或本地服务，将 JSON 结果或结构化错误返回界面。
//!
//! # 边界与失败模式
//! 参数形状由命令注册表校验，窗口能力限制可调用命令。主机无法启动时桌面入口返回失败。
//! [`smoke`] 可以在没有窗口的情况下核验能力、内容安全策略和主机协议描述。
//!
//! # 阅读顺序
//! 先看 [`commands`] 与 [`security`]，再看 [`live_backend`]。部署检查见 [`smoke`]。

pub mod commands;
mod diagnostics;
mod folder_picker;
pub mod live_backend;
pub mod security;
pub mod smoke;
