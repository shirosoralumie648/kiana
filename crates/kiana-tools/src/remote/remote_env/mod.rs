//! remote-env.ts（957 行，客户端语义核心）：另一台机器上的 `ExecutionEnv`，经 kiana-env daemon 访问。
//!
//! 结果与那台机器上运行 `NodeExecutionEnv` 相同：系统调用由 daemon 执行，本类应用 Node 的路径、
//! 错误与结果规则。逐函数对照 TS 源；关键语义见每条注释。
//!
//! 与 TS 的差异（Rust 类型系统/冻结契约导致的，均已就地注明）：
//! - `string | Uint8Array` → [`FileContent`][crate::remote::env::FileContent]；`Result<T, E>` → `Result<T, E>`。
//! - TS 的 `Number.isSafeInteger(x)`（`x >= 0`）在 Rust 的 `u64`/`usize` 上仍**可达**：
//!   `2^53` 以上的值可以传进来，因此逐个检查（见 `MAX_SAFE_INTEGER`），与 TS 一样在发请求前
//!   以 `invalid` 失败。
//! - `cwd` 是可写的 TS 属性；冻结的 `FileSystem::cwd()` 返回 `&str`，用 `Box::leak` 实现
//!   （与 `crate::remote::env::node` 相同）。
//! - `StringDecoder` → [`crate::remote::env::decode::StreamDecoder`]；`readFile` 的编码路径用
//!   [`crate::remote::env::decode::RangeDecoder`]（Node 的 `StringDecoder` **保留** BOM）。
//!
//! # 职责与边界
//!
//! 本模块实现 `crate::remote::env` 的 [`FileSystem`] 与 [`Shell`][crate::remote::env::Shell]（两者合起来即 `ExecutionEnv`），
//! 但自身不执行系统调用：文件与命令操作最终都编码成 [`Connection`] 的请求帧发给远端 daemon，
//! 再把 daemon 的 JSON 回复还原成 Rust 类型。因此这里集中了**客户端侧**的三类规则：
//! - 路径：按远端平台选用 posix/win32 规则（`~`、`file://`、绝对/相对路径、Windows 盘符相对路径）；
//! - 错误：带路径的 `file_op` 操作会把 daemon 的错误码经 `to_file_error` 映射成 `FileError`，
//!   并以解析后的远端路径作为 fallback；`join_path`/`create_temp_dir`/`watch` 不设 fallback
//!   path，`list_files` 的解析失败归属原始路径；
//! - 数据搬运：大文件按固定块大小分块，多个请求同时在途，并在块与块之间检查 abort。
//!
//! [`RemoteExecutionEnv`] 与 [`RemoteExecutionEnvOptions`] 由 `crate::remote::index` 再导出；在本仓库里，
//! 直接构造它们的是本 crate 的集成测试（如 `tests/remote.rs`），上层按 `ExecutionEnv`
//! （`FileSystem + Shell`）的契约使用。
//!
//! # 一次文件操作的执行流程
//!
//! 1. 调用方给出（可能相对的）路径；`resolve` 先用 `connection.info()` 取得远端平台、home 与
//!    cwd，再按 `resolve_path` 的规则得到绝对路径。解析失败时错误归属原始路径。
//! 2. abort 检查（`abort_result`）。
//! 3. 发送一条或多条请求。`open`/`opendir` 返回的 handle 绑定在回复的 daemon session 上，
//!    后续 handle 请求都固定这个 session；连接重启后这类请求直接以 `lost` 失败，不会把旧句柄
//!    编号发给新的 daemon。
//! 4. 回复里的错误对象包装成 `RemoteError`，最终经 `to_file_error` 变成 `FileError`；调用方
//!    看到的错误码由 `to_file_error` 的映射表决定（例如 `ENOENT` → `NotFound`）。
//!
//! # 可变状态与并发
//!
//! 本模块的可变状态：`RemoteExecutionEnv` 自身只有 `cwd_override`（`Mutex`，`set_cwd` 每次
//! 写入都把新值 `Box::leak` 成 `&'static str`）与 `running`（`Mutex<IndexSet>`，记录尚未结算的
//! `exec` 请求 id 与 session，供 `cleanup` 杀死）两个 `Mutex`；三个 reader（文本行/二进制/目录）
//! 是各自打开方法返回的独立对象，各自持有 `closed` 原子标志，`RemoteDirReader` 另有 `done`，
//! `RemoteTextLineReader` 另有 `state` Mutex（解码器、偏移、缓冲与结束标记）。
//! 锁只在短临界区持有，不在
//! `await` 期间持锁；文本行读取器因此存在并发调用的窗口（见该类型的注释）。`FileSystem`/
//! `Shell` 要求 `Send + Sync`，实现满足这一点才能作为 `ExecutionEnv` 使用。
//!
//! # 注意事项（修改前先读）
//!
//! - handle 类操作（binary/line/dir reader）失败后调用方应 `close`（`DirReader` 的 trait 文档
//!   明确要求）；`close` 幂等。
//! - abort 只在代码里的检查点生效：`fstat`/`readdir`/`pread` 等请求本身不带 `signal`，已经
//!   发出的请求不会被取消，只有在块与块之间或请求前后才能观察到 abort。
//! - `Handle` 在显式关闭或被丢弃时关闭原会话里的句柄；打开请求被取消后迟到的句柄也会被关闭。
//! - 本模块的 JSON 字段名属于 daemon 协议（`mtimeSec`、`startLine`、`writeChunk` 等），改动会
//!   破坏与已部署 daemon 的兼容性；帧与操作的完整定义见 `crates/kiana-env/docs/wiki/reference/control-protocol-v3.md`。
//! - 冻结的 `FileSystem::cwd()` 返回 `&str`，`set_cwd` 的旧值无法回收（每次泄漏一个小字符串）。
//! - [`RemoteExecutionEnv`] 与 [`RemoteExecutionEnvOptions`] 在 `kiana_tools::remote` 再导出；修改公开字段或
//!   方法签名属于公开 API 变化，会影响所有使用 `kiana_tools::remote` 的调用方。
//!
//! # 阅读顺序
//!
//! 常量与 [`RemoteExecutionEnvOptions`] → `resolve_path`/`file_url_to_path`（路径规则）→
//! `file_op`/`read_file`/`write_content`（请求与分块）→ 三个 reader → [`Shell::exec`][crate::remote::env::Shell::exec]
//! （事件循环与错误映射）→ `tests.rs` 中的测试（锁定消息文本与 Node 行为）。
//!
//! TS: packages/env/src/remote-env.ts

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::remote::context::Context;
use crate::remote::env::path::PathFlavor;
use crate::remote::env::{FileError, FileSystem};
use indexmap::{IndexMap, IndexSet};

