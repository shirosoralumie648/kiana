//! `transports/stdio.ts`（`StdioTransport`）：按行分帧的 stdio 传输。
//!
//! TS 源：`packages/mcp/src/transports/stdio.ts`；行为清单见 `docs/wiki/reference/spec/telemetry-mcp.md` §15、§20.1、
//! §27.3、§30.6、§30.22。
//!
//! # 线格式（§20.1 / §15.4）
//!
//! 每条消息是 `JSON.stringify(message) + "\n"`（紧凑、无 CR）。读取侧按 `0x0A` 切行：
//! 剥**一个**尾随 `\r`、`trim()` 后为空的行走跳过、超过 `maxMessageBytes` 的行发
//! `` `MCP stdio message exceeds ${max} bytes` ``，丢弃该行直至换行后再读下一行。
//! 子进程 `close` 时若缓冲里还有非空白内容，发
//! `MCP stdio server closed with an incomplete JSON-RPC message` 后再 `emitClose()`。
//! `JSON.parse` 或 `parseJsonRpcMessage` 失败只发 error，传输保持打开（§15.4）。
//!
//! # stderr（§15.5）
//!
//! 尾部缓冲按 UTF-8 字符边界保留最近的日志，默认最多 64 KiB。`on_stderr` 接收新解码的文本，
//! 跨读取边界的字符会在读完后一起交给回调。进程退出后可通过传输诊断读取退出码、信号与日志尾部。
//!
//! # 关闭阶梯（§15.3 / §20.1）
//!
//! `stdin.end()` → `min(500, close_timeout_ms)` 后向**进程组**发 SIGTERM →
//! `close_timeout_ms` 后再发 SIGKILL。直接子进程退出后继续保留进程组，关闭事件处理完毕时
//! 再发 SIGKILL 收尾。等待输出管道结束及最后等待关闭事件各有 3 秒上限。
//!
//! # 子进程启动失败分类
//!
//! `crossSpawn` 的失败分三层，各有不同的可观察行为：
//!
//! 1. **参数校验**：空 `command` 或配置中含 NUL → `TypeError`（`code = ERR_INVALID_ARG_VALUE`）。
//!    消息指出问题字段和修复方法。没有 child、**没有** error/close 事件；`started` 仍是 true。
//! 2. **异步启动错误**（`ENOENT`/`EACCES`/`EAGAIN`/`EMFILE`/`ENFILE`）：返回错误后触发一次 close。
//! 3. **同步启动错误**（`E2BIG`、`ENAMETOOLONG`、`ENOTDIR`、`ELOOP` 等）：返回错误，没有 child，
//!    也没有后续 close 事件。
//!
//! 错误 `name` 都是 `Error`，`code` 是 libuv 的 `Exxx` 名。`ENOEXEC` 由 libuv 换成
//! `/bin/sh <file> <args...>` 重试，Rust 侧显式补上这个回退。
//!
//! # 与 TS 的实现差异（全部是被迫或已文档化的）
//!
//! 1. **进程组**：Unix 用 `pre_exec(setsid)` 建独立会话/进程组（与 Node `detached: true` 相同），
//!    用 `libc::killpg` 向该进程组发信号。
//! 2. **退出钩子**：TS 用 `process.once("exit")`；Rust 用 `Once` + `libc::atexit` 注册的 C 函数，
//!    对注册表里每个存活进程组尝试 SIGTERM。宿主被 SIGKILL 时同样没有清理（Node 也一样）。
//!    `atexit` 在进程正常退出时运行；注册表锁被 poison（持锁线程 panic）时钩子会跳过清理；
//!    锁只是被其他线程正常持有则钩子会阻塞等待，而不是跳过。
//! 3. **env**：TS 的 `{...process.env}` 只能枚举能表示成 JS 字符串的条目——名字不是合法 UTF-8
//!    的环境变量在 Node 里不可枚举（`Object.getOwnPropertyNames` 里 descriptor 是 `undefined`，
//!    `Object.keys`/spread 都看不到），因此会被丢掉；值则由 `process.env` 以 lossy UTF-8 解码成
//!    U+FFFD（两者均已实测）。Rust 侧同样**跳过非 UTF-8 的名字**、对值用 `to_string_lossy()`
//!    （见 `computed_env`）。`inherit_env == false` 时只传 `options.env`（可能是空环境）。
//!    TS 的 `Object.freeze` 是**浅**冻结，调用方在构造之后修改 `options.env` 对象仍会影响
//!    子进程；Rust 的 `StdioTransportOptions` 按值持有 `IndexMap`，[`StdioTransport::new`] 会
//!    克隆它（与 `args` 一样），因此构造后的修改不会生效。这是所有权模型的必然差异
//!    （要在 Rust 里别名就得引入 `Arc<Mutex<..>>`，会改变公开字段类型，§4.9 冻结）。
//! 4. **启动错误码**：保留 `Exxx`，表外的 errno 是 `UNKNOWN`。
//! 5. **stdin 写错误**：Node 的 `EPIPE` 错误同时经 `stdin.on("error")` 发 error 并 reject `send`，
//!    流随后 `destroy()`；之后的 `send()` 抛 `McpConnectionClosedError` 且不再发 error 事件。
//!    写路径按 `Writable` 的语义分成两条：
//!    流空闲时**同步** `write(2)`（成功立刻返回；`EPIPE` 当场 destroy，因此同一批并发 `send()`
//!    里只有第一个报 `EPIPE`，其余抛 closed）；管道写满时进入内部缓冲，断流后缓冲里的
//!    写入**全部**以同一个错误失败，而流只发**一个** error 事件。
//! 6. **参数错误诊断**：报告配置字段，以免在错误消息中输出可能含凭据的实参或环境变量值。
//! 7. **监听器异常**：TS 里 error listener 再抛会冲出 `handleStdout` 进入 Node 的 data 回调
//!    （未捕获异常）；Rust 的读取任务没有调用方，只能丢弃（§30.4 已记录该差异）。
//! 8. **非 Unix**：没有进程组；关闭阶梯用 `taskkill /pid <pid> /T /F`（与 TS 的 win32 分支一致）。
//!    Windows 分支未经本机（linux）验证，属"编译通过、行为按 TS 分支复刻"的占位实现。
//! 9. **stderr 分块**：读缓冲是 64 KiB。解码跨读取边界的多字节字符，遇到实际无效的 UTF-8
//!    字节时使用替换字符。
//! 10. **定时器上限**：关闭截止时间最长为 `crate::MAX_TIMER_DELAY_MS` 毫秒，至少为 1 ms。
//!     到达截止时间时依次发送 SIGTERM 和 SIGKILL。
//! 11. **并发 start/close**：TS 的 `start()` 在第一个 await 之前就发布 `this.child`，因此
//!     `close()` 总能看见它。Rust 用"同一把锁内完成 spawn 与发布"复刻（见
//!     `start_impl`），否则会出现 close 先返回、子进程被泄漏的竞态。
//!
//! # 职责与调用方
//!
//! 本文件把子进程的 stdin/stdout 接入统一的 [`McpTransport`] 抽象：上层（`client.rs` 的
//! `McpClient`、`kiana-extensions::builtins` 的 MCP runtime）只看到"发 Value、收 Value、关连接"，
//! 不需要区分本地进程与 HTTP。边界是**进程生命周期 + 按行分帧**：JSON 语法校验由
//! `kiana_json::js_parse` 负责，JSON-RPC 形状校验由 `parse_json_rpc_message_value` 负责，
//! 本文件只把它们的 `Result` 转成 message / error 事件。请求与响应的配对、超时和取消由
//! `client.rs` 的 pending 表负责；本传输只按消息到达的顺序派发，不保存任何请求状态。
//!
//! `kiana-extensions::builtins` 会直接构造 `StdioTransport` 并在创建时登记，以便连接关闭后取
//! `stderr()` 拼错误提示（TS 用 `instanceof StdioTransport`；Rust 的 trait object 不能
//! 向下转型，所以只能另存一份 `Arc`）。crate 根只再导出 `StdioTransport` 与
//! `StdioTransportOptions`（见 `index.rs`）；`StdioStderrMode`、`StdioStderrListener` 等
//! 模块级名字要用 `transports::stdio` 路径访问。
//!
//! # 主要数据结构与后台任务
//!
//! - `StdioTransport` 是外层句柄，内部是 `Arc<Inner>`；克隆共享同一条连接、同一组监听器与
//!   同一份缓冲，不存在独立的"连接副本"。
//! - `Inner` 持有选项、监听器表 [`TransportEvents`]、`State` 与 `child_closed` 电平信号。
//!   `State` 由一把 `std::sync::Mutex` 保护；持锁期间不做 `.await`，所有等待都在锁外。
//! - `StdinPipe` 复刻 Node `Writable` 的两条写路径：流空闲时同步 `write(2)`，流忙或写满时
//!   进入 FIFO 缓冲，由唯一的 `run_stdin_writer` 任务串行冲刷。
//! - `start` 最多派生四个任务：stdout 读取、stderr 读取、stdin 写入、`child.wait()`。
//!   `wait` 任务在直接子进程退出后有界等待两个读任务结束，再处理关闭事件。
//!
//! # 一次完整生命周期
//!
//! 1. `new`：冻结选项，不 spawn。
//! 2. `start`：校验参数 → spawn → 发布 pid 与 stdin 写入口（同一互斥区）→ 启动后台任务。
//! 3. 运行中：stdout 的行变成消息/错误事件；stderr 只保留尾部；`send` 把序列化后的行写进
//!    stdin，进入内部缓冲时等待写任务真正写入。
//! 4. 子进程退出：`child.wait()` 返回 → stdin 关闭 → 等待 stdout/stderr（最多 3 秒）
//!    → `handle_child_close`（残留缓冲报错、`emitClose`）→ 清理并注销进程组。
//! 5. `close`：见上面的关闭阶梯。spawn 异步失败时，关闭事件仍由后台任务发出。
//!
//! # 阅读顺序
//!
//! `computed_env`/`configure_command`/`spawn_child`（怎么起进程）→
//! `StdinPipe`/`try_inline_write`/`run_stdin_writer`（怎么写）→
//! `Inner::handle_stdout`/`handle_stderr`/`handle_child_close`
//! （怎么读与收尾）→ `StdioTransport::start_impl`/`send_impl`/`close_impl`（三个对外入口）。

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

