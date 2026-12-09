//! 对应 packages/env/daemon（原生 Rust 二进制 kiana-env）：远端执行守护进程。
//!
//! 以 `kiana-env serve --token <hex>` 启动（通常经 `ssh`），在 stdin/stdout 上按 docs/protocol.md 的帧协议
//! 为 Kiana 宿主提供本机的执行环境。
//!
//! TS 源：packages/env/daemon/src/main.rs（原 daemon 本身就是 Rust；逐字移植，签名不变）。
//!
//! 模块树：
//! - `cli` / `doctor`：命令行入口与远端环境自检；
//! - `session_loop` / `dispatch`：连接生命周期、读帧、调度与请求处理；
//! - `frame` / `errors` / `output`：线协议、错误 JSON、stdout 单一写线程；
//! - `fs` / `list`：文件操作与 `listFiles`；
//! - `exec` / `pty` / `watch`：命令、伪终端、文件监视；
//! - `decode` / `scan` / `window`：WHATWG 解码、行扫描、输出窗口；
//! - `sys`：平台层（unix / windows）。
//!
//! # 这个文件解决什么问题
//! `kiana-env` 是运行在远端机器上的执行守护进程（daemon：长期运行、由客户端按需拉起的后台
//! 进程）。它把本机的文件读写、目录列举、命令执行、伪终端和文件监视能力，封装成 stdin/stdout
//! 上的一条帧协议，供 Kiana 宿主跨 `ssh` 调用。本文件定义二进制入口和共享状态；
//! 握手、读帧、并发调度、取消与断线清理由 `session_loop` 管理，请求操作由 `dispatch` 分发。
//!
//! # 在系统中的位置
//! 上游：Kiana 宿主 / kiana-env 客户端通过 `ssh` 启动本进程并写 stdin。
//! 下游：`frame`（线格式）、`output`（stdout 唯一写线程）、`exec`/`pty`/`watch`（长任务）、
//! `fs`/`list`/`scan`（文件操作）、`sys`（平台差异）。
//! 对应 TS：packages/env/daemon（原 daemon 本身就是 Rust，本文件逐字移植、签名不变）。
//!
//! # 进程启动与握手（对应 docs/protocol.md 的 Sync 一节）
//! 1. `cli` 解析参数：`serve --token <hex>` 启动服务，`doctor` 打印自检结果，
//!    `--help` 和 `--version` 分别打印帮助和版本。
//! 2. `serve` 先向 stdout 打印一行 `KIANA-ENV <token>` 并 flush。SSH 登录脚本可能在它之前
//!    往 stdout 打印内容，客户端丢弃这一行之前的字节，因此它是“帧从这里开始”的同步标记；
//!    token 必须由 ASCII 十六进制字符组成，用于握手同步。
//! 3. 握手之后 stdout 只允许 `Output` 写线程写帧；诊断信息一律走 stderr。
//!
//! # 一次请求的执行流程
//! 1. `serve_frames` 在唯一的读线程里循环 `frame::read_frame`，只处理 REQUEST 与 CANCEL，
//!    其余帧类型读取后忽略。
//! 2. 除 `ptyWrite`/`ptyResize`/`ptyForeground` 外，每个 REQUEST 先登记一个 `Control`
//!    （取消状态），再按操作类型调度：
//!    - `exec`/`watch`/`pty`：各开一个 16 MiB 栈的专用线程，因为它们可能长期运行；
//!    - `ptyWrite`/`ptyResize`/`ptyForeground`：不登记取消状态，就在读线程内按到达顺序
//!      处理，避免两次写互换；
//!    - 其余操作：投递到 16 个 worker 线程的共享队列；`writeChunk` 额外按句柄串行化。
//! 3. `Server::dispatch` 返回 `(JSON, payload)` 或 `Failure`，`respond` 把它包装成
//!    RESULT/ERROR 帧，从 `controls` 注销该请求，再决定走 control 队列还是 bulk 队列。
//! 4. `Output` 的写线程是 stdout 的唯一写者：control 帧（小回复、非 exec/pty 的错误、
//!    ping、watch 事件）优先于 bulk 帧（exec/pty 输出与其终局帧、大于 64 KiB 的回复）
//!    出队，因此排队中的 ping 和小回复不会排在大块数据后面。
//!
//! # 并发模型与生命周期
//! - 共享状态集中在 `Server`，用 `Mutex`/原子量保护，并以 `Arc` 在多个线程间共享。
//! - 请求 id 由客户端分配，`respond` 按 id 注销取消状态。每个连接最多登记 64 个活动请求，
//!   超出上限或重复登记同一 id 都返回 `EBUSY`。
//! - 心跳线程每 5 秒发一个 ping。默认连接的静默超时、EOF 和帧错误会回收进程组。
//! - Unix 可选在独立工作进程中托管会话，通过本机私有命名管道接回连接并按水位重放。
//!
//! # 边界与失败模式
//! - 单帧最大 16 MiB（见 `frame::MAX_FRAME`）。读帧错误会结束整个连接，而不是只回一个错误；
//!   JSON 解析失败时帧结构仍然完整，`dispatch` 收到 `Value::Null` 并回 `EINVAL`。
//! - 每个连接最多 4096 个句柄，超出回 `EMFILE`；句柄只在当前 daemon 进程内有效，连接结束
//!   即失效，新 daemon 不认识旧 id。
//! - `exec`/`pty` 的终局帧走 bulk 队列，以保证排在命令自己的输出事件之后；`watch` 的事件
//!   走 control 队列，其终局帧（空对象或错误）也走 control 队列。
//! - Unix 的 SIGTERM、SIGHUP 与 SIGINT 由专用线程接收并触发连接清理。
//!
//! # 阅读顺序
//! 先读 `main` → `serve` → `serve_frames` → `Server::dispatch`，再按操作跳转到
//! `exec`/`pty`/`watch`/`fs`/`list`/`scan`；线格式细节见 `frame`，输出排队规则见 `output`，
//! 错误 JSON 见 `errors`。
#[cfg(unix)]
mod bash_registry;
mod cli;
mod decode;
#[cfg(unix)]
mod detached;
mod dispatch;
mod doctor;
mod errors;
mod exec;
mod frame;
mod fs;
mod list;
mod output;
mod pty;
mod replay;
mod scan;
mod session_loop;
#[cfg(unix)]
mod signals;
mod sys;
mod watch;
mod window;

