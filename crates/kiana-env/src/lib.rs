//! 提供远端执行环境可复用的 Bash 会话机制。
//!
//! # 这个 crate 解决什么问题
//! 需要跨命令保留工作目录和变量时，调用方可以复用同一个 Bash 进程。库用提示符中的
//! 标记区分普通输出和一次命令的结束，并读出退出状态。
//!
//! # 在系统中的位置
//! 调用方启动并持有伪终端（PTY）。同名二进制 `kiana-env` 可经 SSH 启动，负责握手、
//! 标准输入输出的远端帧协议、请求调度、进程控制和文件操作。库提供其中 Bash 会话所需的组件。
//!
//! # 核心概念与类型
//! `bash_session::BashConfig` 生成启动参数和环境变量，`BashSession<T>` 管理调用方
//! 提供的字节传输 `T`。命令输出和退出状态由 `BashOutput` 表示。
//!
//! # 一次典型调用
//! 调用方用 `BashConfig` 启动 Bash，再用 `BashSession::attach` 接管传输并等待就绪标记。
//! `run` 校验并提交脚本，再等待结束，`wait_streaming` 可在等待期间交付输出。
//!
//! # 边界与失败模式
//! 启动、传输出错和等待超时通过 `BashSessionError` 返回。非零命令退出状态由输出携带。
//! 帧协议的错误与断线清理由二进制的 `session_loop` 和 `dispatch` 管理。
//!
//! # 阅读顺序
//! 先读 [`bash_session`] 的启动配置、输出标记和等待逻辑。跨 SSH 调用从本 crate
//! 的 `main.rs` 读起，再沿 `session_loop`、`dispatch` 跟到命令或文件操作。

pub mod bash_session;