use async_trait::async_trait;
use indexmap::IndexMap;
use kiana_sandbox::{
    SandboxDecision, SandboxManager, SpawnOptions as SandboxSpawnOptions,
    StdioMode as SandboxStdioMode, ToolInput,
};
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

mod diagnostics;
mod process;

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{McpError, parse_json_rpc_message_value};
use crate::transports::{
    McpTransport, McpTransportCloseListener, McpTransportErrorListener,
    McpTransportMessageListener, McpTransportSendOptions, Subscription, TransportDiagnostics,
    TransportEvents,
};

/// `DEFAULT_MAX_STDERR_BYTES = 64 * 1024`（§15）。
const DEFAULT_MAX_STDERR_BYTES: usize = 64 * 1024;

/// stdio 单行消息的默认上限：**8 MiB**。
///
/// 与 HTTP/SSE 的 [`DEFAULT_MAX_MESSAGE_BYTES`](crate::transports::DEFAULT_MAX_MESSAGE_BYTES)
///（16 MiB）刻意分开：stdio 子进程是本地
/// 不受信服务器，单行超过 8 MiB 基本意味着协议错误或内存攻击面，整行丢弃并报错比继续
/// 缓冲更安全。调用方仍可用 [`StdioTransportOptions::max_message_bytes`] 覆盖。
pub const DEFAULT_STDIO_MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

const SESSION_ENV_NAMES: &[&str] = &[
    "KIANA_SESSION_ID",
    "KIANA_SESSION_FILE",
    "KIANA_PROVIDER",
    "KIANA_MODEL",
    "KIANA_REASONING_LEVEL",
];

pub use kiana_sandbox::env_policy::{
    DEFAULT_ENV_ALLOWLIST, StdioEnvPolicy, is_default_allowed_env_name, is_sensitive_env_name,
};

/// 按白名单继承父进程环境，然后应用显式覆盖。
pub fn sanitized_env<I>(
    parent: I,
    explicit: &IndexMap<String, String>,
    policy: &StdioEnvPolicy,
) -> IndexMap<String, String>
where
    I: IntoIterator<Item = (String, String)>,
{
    kiana_sandbox::env_policy::sanitized_env(parent, explicit, policy)
        .into_iter()
        .collect()
}

/// `DEFAULT_CLOSE_TIMEOUT_MS = 2000`（§15）。
const DEFAULT_CLOSE_TIMEOUT_MS: u64 = 2_000;
/// `STDIN_CLOSE_GRACE_MS = 500`：关掉 stdin 后给服务器自己退出的时间（§15）。
const STDIN_CLOSE_GRACE_MS: u64 = 500;

/// `USE_PROCESS_GROUPS = process.platform !== "win32"`。
const USE_PROCESS_GROUPS: bool = cfg!(unix);

// ---------------------------------------------------------------------------
// 选项
// ---------------------------------------------------------------------------

/// `onStderr?: (chunk: string) => void`。
///
/// 每次读取时交付新解码的文本，暂存跨读取边界的字符。回调在 stderr 读取任务里同步执行，
/// 阻塞会推迟后续读取。`stderr = "inherit"` 时没有管道。
pub type StdioStderrListener = Arc<dyn Fn(&str) + Send + Sync>;

/// `stderr: "pipe" | "inherit"`。
///
/// TS 的类型是字符串字面量联合，运行时任何非 `"inherit"` 的值都落到 `"pipe"`
/// （`stderr === "inherit" ? "inherit" : "pipe"`）；Rust 用枚举把这一点收窄成两个合法值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StdioStderrMode {
    /// `"pipe"`（默认）：捕获 stderr 并保留尾部，将新解码的文本交给 `on_stderr`。
    #[default]
    Pipe,
    /// `"inherit"`：直接继承父进程的 stderr（不捕获、没有 `stderr()` 内容）。
    Inherit,
}

/// `StdioTransportOptions`（§15）。
///
/// TS 的 `options` 会被 `Object.freeze` 且 `args` 被拷贝一份；[`StdioTransport::new`] 做同样的冻结
/// （克隆参数和环境变量，忽略调用方之后的修改）。
///
/// TS: `transports/stdio.ts#StdioTransportOptions`
#[derive(Clone)]
pub struct StdioTransportOptions {
    /// 可执行文件（或 PATH 上的命令名）。
    ///
    /// 空字符串或含 NUL 会被 `start()` 拒绝（`ERR_INVALID_ARG_VALUE`）。
    pub command: String,
    /// 参数列表（`args ?? []`）。任一项含 NUL 会被 `start()` 拒绝。
    pub args: Option<Vec<String>>,
    /// 子进程工作目录（`undefined` = 继承）。
    ///
    /// 空路径按"未设置"处理，子进程在父进程的当前目录里运行（见 `configure_command`）；
    /// 含 NUL 会被 `start()` 拒绝。
    pub cwd: Option<PathBuf>,
    /// 追加/覆盖的环境变量。键或值含 NUL 会被 `start()` 拒绝。
    pub env: Option<IndexMap<String, String>>,
    /// 会话已解析的 settings env。跳过会话保留名，服务器 `env` 优先。
    pub settings_env: IndexMap<String, String>,
    /// `inheritEnv === false` 时**不**继承 `process.env`（默认 `true`）。
    pub inherit_env: Option<bool>,
    /// 继承环境变量的白名单。`None` 保持旧行为（完整继承）；`Some` 时只继承
    /// [`StdioEnvPolicy`] 允许且非敏感的变量，再叠加 `settings_env` 和 `env`。
    ///
    /// MCP 默认传输会设置 `Some(StdioEnvPolicy::default())`，避免把宿主进程的
    /// `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` 泄漏给第三方 MCP 服务器。
    pub env_policy: Option<StdioEnvPolicy>,
    /// `"pipe"`（默认）或 `"inherit"`。
    pub stderr: Option<StdioStderrMode>,
    /// 收到原始 stderr chunk 时回调（解码为 UTF-8，见模块文档）。
    pub on_stderr: Option<StdioStderrListener>,
    /// 单条消息的字节上限（默认 [`DEFAULT_STDIO_MAX_LINE_BYTES`] = 8 MiB，不含 `\n`，
    /// 含可能存在的尾随 `\r`）。
    ///
    /// 按**原始行字节**计数；`0` 表示任何长度大于 0 的行都超限。超限行被整行丢弃并发
    /// error 事件，传输继续读下一行。
    pub max_message_bytes: Option<usize>,
    /// stderr 尾部缓冲上限（默认 64 KiB）。
    ///
    /// `0` 表示不截断：尾部缓冲会随 stderr 持续增长（见 `handle_stderr`）。
    pub max_stderr_bytes: Option<usize>,
    /// SIGTERM 之后等待子进程退出的时间（默认 2000 ms）。
    ///
    /// 自关闭 stdin 起算，SIGKILL 的总等待时间最多为 `2_147_483_647` ms（含 SIGTERM 前的等待）。
    pub close_timeout_ms: Option<u64>,
    /// stdio 子进程的沙箱。`None` 时保持原有行为（直接 spawn，不隔离）。
    ///
    /// 会话层把与 bash/execute_bash 相同的 `SandboxManager` 传进来：`spawn_child` 先调用
    /// `ExecutionPolicy::resolve("mcp", McpProcess)`，拒绝时不创建进程；后端不可用时
    /// `SandboxManager::spawn` 返回 `Unavailable`，调用方必须当成 transport 启动失败，
    /// **不能**回退到无沙箱 spawn。
    pub sandbox: Option<Arc<SandboxManager>>,
}