use exec::Control;
use output::Output;
use std::collections::{HashMap, VecDeque};
use std::fs::{File, ReadDir};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The npm package version this daemon ships with (build.rs).
///
/// `build.rs` 把 `KIANA_ENV_VERSION`（发布脚本从 `packages/env/package.json` 注入）编进来；
/// 未注入时回退到移植时记录的 npm 版本字面量，**不**回退 `CARGO_PKG_VERSION`。因此
/// `kiana-env --version` 与 `hello.version` 报告的是 npm 包版本，而不是 workspace 的 crate 版本。
const VERSION: &str = env!("KIANA_ENV_VERSION");

/// 一个已打开文件的句柄。
///
/// 句柄由 `Arc<FileHandle>` 共享：`close` 只是从 `Server.handles` 删除映射，已经复制出
/// `Arc` 的请求可以继续使用该文件，直到最后一个引用释放才真正关闭。
struct FileHandle {
    /// 打开的文件。读取和写入都作用于同一个文件描述符（共享文件偏移），
    /// 因此需要固定位置的读由 `fs::pread` 完成。
    file: File,
    /// 打开时的路径，只用于构造 Node 风格的错误消息（`syscall 'path'`）。
    path: String,
    /// A failed chunk write poisons a write handle, so later chunks cannot leave a gap.
    /// 一旦置位就不会复位：后续 `writeChunk` 直接回 `EBADF`，避免失败块之后的块继续写入，
    /// 在文件中留下一个客户端无法察觉的缺口。用 `SeqCst` 让其他 worker 线程看到置位。
    failed: AtomicBool,
    /// Chunk writes run one at a time in arrival order, though the client sends several at once.
    /// 只串行 `writeChunk`；`pread`/`fstat`/`close` 等操作不经过这个队列，可能与写并发发生。
    serial: Mutex<Serial>,
}