use crate::remote::connection::{Connection, RemoteError, node_platform};
use crate::remote::errors::{EnvError, abort_result, to_file_error};
use crate::remote::watch::RemoteWatchOptions;

pub(in crate::remote) use self::paths::resolve_path;

mod directory;
mod filesystem;
mod handle;
mod metadata;
mod paths;
mod read;
mod readers;
mod sandbox;
mod shell;
mod write;

pub use self::sandbox::{RemoteExecutionEnvConfig, RemoteSandboxPolicy};
/// `remote-env.ts` 的 `export type { RemoteInfo }`：模块级再导出（包入口仍只导出一次）。
pub use crate::remote::connection::RemoteInfo;

/// JS 的 `Number.MAX_SAFE_INTEGER`：`Number.isSafeInteger` 的上界（`2^53 - 1`）。
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 取锁；中毒（持锁线程 panic）时取回内部值继续，而不是把一次 panic 变成所有后续调用的
/// panic。这里保护的都是普通数据（cwd 指针、请求表、行读取状态），中毒后仍可安全使用。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `new RemoteExecutionEnv(options)` 的选项。
///
/// 字段在构造时读取：`watch: None` 会换成 `RemoteWatchOptions::default()`，其余字段原样保存
/// （`cwd` 之后仍可被 `set_cwd` 覆盖）。
///
/// TS: packages/env/src/remote-env.ts#RemoteExecutionEnvOptions
#[derive(Clone)]
pub struct RemoteExecutionEnvOptions {
    /// 到 daemon 的连接。
    pub connection: Arc<Connection>,
    /// 文件命名空间：相同的 id 看到相同的文件（`FileSystem.id`），例如 `kiana-env:<env name>`。
    pub id: String,
    /// 当前工作目录。相对路径解析的基准，也是 `exec` 没给 `cwd` 时直接使用的工作目录
    /// （这个默认值不再经过 `resolve`）。
    pub cwd: String,
    /// 显式的 shell 路径。`Some` 时作为 `shellPath` 字段发送，`None` 时不发送。
    pub shell_path: Option<String>,
    /// 显式配置的命令环境。仅当调用方明确设置 `inherit_env = false` 时跳过。
    /// 敏感变量会被过滤。其他同名键以 `ShellExecOptions::env` 为准。
    pub shell_env: Option<IndexMap<String, String>>,
    /// daemon 的观察选项。`None` 在构造 `RemoteExecutionEnv` 时换成 `RemoteWatchOptions::default()`；
    /// `RemoteExecutionEnvOptions` 本身保持 `None`。
    pub watch: Option<RemoteWatchOptions>,
}