impl StdioTransportOptions {
    /// 只指定命令的选项（其余取默认）。
    pub fn new(command: impl Into<String>) -> Self {
        StdioTransportOptions {
            command: command.into(),
            args: None,
            cwd: None,
            env: None,
            settings_env: IndexMap::new(),
            inherit_env: None,
            env_policy: None,
            stderr: None,
            on_stderr: None,
            max_message_bytes: None,
            max_stderr_bytes: None,
            close_timeout_ms: None,
            sandbox: None,
        }
    }

    /// `Object.freeze({ ...options, args: options.args ? [...options.args] : undefined })`。
    fn frozen(&self) -> Self {
        StdioTransportOptions {
            command: self.command.clone(),
            args: self.args.clone(),
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            settings_env: self.settings_env.clone(),
            inherit_env: self.inherit_env,
            env_policy: self.env_policy.clone(),
            stderr: self.stderr,
            on_stderr: self.on_stderr.clone(),
            max_message_bytes: self.max_message_bytes,
            max_stderr_bytes: self.max_stderr_bytes,
            close_timeout_ms: self.close_timeout_ms,
            sandbox: self.sandbox.clone(),
        }
    }
}

impl std::fmt::Debug for StdioTransportOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StdioTransportOptions")
            .field("command", &self.command)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_count", &self.env.as_ref().map(IndexMap::len))
            .field("settings_env_count", &self.settings_env.len())
            .field("inherit_env", &self.inherit_env)
            .field("env_policy", &self.env_policy)
            .field("stderr", &self.stderr)
            .field("on_stderr", &self.on_stderr.as_ref().map(|_| "<callback>"))
            .field("max_message_bytes", &self.max_message_bytes)
            .field("max_stderr_bytes", &self.max_stderr_bytes)
            .field("close_timeout_ms", &self.close_timeout_ms)
            .field("sandbox", &self.sandbox.is_some())
            .finish()
    }
}

/// 继承环境按策略过滤，随后依次应用会话设置与服务器覆盖。
fn computed_env(options: &StdioTransportOptions) -> IndexMap<String, String> {
    let mut overrides = options.settings_env.clone();
    overrides.retain(|key, _| {
        !SESSION_ENV_NAMES
            .iter()
            .any(|name| key.eq_ignore_ascii_case(name))
    });
    if let Some(explicit) = &options.env {
        overrides.extend(explicit.clone());
    }
    if options.inherit_env == Some(false) {
        return overrides;
    }
    let parent = kiana_sandbox::env_policy::process_env();
    if let Some(policy) = &options.env_policy {
        return sanitized_env(parent, &overrides, policy);
    }
    let mut env: IndexMap<String, String> = parent.collect();
    env.extend(overrides);
    env
}

/// `crossSpawn(command, args ?? [], { cwd, env, stdio, windowsHide: true, detached })`
/// 对应的 [`Command`]（`spawn` 之前的部分）。
///
/// 空字符串的 `cwd` 在 Node 里等同于"不传"（`spawn(..., {cwd: ""})` 在父进程当前目录里运行子
/// 进程，已实测），而 `Command::current_dir("")` 会 ENOENT。这里把空路径当作 `None`。
fn build_command(options: &StdioTransportOptions) -> Command {
    let args = options.args.as_deref().unwrap_or(&[]);
    configure_command(&options.command, args, options)
}

/// 组装 `program` + `args`，其余选项（cwd/env/stdio/进程组）取自 `options`。
#[expect(
    clippy::disallowed_methods,
    reason = "kiana-mcp 不依赖 kiana-core；stdio 传输需保留环境过滤与参数语义"
)]
fn configure_command(program: &str, args: &[String], options: &StdioTransportOptions) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    if let Some(cwd) = &options.cwd
        && !cwd.as_os_str().is_empty()
    {
        command.current_dir(cwd);
    }
    // 先清空再整体写入 `computed_env`。`inherit_env = false` 时只写会话和服务器设置。
    command.env_clear();
    command.envs(computed_env(options));
    command.stdin(std::process::Stdio::piped());
    command.stdout(std::process::Stdio::piped());
    match options.stderr.unwrap_or_default() {
        StdioStderrMode::Inherit => {
            command.stderr(std::process::Stdio::inherit());
        }
        StdioStderrMode::Pipe => {
            command.stderr(std::process::Stdio::piped());
        }
    }
    // 不随 `Child` 句柄 drop 杀进程：子进程只由关闭阶梯显式发信号（进程正常退出时另有
    // `atexit` 钩子兜底）；句柄本身被移进 wait 任务，会一直活到 `wait()` 返回。
    command.kill_on_drop(false);
    // `detached: USE_PROCESS_GROUPS`：自建会话/进程组，关闭时可以杀掉服务器派生的子进程。
    #[cfg(unix)]
    if USE_PROCESS_GROUPS {
        #[cfg(target_os = "linux")]
        let parent_pid = std::process::id() as libc::pid_t;
        // SAFETY: `setsid`/`prctl`/`getppid` are async-signal-safe (`pre_exec` requirements);
        // failures return the errno to spawn, matching Node's detached branch.
        unsafe {
            command.as_std_mut().pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                }
                Ok(())
            });
        }
    }
    command
}

/// spawn 子进程；失败时返回 `(Node 的错误, 是否为异步错误)`（见 [`spawn_error`]）。
///
/// `ENOEXEC` 特例：`execvp` 失败于 `ENOEXEC` 时，POSIX 的 shell-script 兼容行为是改用
/// `/bin/sh <file> <args...>` 重试，Node（经 libuv）因此能运行没有 shebang 的可执行脚本
/// （已实测：Node 里 `$0` 是脚本路径、`$@` 是原参数）。`std::process::Command` 不做这个重试，
/// 这里显式补上。
fn spawn_child(
    options: &StdioTransportOptions,
) -> Result<tokio::process::Child, (McpTransportError, bool)> {
    if let Some(sandbox) = &options.sandbox {
        return spawn_sandboxed_child(sandbox, options);
    }
    match build_command(options).spawn() {
        Ok(child) => Ok(child),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ENOEXEC) => {
            let args = options.args.as_deref().unwrap_or(&[]);
            match configure_command("/bin/sh", &[], options)
                .arg(&options.command)
                .args(args)
                .spawn()
            {
                Ok(child) => Ok(child),
                Err(error) => Err(spawn_error(&options.command, &error)),
            }
        }
        Err(error) => Err(spawn_error(&options.command, &error)),
    }
}

/// 沙箱路径：先 `ExecutionPolicy::resolve("mcp", McpProcess)`，再
/// `SandboxManager::spawn`。
///
/// MCP 是长生命周期服务器，使用 `spawn` 而不是 `spawn_relayed`：relay 的
/// `Unconfirmed` 语义是给一次性命令设计的，传输自己负责关闭阶梯与进程组。
/// 后端不可用时错误原样返回，调用方把它当作 transport 启动失败（不会回退到无沙箱）。
fn spawn_sandboxed_child(
    sandbox: &Arc<SandboxManager>,
    options: &StdioTransportOptions,
) -> Result<tokio::process::Child, (McpTransportError, bool)> {
    let args = options.args.clone().unwrap_or_default();
    let policy = sandbox.execution_policy();
    if let SandboxDecision::Deny(denial) = policy.resolve(
        "mcp",
        &ToolInput::McpProcess {
            program: &options.command,
            args: &args,
        },
    ) {
        return Err((McpTransportError::new(denial.message()), false));
    }
    let spawn_options = SandboxSpawnOptions {
        cwd: options.cwd.clone(),
        stdin: SandboxStdioMode::Pipe,
        stdout: SandboxStdioMode::Pipe,
        stderr: match options.stderr.unwrap_or_default() {
            StdioStderrMode::Inherit => SandboxStdioMode::Inherit,
            StdioStderrMode::Pipe => SandboxStdioMode::Pipe,
        },
        // 与 `configure_command` 的 `USE_PROCESS_GROUPS` 等价：关闭时按进程组发信号。
        detached: USE_PROCESS_GROUPS,
        windows_hide: false,
        env: Some(
            computed_env(options)
                .into_iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                .collect(),
        ),
        // MCP 传输不参与 W3C trace 上下文注入（由调用方按需扩展）。
        ..SandboxSpawnOptions::default()
    };
    match sandbox.spawn(&options.command, &args, &spawn_options) {
        Ok(child) => Ok(child),
        #[cfg(unix)]
        Err(kiana_sandbox::SandboxError::Spawn(error))
            if error.raw_os_error() == Some(libc::ENOEXEC) =>
        {
            // 与无沙箱路径的 ENOEXEC 兼容行为一致：改用 /bin/sh 执行脚本。
            let mut shell_args = Vec::with_capacity(args.len() + 1);
            shell_args.push(options.command.clone());
            shell_args.extend(args);
            sandbox
                .spawn("/bin/sh", &shell_args, &spawn_options)
                .map_err(|error| (McpTransportError::new(error.to_string()), false))
        }
        // A direct backend can report ENOENT at spawn. Keep the same actionable
        // error and close event as stdio while preserving policy and backend failures.
        Err(kiana_sandbox::SandboxError::Spawn(error)) => {
            Err(spawn_error(&options.command, &error))
        }
        Err(error) => Err((McpTransportError::new(error.to_string()), false)),
    }
}