/// 一个文件句柄上的待写任务队列，由 `run_in_order` 驱动。
///
/// `jobs` 按请求到达读线程的顺序排队；`running` 表示是否已经有一个 drain 任务在 worker
/// 池里。drain 任务在队列清空后把 `running` 置回 `false` 并退出，因此不需要每个 chunk
/// 都占用一个池任务。
///
/// 不变量（在锁内成立）：`running == false` 时 `jobs` 必为空。因此新任务看到
/// `running == false` 才需要自己投递 drain 任务，其余情况只需入队。
#[derive(Default)]
struct Serial {
    jobs: VecDeque<Job>,
    running: bool,
}

/// 一个已打开目录的游标。
///
/// `ReadDir` 每次 `next()` 都会推进内部位置，所以分页读取必须串行；`Mutex` 由
/// `Handle::Dir` 提供。`path` 用于拼接条目路径和构造错误消息。
struct DirHandle {
    entries: ReadDir,
    path: String,
    pending: Option<serde_json::Value>,
}

/// `handles` 映射中保存的两类句柄。
///
/// 文件句柄可以并发读（`Arc<FileHandle>` 之间共享 `&File`）；目录句柄必须独占推进游标
/// （`Arc<Mutex<DirHandle>>`）。操作与句柄类型不匹配时返回 `EBADF`。
enum Handle {
    File(Arc<FileHandle>),
    Dir(Arc<Mutex<DirHandle>>),
}

/// 投递给 worker 池的一次性任务：请求只执行一次，并且必须能跨线程移动。
type Job = Box<dyn FnOnce() + Send>;

/// 守护进程的共享状态，用 `Arc` 在读线程、worker 池、长任务线程和心跳线程之间共享。
///
/// 锁的范围（彼此不嵌套）：
/// 1. `handles` 只保护 id 到句柄的映射，取出 `Arc` 后立即释放；
/// 2. 文件句柄的 `serial` 只保护该文件的 chunk 写队列；
/// 3. 目录的 `Mutex<DirHandle>` 只在一次 `readdir` 分页期间持有。
///
/// `controls`、`groups`、`terminals` 各自独立，持有其中任何一个时都不会再去拿句柄锁。
struct Server {
    /// stdout 的唯一写队列；所有回复和事件都经它排队，不能直接写 stdout。
    output: Arc<Output>,
    /// 远端临时目录；`exec` 的 spill 文件在它下面创建 `tmp-*` 目录。
    tmpdir: String,
    /// 当前连接打开的句柄；`close` 或连接结束即失效，句柄不跨连接复用。
    handles: Mutex<HashMap<u64, Handle>>,
    /// 下一个句柄 id，从 1 开始。`fetch_add` 保证唯一性，`Relaxed` 足够，
    /// 因为 id 只需要唯一，不需要与其他内存操作建立顺序。
    next_handle: AtomicU64,
    /// 运行中请求的取消状态，键是请求 id。任务开始前登记，`respond` 发送终局帧前注销。
    controls: Mutex<HashMap<u32, Arc<Control>>>,
    /// 本进程启动且尚未结束的命令进程组；断线或静默超时时由 `kill_all` 统一杀掉。
    groups: exec::Groups,
    /// 运行中的伪终端，键是 `pty` 请求 id，供 `ptyWrite`/`ptyResize`/`ptyForeground` 寻址。
    terminals: pty::Terminals,
    #[cfg(unix)]
    bash_sessions: bash_registry::BashSessions,
    started: Instant,
    resume_session: Option<String>,
    silence_ms: u64,
    keepalive_grace_ms: Option<u64>,
}

fn main() {
    // After serving, request threads may still be blocked in a system call (e.g. opening a FIFO).
    std::process::exit(cli::run(std::env::args_os().skip(1)));
}

#[cfg(test)]
mod main_tests;