impl RemoteExecutionEnvOptions {
    /// 只给出连接、id 与 cwd 的选项；其余字段为 `None`（`watch: None` 在构造
    /// `RemoteExecutionEnv` 时取默认值）。
    pub fn new(connection: Arc<Connection>, id: impl Into<String>, cwd: impl Into<String>) -> Self {
        RemoteExecutionEnvOptions {
            connection,
            id: id.into(),
            cwd: cwd.into(),
            shell_path: None,
            shell_env: None,
            watch: None,
        }
    }

    /// Add an optional command sandbox without changing the base options.
    pub fn with_sandbox_policy(self, policy: RemoteSandboxPolicy) -> RemoteExecutionEnvConfig {
        RemoteExecutionEnvConfig {
            options: self,
            sandbox_policy: Some(policy),
        }
    }
}

/// Node 的 `path` 规则按远端系统选择。
///
/// 先取 `connection.info()`（必要时会建立连接并启动 daemon），把 daemon 报告的 Rust 系统名
/// 经 `node_platform` 换成 Node 的拼写（`windows` → `win32` 等），再决定用 posix 还是 win32
/// 规则。调用方拿到 [`PathFlavor`] 后自己分派到 `posix`/`win32` 函数。
///
/// # 错误
///
/// `connection.info()` 的失败原样返回（连接/部署失败，而不是文件错误）。
///
/// TS: packages/env/src/remote-env.ts#remotePath
pub async fn remote_path(connection: &Connection) -> Result<PathFlavor, RemoteError> {
    Ok(PathFlavor::from_node_platform(
        &node_platform(&connection.info().await?).platform,
    ))
}

/// 另一台机器上的 `ExecutionEnv`，经 kiana-env daemon 访问。
///
/// 同时实现 [`FileSystem`] 与 [`Shell`][crate::remote::env::Shell]，可以当作 `NodeExecutionEnv`/`LocalExecutionEnv` 的
/// 远端替身交给上层。所有请求都经公开字段 `connection` 发往同一个 daemon；本类型不缓存远端
/// 的 stat 或目录内容，也不在本地执行任何文件操作。
///
/// 配置字段没有 setter，`cwd` 可经 `set_cwd` 覆盖；`connection` 是公开字段，调用方可替换或
/// 共享它。`id` 是文件命名空间标识，`shell_env` 与观察选项在构造时固定。
///
/// 远端命令默认清除 daemon 进程环境。`ShellExecOptions::inherit_env = Some(true)` 可显式
/// 恢复继承。客户端会过滤显式传入的敏感凭据和加载器变量。
///
/// TS: packages/env/src/remote-env.ts#RemoteExecutionEnv
pub struct RemoteExecutionEnv {
    /// `FileSystem::id` 返回的文件命名空间标识（构造时给定）。
    id: String,
    /// 构造时的初始 cwd；`cwd_override` 为空时由 `cwd()` 返回。
    cwd: String,
    /// `set_cwd` 写入的覆盖值；`&'static str` 来自 `Box::leak`，旧值不回收。
    cwd_override: Mutex<Option<&'static str>>,
    /// 连接。公开字段：调用方可以克隆 `Arc` 共享，或自行调用 `Connection::close`。
    pub connection: Arc<Connection>,
    /// `exec` 请求里可选发送的 `shellPath`。
    shell_path: Option<String>,
    /// 合并进 `exec` 的显式环境变量。
    shell_env: Option<IndexMap<String, String>>,
    /// 命令运行时的远端沙箱策略。
    sandbox_policy: Option<RemoteSandboxPolicy>,
    /// 传给 `RemoteWatcher::open` 的观察选项；构造时 `None` 已换成默认值。
    watch_options: RemoteWatchOptions,
    /// 本环境启动、仍在运行的命令（`cleanup()` 用）：请求 id 与 daemon session。
    ///
    /// 请求在 `on_start` 时登记，结算后移除；`cleanup()` 逐个 `kill`。用 `Arc` 是因为
    /// `exec` 的 `on_start` 回调必须是 `'static`，需要一份能活到请求结束的共享引用。
    running: RunningRequests,
}