// ---------------------------------------------------------------------------
// Node 的系统错误（ErrnoException）与 spawn 参数校验（TypeError）
// ---------------------------------------------------------------------------

/// `util.getSystemErrorName(errno)` 的等价物（libuv 的 errno → `Exxx` 码表）。
///
/// Node 的 `ErrnoException` 用这张表把 `error.code` 与消息里的码都填成 `ENOENT` 这类名字；
/// 未命中的 errno 退化为 `UNKNOWN`（`uvErrmapGet` 未命中时取 `['UNKNOWN','unknown error']`）。
/// 这里列出 spawn/写管道可能遇到的常见项；表外的罕见 errno 与 Node 对未映射 errno 的行为一致。
#[cfg(unix)]
fn node_errno_code(errno: i32) -> &'static str {
    match errno {
        libc::E2BIG => "E2BIG",
        libc::EACCES => "EACCES",
        libc::EADDRINUSE => "EADDRINUSE",
        libc::EADDRNOTAVAIL => "EADDRNOTAVAIL",
        libc::EAFNOSUPPORT => "EAFNOSUPPORT",
        libc::EAGAIN => "EAGAIN",
        libc::EALREADY => "EALREADY",
        libc::EBADF => "EBADF",
        libc::EBUSY => "EBUSY",
        libc::ECANCELED => "ECANCELED",
        libc::ECHILD => "ECHILD",
        libc::ECONNABORTED => "ECONNABORTED",
        libc::ECONNREFUSED => "ECONNREFUSED",
        libc::ECONNRESET => "ECONNRESET",
        libc::EDESTADDRREQ => "EDESTADDRREQ",
        libc::EDOM => "EDOM",
        libc::EDQUOT => "EDQUOT",
        libc::EEXIST => "EEXIST",
        libc::EFAULT => "EFAULT",
        libc::EFBIG => "EFBIG",
        libc::EHOSTUNREACH => "EHOSTUNREACH",
        libc::EIDRM => "EIDRM",
        libc::EILSEQ => "EILSEQ",
        libc::EINPROGRESS => "EINPROGRESS",
        libc::EINTR => "EINTR",
        libc::EINVAL => "EINVAL",
        libc::EIO => "EIO",
        libc::EISCONN => "EISCONN",
        libc::EISDIR => "EISDIR",
        libc::ELOOP => "ELOOP",
        libc::EMFILE => "EMFILE",
        libc::EMLINK => "EMLINK",
        libc::EMSGSIZE => "EMSGSIZE",
        libc::ENAMETOOLONG => "ENAMETOOLONG",
        libc::ENETDOWN => "ENETDOWN",
        libc::ENETRESET => "ENETRESET",
        libc::ENETUNREACH => "ENETUNREACH",
        libc::ENFILE => "ENFILE",
        libc::ENOBUFS => "ENOBUFS",
        libc::ENODEV => "ENODEV",
        libc::ENOENT => "ENOENT",
        libc::ENOEXEC => "ENOEXEC",
        libc::ENOLCK => "ENOLCK",
        libc::ENOMEM => "ENOMEM",
        libc::ENOSPC => "ENOSPC",
        libc::ENOSYS => "ENOSYS",
        libc::ENOTCONN => "ENOTCONN",
        libc::ENOTDIR => "ENOTDIR",
        libc::ENOTEMPTY => "ENOTEMPTY",
        libc::ENOTSOCK => "ENOTSOCK",
        libc::ENOTSUP => "ENOTSUP",
        libc::ENOTTY => "ENOTTY",
        libc::ENXIO => "ENXIO",
        libc::EOVERFLOW => "EOVERFLOW",
        libc::EPERM => "EPERM",
        libc::EPIPE => "EPIPE",
        libc::EPROTO => "EPROTO",
        libc::EPROTONOSUPPORT => "EPROTONOSUPPORT",
        libc::EPROTOTYPE => "EPROTOTYPE",
        libc::ERANGE => "ERANGE",
        libc::EROFS => "EROFS",
        libc::ESPIPE => "ESPIPE",
        libc::ESRCH => "ESRCH",
        libc::ETIMEDOUT => "ETIMEDOUT",
        libc::ETXTBSY => "ETXTBSY",
        libc::EXDEV => "EXDEV",
        // macOS 上 EOPNOTSUPP(102) 与 ENOTSUP(45) 是不同的 errno（Linux 上两者相同）。
        #[cfg(target_os = "macos")]
        libc::EOPNOTSUPP => "EOPNOTSUPP",
        _ => "UNKNOWN",
    }
}

/// 非 Unix：没有 errno 码表，退回 [`io::ErrorKind`]（Windows 分支只要求编译通过；CI 目标是
/// linux + macOS）。
#[cfg(not(unix))]
fn io_error_code(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::BrokenPipe => "EPIPE",
        io::ErrorKind::ConnectionReset => "ECONNRESET",
        io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        io::ErrorKind::NotADirectory => "ENOTDIR",
        io::ErrorKind::IsADirectory => "EISDIR",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::InvalidInput => "EINVAL",
        _ => "UNKNOWN",
    }
}

/// `error.code`（`util.getSystemErrorName(errno)`）。
#[cfg(unix)]
fn error_code(error: &io::Error) -> &'static str {
    match error.raw_os_error() {
        Some(errno) => node_errno_code(errno),
        None => "UNKNOWN",
    }
}

/// `error.code`（非 Unix：按 [`io::ErrorKind`] 映射）。
#[cfg(not(unix))]
fn error_code(error: &io::Error) -> &'static str {
    io_error_code(error)
}

fn write_error(error: &io::Error) -> McpTransportError {
    let code = error_code(error);
    let reason = if code == "EPIPE" {
        "The local MCP server closed its input."
    } else {
        "Writing to the local MCP server failed."
    };
    McpTransportError::with_code(
        format!(
            "{reason} Kiana could not send a request over stdio. Check the server logs and reconnect."
        ),
        code,
    )
}

/// 返回启动错误，并标明对应的失败类型是否仍需触发关闭事件。
fn spawn_error(command: &str, error: &io::Error) -> (McpTransportError, bool) {
    let code = error_code(error);
    let emitted = matches!(code, "ENOENT" | "EACCES" | "EAGAIN" | "EMFILE" | "ENFILE");
    let (reason, action) = match code {
        "ENOENT" => (
            "The executable or a required path could not be found.",
            "Install the executable, add it to PATH or use its absolute path, and verify the working directory.",
        ),
        "EACCES" | "EPERM" => (
            "Permission to launch the executable was denied.",
            "Check that the executable and its directory grant the required permissions.",
        ),
        "E2BIG" => (
            "The arguments and environment exceed the operating system limit.",
            "Shorten the arguments or remove unnecessary environment entries.",
        ),
        "EAGAIN" | "EMFILE" | "ENFILE" => (
            "The operating system could not allocate resources for a new process.",
            "Close unused processes or files and retry.",
        ),
        "ENAMETOOLONG" | "ENOTDIR" | "ELOOP" => (
            "A path used to launch the executable could not be resolved.",
            "Check the command path and the configured working directory.",
        ),
        _ => (
            "The operating system could not launch the executable.",
            "Check that the command runs from the configured working directory.",
        ),
    };
    let message =
        format!("{reason} The local MCP server is configured to run {command:?}. {action}");
    (McpTransportError::with_code(message, code), emitted)
}

fn null_spawn_value(field: &str) -> McpTransportError {
    McpTransportError::type_error_with_code(
        format!(
            "A null byte prevents the local MCP server from starting. The {field} setting contains a null byte. Remove it from the server configuration and retry."
        ),
        "ERR_INVALID_ARG_VALUE",
    )
}