type RunningRequests = Arc<Mutex<IndexSet<(u32, u64)>>>;

impl std::fmt::Debug for RemoteExecutionEnv {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteExecutionEnv")
            .field("id", &self.id)
            .field("cwd", &self.cwd())
            .finish_non_exhaustive()
    }
}

/// `file_op` 是否在 `run` 之后再做一次 abort 检查。
///
/// `Before` 只在执行前检查；`Both` 在执行后再检查一次，当前用于 append、truncate、fsync。
/// 这三种操作的请求内部不再观察 abort（或请求本身不带 signal），所以中止通常在远端已经
/// 生效之后才被报告；结果是 `aborted` 错误，而不是“没执行”。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AbortCheck {
    Before,
    Both,
}

impl RemoteExecutionEnv {
    /// `new RemoteExecutionEnv({ connection, id, cwd, shellPath?, shellEnv?, watch? })`。
    ///
    /// 构造时不发任何请求；daemon 连接在第一次操作（`resolve` 或实际请求）时才建立。
    pub fn new(options: RemoteExecutionEnvOptions) -> Self {
        RemoteExecutionEnv {
            id: options.id,
            cwd: options.cwd,
            cwd_override: Mutex::new(None),
            connection: options.connection,
            shell_path: options.shell_path,
            shell_env: options.shell_env,
            sandbox_policy: None,
            watch_options: options.watch.unwrap_or_default(),
            running: Arc::new(Mutex::new(IndexSet::new())),
        }
    }

    /// Node 的 `resolvePath`（远端系统的 home 与工作目录规则）。
    ///
    /// 每次调用都会取 `connection.info()`（需要时会启动 daemon），然后把信息交给纯函数
    /// `resolve_path`。失败是 `RemoteError`；调用方用 `to_file_error` 决定文件错误码与路径。
    async fn resolve(&self, path: &str) -> Result<String, RemoteError> {
        let info = self.connection.info().await?;
        Ok(resolve_path(&info, self.cwd(), path))
    }

    /// 路径解析（失败 → `toFileError(error, path)`）→ abort → 执行 →（`both` 时）再 abort；
    /// 执行异常 → `toFileError(error, resolved)`。
    ///
    /// `run` 拿到的是解析后的绝对路径，错误归属也用它；只有解析本身失败时归属原始 `path`。
    /// `EnvError::File` 会被 `to_file_error` 原样返回，因此 fallback path 只影响 `Remote`/
    /// `Other` 错误——reader 内部已经带路径的 `FileError` 不会被这里覆盖。
    async fn file_op<'a, T, F>(
        &'a self,
        path: &str,
        context: &'a dyn Context,
        run: F,
        check: AbortCheck,
    ) -> Result<T, FileError>
    where
        F: FnOnce(String) -> BoxFuture<'a, Result<T, EnvError>>,
    {
        let resolved = match self.resolve(path).await {
            Ok(resolved) => resolved,
            Err(error) => return Err(to_file_error(EnvError::Remote(error), Some(path))),
        };
        let signal = context.abort_signal();
        if let Some(aborted) = abort_result::<T>(signal.as_ref(), Some(&resolved)) {
            return aborted;
        }
        let result = run(resolved.clone()).await;
        match result {
            Ok(value) => {
                if check == AbortCheck::Both
                    && let Some(aborted) = abort_result::<T>(signal.as_ref(), Some(&resolved))
                {
                    return aborted;
                }
                Ok(value)
            }
            Err(error) => Err(to_file_error(error, Some(&resolved))),
        }
    }

    /// 对每个在跑的命令调 `connection.kill`（不发 abort，命令以被杀的退出码结束，与
    /// `NodeExecutionEnv` 一致）；清空表。
    ///
    /// 先把表整体取走再逐条 kill，且不等待命令结算：清理开始之后才注册的 `exec` 不在本次
    /// 范围内。`kill` 只对仍存活且 session 匹配的连接生效（见 `Connection::kill`）。
    fn cleanup_running(&self) {
        let running: Vec<(u32, u64)> = lock(&self.running).drain(..).collect();
        for (id, session) in running {
            self.connection.kill(id, session);
        }
    }
}

/// 生成 UUID v4。
///
/// 16 字节来自操作系统 RNG；`getrandom::fill` 失败时 `expect` 直接 panic——本函数不返回
/// `Result`，调用方 `create_temp_file` 也没有处理这个失败的分支。
fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system provides random bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests;