/// 同步校验启动参数。参数无效时 `start()` 直接返回错误，后续 `close()` 只发一次关闭事件。
fn validate_spawn_arguments(options: &StdioTransportOptions) -> Result<(), McpTransportError> {
    if options.command.contains('\0') {
        return Err(null_spawn_value("command"));
    }
    if options.command.is_empty() {
        return Err(McpTransportError::type_error_with_code(
            "No executable was specified for the local MCP server. The command setting is empty. Set command to an executable name or absolute path.",
            "ERR_INVALID_ARG_VALUE",
        ));
    }
    if let Some(args) = &options.args {
        for (index, arg) in args.iter().enumerate() {
            if arg.contains('\0') {
                return Err(null_spawn_value(&format!("args[{index}]")));
            }
        }
    }
    if options
        .cwd
        .as_ref()
        .is_some_and(|cwd| cwd.to_string_lossy().contains('\0'))
    {
        return Err(null_spawn_value("cwd"));
    }
    if let Some(env) = &options.env {
        for (key, value) in env {
            if key.contains('\0') {
                return Err(null_spawn_value("environment variable name"));
            }
            if value.contains('\0') {
                return Err(null_spawn_value(&format!("env[{key:?}]")));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 内部状态
// ---------------------------------------------------------------------------

/// stdin 流内部缓冲里的一项工作（Node 的 `stdin.write` 把数据交给流之后返回）。
enum StdinJob {
    /// 写入整段载荷；ack 报告 `stdin.write` 的回调结果。
    Write(Vec<u8>, oneshot::Sender<Result<(), io::Error>>),
    /// `stdin.end()`：冲刷已排队的写入并关闭写端。
    End,
}

/// 子进程 stdin 的写端 + Node `Writable` 流式的内部缓冲。
///
/// Node 的 `stdin.write(payload, cb)` 在流空闲时**同步**调用 `write(2)`：成功就立刻回调，
/// 失败（例如 EPIPE）会当场 `destroy()` 流（`writable === false`），因此同一 tick 里随后的
/// `send()` 会在 `stdin?.writable` 检查处抛 `McpConnectionClosedError`。管道写满时数据进入流的
/// 内部缓冲，回调稍后触发；此时若管道断开，**所有**已进入缓冲的写入都以同一个错误失败，而流
/// 只发**一个** `error` 事件（已用 TS 参考实现实测）。
///
/// 这里用"能拿到写端锁就同步写、拿不到（或队列非空）就排队"复刻这两条路径。
struct StdinPipe {
    /// 写端（`None` = 已 `end()` 或失败后丢弃）。
    slot: tokio::sync::Mutex<Option<ChildStdin>>,
    /// 内部缓冲队列（FIFO）。
    queue: Mutex<VecDeque<StdinJob>>,
    /// 叫醒写任务。
    notify: tokio::sync::Notify,
    /// Node 的 `stream.writable`：`end()`、子进程退出、写失败后都变 `false`；此后的
    /// `send()` 直接抛 `McpConnectionClosedError`，不再碰管道。
    writable: AtomicBool,
}

impl StdinPipe {
    fn new(stdin: ChildStdin) -> Self {
        StdinPipe {
            slot: tokio::sync::Mutex::new(Some(stdin)),
            queue: Mutex::new(VecDeque::new()),
            notify: tokio::sync::Notify::new(),
            writable: AtomicBool::new(true),
        }
    }

    fn is_writable(&self) -> bool {
        self.writable.load(Ordering::SeqCst)
    }

    /// Node 的 `stream.destroy()` / `stream.end()`：`writable === false`。
    fn close_write(&self) {
        self.writable.store(false, Ordering::SeqCst);
    }

    fn queue_is_empty(&self) -> bool {
        match self.queue.lock() {
            Ok(queue) => queue.is_empty(),
            Err(poisoned) => poisoned.into_inner().is_empty(),
        }
    }

    fn push(&self, job: StdinJob) {
        match self.queue.lock() {
            Ok(mut queue) => queue.push_back(job),
            Err(poisoned) => poisoned.into_inner().push_back(job),
        }
        self.notify.notify_one();
    }

    fn pop(&self) -> Option<StdinJob> {
        match self.queue.lock() {
            Ok(mut queue) => queue.pop_front(),
            Err(poisoned) => poisoned.into_inner().pop_front(),
        }
    }

    /// 把写入放进内部缓冲，返回"回调"的接收端。
    ///
    /// 调用方若持有写端锁，**必须先 push 再释放**：否则另一笔同时到来的写入会拿到锁、看到空
    /// 队列而插队同步写，打乱线上的字节顺序（Node 的 `send()` 到 `write()` 全是同步执行，
    /// 同一 tick 内不存在这种交错）。
    fn buffer(&self, payload: Vec<u8>) -> StdinSubmit {
        let (acknowledgement, result) = oneshot::channel();
        self.push(StdinJob::Write(payload, acknowledgement));
        StdinSubmit::Buffered(result)
    }

    /// `stdin.write(payload, cb)`：空闲流上同步 `write(2)`，否则进入内部缓冲。
    fn submit(&self, payload: Vec<u8>) -> StdinSubmit {
        if !self.is_writable() {
            return StdinSubmit::Closed;
        }
        let mut slot = match self.slot.try_lock() {
            Ok(slot) => slot,
            // 写任务正持有写端（流里已有一笔进行中的写入）：Node 会把数据缓冲起来。
            Err(_) => return self.buffer(payload),
        };
        if slot.is_none() {
            // 写任务已经结束（处理过 `End` 或写失败后丢掉了写端）：流不可写，按 closed 处理。
            return StdinSubmit::Closed;
        }
        if !self.queue_is_empty() {
            // 已有缓冲：FIFO 追加（Node 不会插队写）。
            return self.buffer(payload);
        }
        let stdin = slot.as_mut().expect("checked above");
        match try_inline_write(stdin, &payload) {
            InlineWrite::Done => StdinSubmit::Written,
            InlineWrite::Buffered(written) => {
                let mut payload = payload;
                // 已经写进内核的前缀丢掉，剩余字节进入内部缓冲。
                let rest = payload.split_off(written);
                self.buffer(rest)
            }
            InlineWrite::Failed(error) => {
                // Node 在写失败时 destroy 流：丢掉写端（关闭 fd），之后一律 closed。
                *slot = None;
                StdinSubmit::Failed(error)
            }
        }
    }

    /// 丢弃队列里剩下的写入：每一项都以 `error` 失败（Node 断流时对已缓冲写入的处理）。
    fn fail_pending(&self, error: &io::Error) {
        while let Some(job) = self.pop() {
            if let StdinJob::Write(_, acknowledgement) = job {
                let _ = acknowledgement.send(Err(clone_io_error(error)));
            }
        }
    }
}

/// 一次 `stdin.write(payload, cb)` 的结果。
enum StdinSubmit {
    /// 整段载荷已在当前调用里同步写进内核。
    Written,
    /// 载荷（或剩余部分）进入内部缓冲；接收端报告 `write` 回调的结果。
    Buffered(oneshot::Receiver<Result<(), io::Error>>),
    /// `stdin.writable === false`：`send` 抛 `McpConnectionClosedError`。
    Closed,
    /// 同步写失败（流已被 destroy），错误就是 `write` 回调的错误。
    Failed(io::Error),
}

/// 同步 `write(2)` 的结果。
enum InlineWrite {
    /// 整段载荷都交给了内核。
    Done,
    /// 只写进了前 `usize` 个字节（管道写满 / `EAGAIN`），剩余部分进入内部缓冲。
    Buffered(usize),
    /// 写失败（`EPIPE` 等）。
    Failed(io::Error),
}

/// 复刻 Node 在空闲流上的一次同步 `write(2)`。
///
/// tokio 已把子进程管道设成非阻塞，[`AsyncWrite::poll_write`] 恰好是"试写一次"：
/// `Ready(Ok(n))` 是 `write(2)` 的返回值，`Pending` 就是 `EAGAIN`（此后再靠写任务等待可写）。
/// noop waker 只用于这一次轮询；真正等待可写的是 [`run_stdin_writer`]。
fn try_inline_write(stdin: &mut ChildStdin, payload: &[u8]) -> InlineWrite {
    let mut context = Context::from_waker(Waker::noop());
    match Pin::new(stdin).poll_write(&mut context, payload) {
        Poll::Pending => InlineWrite::Buffered(0),
        Poll::Ready(Ok(written)) if written >= payload.len() => InlineWrite::Done,
        Poll::Ready(Ok(written)) => InlineWrite::Buffered(written),
        Poll::Ready(Err(error)) => InlineWrite::Failed(error),
    }
}

/// `io::Error` 的克隆（同一个 errno，文本一致）。
fn clone_io_error(error: &io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(errno) => io::Error::from_raw_os_error(errno),
        None => io::Error::new(error.kind(), error.to_string()),
    }
}

/// 解析 `handleStdout` 得到的、待派发的事件（按出现顺序）。
enum StdoutOutput {
    /// 通过 JSON-RPC 形状校验、可以直接交给 `emit_message` 的消息。
    Message(Value),
    /// 超限、JSON 语法错误或 JSON-RPC 形状不合法；交给 `emit_error`。
    Error(McpTransportError),
}

/// 传输的可变状态（互斥保护）。
///
/// 不变式：所有字段都由同一把锁保护；更新只在临界区内完成，监听器一律在锁外调用
/// （`handle_stdout` 先把事件收集到 `Vec`，解锁后再派发），所以监听器里回调 `send`/`close`
/// 不会在同一线程上重入这把锁。
struct State {
    /// `start()` 已被调用过。**在 spawn 之前**置位，因此 spawn/参数校验失败后仍为 true，
    /// 再次 `start()` 会报 already started。
    started: bool,
    /// `close()` 已进入关闭流程（幂等标记）；之后的 `send` 报连接已关闭。`start` 只在
    /// **从未启动过**时报连接已关闭：已启动过的传输（包括参数校验/spawn 失败后 `started`
    /// 已置为 true 的）会先命中 `started` 检查，返回 `MCP stdio transport already started`，
    /// 因为 `start_impl` 先查 `started`、再查 `closed`。
    closed: bool,
    /// 子进程 pid（`child` 存在时才有；TS 的 `this.child?.pid`）。
    pid: Option<u32>,
    /// 进程组可以在直接子进程退出后继续持有管道，保留至关闭清理完成。
    process_group_id: Option<i32>,
    /// 子进程 `close` 事件的处理已排定但还没跑（spawn 失败时 Node 也会在下一个 tick 触发 `close`）。
    close_pending: bool,
    /// stdin 写端（`None` = 不可写：`end()` 之后、写失败之后、或子进程已退出）。
    stdin: Option<Arc<StdinPipe>>,
    /// 未按行切分的 stdout 原始字节。
    stdout_buffer: Vec<u8>,
    discarding_oversized_line: bool,
    /// stderr 尾部（UTF-8 字符边界安全的有界缓冲）。
    stderr_tail: diagnostics::StderrTail,
    /// 子进程退出码（若正常退出）。
    exit_code: Option<i32>,
    /// 子进程终止信号（Unix 下若被信号杀死）。
    exit_signal: Option<i32>,
}

/// 传输共享状态。任务（stdout/stderr 读取、子进程等待）与传输对象都持有它。
struct Inner {
    options: StdioTransportOptions,
    events: TransportEvents,
    state: Mutex<State>,
    /// 子进程 `close` 事件已处理（`watch` 是电平触发的，订阅方不会错过）。
    child_closed: watch::Sender<bool>,
    stop_output: CancellationToken,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        match self.state.lock() {
            Ok(state) => state,
            // 监听器 panic 不会发生在持锁期间（派发前先解锁），但仍不让一次 panic 毒化整个传输。
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// `handleStdout(chunk)`（§15.4）：切行、解析、派发；锁内收集、锁外派发，监听器因此可以安全地回调 `send`/`close`。
    fn handle_stdout(&self, chunk: &[u8]) {
        let max_message_bytes = self
            .options
            .max_message_bytes
            .unwrap_or(DEFAULT_STDIO_MAX_LINE_BYTES);
        let mut outputs: Vec<StdoutOutput> = Vec::new();
        {
            let mut state = self.lock();
            for fragment in chunk.split_inclusive(|byte| *byte == b'\n') {
                let (bytes, complete) = match fragment.strip_suffix(b"\n") {
                    Some(bytes) => (bytes, true),
                    None => (fragment, false),
                };
                if state.discarding_oversized_line {
                    state.discarding_oversized_line = !complete;
                    continue;
                }
                if bytes.len() > max_message_bytes - state.stdout_buffer.len() {
                    let (error, synthetic_response) = diagnostics::oversized_stdout(
                        &state.stdout_buffer,
                        bytes,
                        max_message_bytes,
                    );
                    state.stdout_buffer.clear();
                    state.discarding_oversized_line = !complete;
                    outputs.push(StdoutOutput::Error(error));
                    if let Some(response) = synthetic_response {
                        outputs.push(StdoutOutput::Message(response));
                    }
                    continue;
                }
                state.stdout_buffer.extend_from_slice(bytes);
                if complete {
                    outputs.extend(Self::parse_stdout_line(&state.stdout_buffer));
                    state.stdout_buffer.clear();
                }
            }
        }
        self.dispatch_stdout(outputs);
    }

    fn parse_stdout_line(line: &[u8]) -> Option<StdoutOutput> {
        // 只剥一个尾随 CR，允许合法 JSON 字符串中的 UTF-8 替换字符。
        let text = String::from_utf8_lossy(line);
        let text = text.strip_suffix('\r').unwrap_or(&text);
        if kiana_json::js_string::js_trim(text).is_empty() {
            return None;
        }
        Some(match kiana_json::js_parse::parse(text) {
            Ok(value) => match parse_json_rpc_message_value(&value) {
                Ok(message) => StdoutOutput::Message(message),
                Err(error) => StdoutOutput::Error(error.into()),
            },
            Err(_) => StdoutOutput::Error(diagnostics::invalid_stdout_json(text)),
        })
    }

    /// 派发 `handleStdout` 的事件（锁外；监听器可以安全地回调 `send`/`close`）。
    fn dispatch_stdout(&self, outputs: Vec<StdoutOutput>) {
        for output in outputs {
            match output {
                StdoutOutput::Message(message) => {
                    // TS：`try { emitMessage(...) } catch (e) { emitError(e) }`。
                    if let Err(error) = self.events.emit_message(&message) {
                        let _ = self.events.emit_error(&error);
                    }
                }
                StdoutOutput::Error(error) => {
                    // error listener 再抛时 TS 会冲出 data 回调（未捕获异常）；读取任务无处可抛，丢弃。
                    let _ = self.events.emit_error(&error);
                }
            }
        }
    }

    /// `handleStderr(chunk)`（§15.5）：按 UTF-8 字符边界截断与解码，避免多字节中文被劈裂成 U+FFFD。
    fn handle_stderr(&self, chunk: &[u8]) {
        let text = self
            .lock()
            .stderr_tail
            .push(chunk, self.options.max_stderr_bytes);
        // 回调在锁外执行，因此回调里可以安全地再调用 `stderr()`/`pid()`；它在读取任务里
        // 同步运行，回调阻塞多久，后续 stderr chunk 的读取就被推迟多久。
        if !text.is_empty()
            && let Some(on_stderr) = &self.options.on_stderr
        {
            on_stderr(&text);
        }
    }

    /// 子进程 `close`：冲刷尾随 stderr、残留缓冲报错 → 清缓冲 → `emitClose()`（§15.1）。
    fn handle_child_close(&self) {
        let _cleanup = process::ChildClose(self);
        let (incomplete, stdin, trailing_stderr) = {
            let mut state = self.lock();
            state.pid = None;
            let stdin = state.stdin.take();
            let leftover = String::from_utf8_lossy(&state.stdout_buffer);
            let incomplete = !kiana_json::js_string::js_trim(&leftover).is_empty();
            state.stdout_buffer.clear();
            state.discarding_oversized_line = false;
            let trailing_stderr = state.stderr_tail.finish(self.options.max_stderr_bytes);
            (incomplete, stdin, trailing_stderr)
        };
        if !trailing_stderr.is_empty()
            && let Some(on_stderr) = &self.options.on_stderr
        {
            on_stderr(&trailing_stderr);
        }
        // `child.stdin` 随 child 一起消失：之后的 `send()` 抛 `McpConnectionClosedError`。
        if let Some(stdin) = stdin {
            stdin.close_write();
        }
        if incomplete {
            let _ = self.events.emit_error(&McpTransportError::new(
                "MCP stdio server closed with an incomplete JSON-RPC message",
            ));
        }
        let _ = self.events.emit_close();
    }

    /// `child.stdin?.end()`（同时让后续 `send` 走 `McpConnectionClosedError`）。
    fn end_stdin(&self) {
        let stdin = {
            let mut state = self.lock();
            state.stdin.take()
        };
        if let Some(stdin) = stdin {
            // `end()` 让 `writable` 立刻变 `false`；已排队的写入先冲刷，然后关闭写端。
            stdin.close_write();
            stdin.push(StdinJob::End);
        }
    }

    /// stdin 写失败：Node 的流发出一个 `error` 事件并 `destroy()`（`writable === false`）。
    ///
    /// 已缓冲的写入全部以同一个错误失败，但流只发**一个** `error` 事件（TS 实测：同一 tick 里
    /// 的多个 `send()` 只有第一个报 `write EPIPE`，其余抛 `McpConnectionClosedError`；缓冲中的
    /// 大块写入则一起以 `EPIPE` 失败、只发一个事件）。事件本身受 `closed` 抑制（TS 的
    /// `stdin.on("error")` 处理器里带 `!this.closed` 守卫）。
    fn report_stdin_failure(&self, pipe: &Arc<StdinPipe>, error: &io::Error) {
        pipe.close_write();
        {
            let mut state = self.lock();
            // 关闭流程可能已经取走这个写端，只在共享状态仍登记本写端时清空。
            if state
                .stdin
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, pipe))
            {
                state.stdin = None;
            }
        }
        pipe.fail_pending(error);
        if !self.is_closed() {
            let _ = self.events.emit_error(&write_error(error));
        }
    }
}

// ---------------------------------------------------------------------------
// StdioTransport
// ---------------------------------------------------------------------------

/// `StdioTransport`（§15）：用子进程的 stdin/stdout 承载 JSON-RPC 的 `McpTransport`。
///
/// `Arc` 共享（clonable）：`start`/`send`/`close` 都取 `&self`，与 [`McpTransport`] 一致。
/// 克隆共享同一份 `Inner`，因此连接状态、监听器与缓冲都不独立：任一 clone 调用 `close()`
/// 之后，其他 clone 的 `send()` 同样会报连接已关闭。
///
/// TS: `transports/stdio.ts#StdioTransport`
#[derive(Clone)]
pub struct StdioTransport {
    inner: Arc<Inner>,
}

impl StdioTransport {
    /// `new StdioTransport(options)`：冻结选项（克隆 `args`/`env`）。
    ///
    /// 构造不 spawn 子进程；`start()` 才创建它。因此可以在 `start()` 之前注册监听器。
    pub fn new(options: StdioTransportOptions) -> Self {
        let (child_closed, _) = watch::channel(false);
        StdioTransport {
            inner: Arc::new(Inner {
                options: options.frozen(),
                events: TransportEvents::new(),
                state: Mutex::new(State {
                    started: false,
                    closed: false,
                    pid: None,
                    process_group_id: None,
                    close_pending: false,
                    stdin: None,
                    stdout_buffer: Vec::new(),
                    discarding_oversized_line: false,
                    stderr_tail: diagnostics::StderrTail::default(),
                    exit_code: None,
                    exit_signal: None,
                }),
                child_closed,
                stop_output: CancellationToken::new(),
            }),
        }
    }

    /// `readonly options`（冻结后的副本）。
    ///
    /// 这里拿不到可变引用；要换配置只能新建一个 transport。
    pub fn options(&self) -> &StdioTransportOptions {
        &self.inner.options
    }

    /// `get pid()`：子进程 pid；从未启动、spawn 失败、或子进程 `close` 事件处理之后为 `None`。
    ///
    /// 直接子进程被回收后返回 `None`，其进程组单独跟踪。
    pub fn pid(&self) -> Option<u32> {
        self.inner.lock().pid
    }

    /// `get stderr()`：stderr 尾部缓冲的 UTF-8 解码（按字符边界截断，避免产生 U+FFFD 乱码）。
    ///
    /// `stderr = "inherit"` 时没有管道读取，所以永远返回空串；`max_stderr_bytes = 0` 时返回全部已读内容。
    pub fn stderr(&self) -> String {
        self.inner.lock().stderr_tail.text()
    }

    /// 子进程退出码（尚未退出或因信号终止时为 `None`）。
    pub fn exit_code(&self) -> Option<i32> {
        self.inner.lock().exit_code
    }

    /// 子进程终止信号（Unix 下仅当被信号终止时有值）。
    pub fn exit_signal(&self) -> Option<i32> {
        self.inner.lock().exit_signal
    }

    /// `start()`（§15.1）。
    ///
    /// 重复调用返回 `MCP stdio transport already started`；`close()` 之后再调用时，从未启动过
    /// 的传输返回 `McpConnectionClosedError`，启动过的仍返回 already started（`started` 的检查
    /// 在 `closed` 之前）。
    ///
    /// TS 的 `start()` 在**任何 await 之前**就完成 `started = true`、`crossSpawn(...)` 与
    /// `this.child = child` 三步（stdio.ts:90-104），所以并发调用的 `close()` 只可能看到
    /// "还没有 child"（start 返回前）或"已有 child"（start 返回后）两种状态。Rust 侧把
    /// 状态检查、参数校验、spawn 与 child 发布全部放在**同一个互斥区**里（其间没有 `.await`），
    /// 复刻这一点：否则 `close()` 可能在 `started = true` 之后、`pid` 记录之前插进来，发出
    /// close 并返回，随后 spawn 出的子进程再也没有人杀（评审 finding #1）。
    async fn start_impl(&self) -> Result<(), McpTransportError> {
        let mut state = self.inner.lock();
        if state.started {
            return Err(McpTransportError::new(
                "MCP stdio transport already started",
            ));
        }
        if state.closed {
            return Err(McpError::connection_closed().into());
        }
        // `started = true` 在 spawn **之前**：spawn 失败也会留下 started。
        state.started = true;

        let options = &self.inner.options;
        // `crossSpawn` 先在 JS 层做参数校验（`TypeError` / `ERR_INVALID_ARG_VALUE`），失败时
        // 没有 child、没有 error/close 事件，`this.child` 保持 undefined。
        validate_spawn_arguments(options)?;

        let mut child = match spawn_child(options) {
            Ok(child) => child,
            Err((error, emitted)) => {
                if emitted {
                    // Node 在**异步** spawn 失败（ENOENT/EACCES/EAGAIN/EMFILE/ENFILE）时先触发
                    // `error`（start 的 promise reject），再在一个 tick 后触发 `exit`+`close`
                    // （清空 child 并 emitClose）。这里同样把 close 处理推迟到下一个任务；期间
                    // `close()` 不自己 emitClose（TS 的 `exitCode !== null` 分支只 end stdin）。
                    state.close_pending = true;
                    let inner = Arc::clone(&self.inner);
                    drop(state);
                    tokio::spawn(async move { inner.handle_child_close() });
                }
                // 同步抛出的 errno（E2BIG 等）没有 child、没有 close 事件——与 Node 的
                // `throw new ErrnoException(err, 'spawn')` 一致。
                return Err(error);
            }
        };

        let pid = child.id();
        let stdin = child.stdin.take();

        // 发布 child（pid + stdin 写入口）之后再解锁：`close()` 从这里开始就能走关闭阶梯，
        // 且 `stdin.end()` 一定作用在已发布的写入口上（TS 里 `this.child` 与 `child.stdin`
        // 是同一个同步赋值，不存在"close 先到、stdin 后装"的窗口）。
        let stdin_pipe = stdin.map(|stdin| Arc::new(StdinPipe::new(stdin)));
        state.pid = pid;
        state.process_group_id = process::register_process_group(&self.inner, pid);
        state.stdin = stdin_pipe.clone();
        drop(state);

        if let Some(stdin) = stdin_pipe {
            tokio::spawn(run_stdin_writer(Arc::clone(&self.inner), stdin));
        }
        tokio::spawn(process::monitor_child(Arc::clone(&self.inner), child));

        Ok(())
    }

    /// `send(message)`（§15.2）：载荷是 `JSON.stringify(message) + "\n"`，`signal` 被**完全**忽略。
    ///
    /// 未 `start()`、stdin 不可写（子进程已退出或已关闭）或已 `close()` 时返回
    /// `McpConnectionClosedError`；写失败返回 `` `write <CODE>` `` 并让流进入不可写状态。
    async fn send_impl(&self, message: Value) -> Result<(), McpTransportError> {
        let stdin = {
            let state = self.inner.lock();
            if !state.started || state.closed {
                return Err(McpError::connection_closed().into());
            }
            state.stdin.clone()
        };
        let Some(stdin) = stdin else {
            return Err(McpError::connection_closed().into());
        };
        let payload = format!("{}\n", kiana_json::js_object::stringify(&message)).into_bytes();
        match stdin.submit(payload) {
            // 空闲流上的 `write(2)` 一次写完全部载荷。
            StdinSubmit::Written => Ok(()),
            // 载荷进入内部缓冲时，这里要等到写任务真正写完；`signal` 不参与等待（§15.2）。
            StdinSubmit::Buffered(acknowledgement) => match acknowledgement.await {
                Ok(Ok(())) => Ok(()),
                // 写任务已经报过 error 事件并让流进入不可写状态（缓冲中的写入一起失败）。
                Ok(Err(error)) => Err(write_error(&error)),
                // 写任务没来得及回调就消失了（通道关闭）。
                Err(_) => Err(McpError::connection_closed().into()),
            },
            StdinSubmit::Closed => Err(McpError::connection_closed().into()),
            StdinSubmit::Failed(error) => {
                // 这次调用就是失败现场：Node 在这里 destroy 流、发唯一一个 error 事件，
                // 之后的 `send()` 在 `stdin?.writable` 检查处抛 `McpConnectionClosedError`。
                self.inner.report_stdin_failure(&stdin, &error);
                Err(write_error(&error))
            }
        }
    }

    /// `close()`（§15.3）：幂等；关闭阶梯见模块文档。
    async fn close_impl(&self) -> Result<(), McpTransportError> {
        let (has_process_tree, close_pending) = {
            let mut state = self.inner.lock();
            if state.closed {
                return Ok(());
            }
            state.closed = true;
            (
                state.pid.is_some() || state.process_group_id.is_some(),
                state.close_pending,
            )
        };
        if has_process_tree {
            // 关闭请求的调用方即使取消等待，进程组清理也继续执行。
            tokio::spawn(process::close_child(Arc::clone(&self.inner)))
                .await
                .map_err(|error| McpTransportError::new(error.to_string()))?;
        } else if !close_pending {
            self.inner.events.emit_close()?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for StdioTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StdioTransport")
            .field("options", &self.inner.options)
            .field("pid", &self.pid())
            .finish()
    }
}

/// stdin 写任务：串行执行内部缓冲里的写入，`End` 时关闭写端（drop `ChildStdin` 即关闭）。
async fn run_stdin_writer(inner: Arc<Inner>, stdin: Arc<StdinPipe>) {
    loop {
        let mut slot = stdin.slot.lock().await;
        // 持着写端锁做整笔写入：`submit` 的 `try_lock` 因此能区分"流空闲"与"写任务正忙"，
        // 忙碌时新数据只能进入内部缓冲，保证管道上的字节顺序不被打乱。
        if slot.is_none() {
            break;
        }
        let Some(job) = stdin.pop() else {
            drop(slot);
            // `push` 先入队再通知；没有等待者时 `Notify` 会把通知存成许可，所以这里不会错过。
            stdin.notify.notified().await;
            continue;
        };
        match job {
            StdinJob::Write(payload, acknowledgement) => {
                let stream = slot.as_mut().expect("checked above");
                match stream.write_all(&payload).await {
                    Ok(()) => {
                        drop(slot);
                        let _ = acknowledgement.send(Ok(()));
                    }
                    Err(error) => {
                        // 管道断开：Node 会 destroy 流，缓冲中的写入全部以同一个错误失败，
                        // 流只发一个 error 事件。
                        let _ = slot.take();
                        drop(slot);
                        inner.report_stdin_failure(&stdin, &error);
                        let _ = acknowledgement.send(Err(error));
                        break;
                    }
                }
            }
            StdinJob::End => {
                let _ = slot.take();
                break;
            }
        }
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl McpTransport for StdioTransport {
    /// 启动子进程并开始读写；重复调用报 already started，spawn/参数校验失败的错误分类见模块文档。
    async fn start(&self) -> Result<(), McpTransportError> {
        self.start_impl().await
    }

    /// 把序列化后的载荷（含换行）写入 stdin；`options.signal` 被忽略，关闭后报连接已关闭。
    async fn send(
        &self,
        message: Value,
        _options: McpTransportSendOptions,
    ) -> Result<(), McpTransportError> {
        // `signal` 被完全忽略（§15.2 / §30.6）。
        self.send_impl(message).await
    }

    /// 幂等关闭；返回 `Ok` 不代表 close 事件已经派发（见 `close_impl` 的注释）。
    async fn close(&self) -> Result<(), McpTransportError> {
        self.close_impl().await
    }

    fn on_message(&self, listener: McpTransportMessageListener) -> Subscription {
        self.inner
            .events
            .on_message(move |message| listener(message))
    }

    fn on_error(&self, listener: McpTransportErrorListener) -> Subscription {
        self.inner.events.on_error(move |error| listener(error))
    }

    fn on_close(&self, listener: McpTransportCloseListener) -> Subscription {
        self.inner.events.on_close(move || listener())
    }

    fn transport_mode(&self) -> &'static str {
        "stdio"
    }

    fn diagnostics(&self) -> TransportDiagnostics {
        let mut state = self.inner.lock();
        let tail = state.stderr_tail.text();
        TransportDiagnostics {
            mode: "stdio",
            session_id: None,
            exit_code: state.exit_code,
            exit_signal: state.exit_signal,
            stderr_tail: (!tail.trim().is_empty()).then_some(tail),
        }
    }
}

#[cfg(test)]
mod env_policy_tests {
    use super::*;

    #[test]
    fn debug_omits_child_environment_values() {
        let mut options = StdioTransportOptions::new("test");
        options.env = Some(IndexMap::from([(
            "SECRET".to_owned(),
            "sensitive-value".to_owned(),
        )]));
        assert!(!format!("{options:?}").contains("sensitive-value"));
    }

    #[test]
    fn computed_env_settings_env_before_options_env() {
        let mut options = StdioTransportOptions::new("test-server");
        options.env_policy = Some(StdioEnvPolicy::default());
        options.settings_env = IndexMap::from([
            ("PATH".to_string(), "settings-path".to_string()),
            (
                "KIANA_TEST_MCP_API_KEY".to_string(),
                "from-settings".to_string(),
            ),
        ]);
        assert_eq!(
            computed_env(&options).get("PATH").map(String::as_str),
            Some("settings-path")
        );
        options.env = Some(IndexMap::from([
            ("PATH".to_string(), "server-path".to_string()),
            ("KIANA_TEST_MCP_MARK".to_string(), "from-server".to_string()),
        ]));
        let expected = IndexMap::from([
            ("PATH".to_string(), "server-path".to_string()),
            (
                "KIANA_TEST_MCP_API_KEY".to_string(),
                "from-settings".to_string(),
            ),
            ("KIANA_TEST_MCP_MARK".to_string(), "from-server".to_string()),
        ]);
        let inherited = computed_env(&options);
        for (name, value) in &expected {
            assert_eq!(inherited.get(name), Some(value));
        }
        options.inherit_env = Some(false);
        assert_eq!(computed_env(&options), expected);
        assert!(!format!("{options:?}").contains("from-settings"));
    }

    #[test]
    fn settings_env_reserved_names_dropped() {
        let mut options = StdioTransportOptions::new("test-server");
        options.inherit_env = Some(false);
        options.settings_env = SESSION_ENV_NAMES
            .iter()
            .map(|name| (name.to_string(), "spoofed".to_string()))
            .collect();
        options
            .settings_env
            .insert("kiana_session_id".to_string(), "spoofed".to_string());
        options
            .settings_env
            .insert("E2E_MARK".to_string(), "project".to_string());
        options.env = Some(IndexMap::from([(
            "KIANA_MODEL".to_string(),
            "server-option".to_string(),
        )]));
        assert_eq!(
            computed_env(&options),
            IndexMap::from([
                ("E2E_MARK".to_string(), "project".to_string()),
                ("KIANA_MODEL".to_string(), "server-option".to_string()),
            ])
        );
    }

    fn parent() -> Vec<(String, String)> {
        [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/me"),
            ("SHELL", "/bin/bash"),
            ("LANG", "C.UTF-8"),
            ("LC_ALL", "C.UTF-8"),
            ("TMPDIR", "/tmp"),
            ("HTTPS_PROXY", "http://proxy:3128"),
            ("http_proxy", "http://proxy:3128"),
            ("OPENAI_API_KEY", "sk-openai"),
            ("ANTHROPIC_API_KEY", "sk-anthropic"),
            ("GITHUB_TOKEN", "ghp_x"),
            ("DB_PASSWORD", "pw"),
            ("AWS_CREDENTIALS", "cred"),
            ("RANDOM_VAR", "nope"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
    }

    #[test]
    fn default_policy_keeps_whitelisted_and_learns_lc_vars() {
        let policy = StdioEnvPolicy::default();
        let env = sanitized_env(parent(), &IndexMap::new(), &policy);
        for key in [
            "PATH",
            "HOME",
            "SHELL",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "HTTPS_PROXY",
            "http_proxy",
        ] {
            assert!(env.contains_key(key), "{key} should be inherited");
        }
        assert!(!env.contains_key("RANDOM_VAR"));
    }

    #[test]
    fn default_policy_strips_credentials_even_if_pattern_like() {
        let policy = StdioEnvPolicy::default();
        let env = sanitized_env(parent(), &IndexMap::new(), &policy);
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GITHUB_TOKEN",
            "DB_PASSWORD",
            "AWS_CREDENTIALS",
        ] {
            assert!(!env.contains_key(key), "{key} must be stripped");
        }
        assert!(is_sensitive_env_name("some_api_key"));
        assert!(is_sensitive_env_name("X_CREDENTIAL_FILE"));
        assert!(!is_sensitive_env_name("KEYBOARD_LAYOUT"));
    }

    #[test]
    fn explicit_env_entries_override_the_strip_list() {
        let policy = StdioEnvPolicy::default();
        let mut explicit = IndexMap::new();
        explicit.insert("OPENAI_API_KEY".to_string(), "configured".to_string());
        let env = sanitized_env(parent(), &explicit, &policy);
        assert_eq!(
            env.get("OPENAI_API_KEY").map(String::as_str),
            Some("configured")
        );
        // explicit 条目不会重复（sanitized_env 先跳过同名父变量再统一插入）。
        assert_eq!(
            env.iter()
                .filter(|(key, _)| key.as_str() == "OPENAI_API_KEY")
                .count(),
            1
        );
    }

    #[test]
    fn extra_allow_is_exact_match_only() {
        let policy = StdioEnvPolicy {
            extra_allow: vec!["RANDOM_VAR".to_string()],
        };
        let env = sanitized_env(parent(), &IndexMap::new(), &policy);
        assert_eq!(env.get("RANDOM_VAR").map(String::as_str), Some("nope"));
        assert!(!env.contains_key("PATH_EXTRA"));
    }

    #[test]
    fn stdio_default_line_limit_is_eight_mib() {
        assert_eq!(DEFAULT_STDIO_MAX_LINE_BYTES, 8 * 1024 * 1024);
        let options = StdioTransportOptions::new("x");
        assert_eq!(options.max_message_bytes, None);
    }
}
