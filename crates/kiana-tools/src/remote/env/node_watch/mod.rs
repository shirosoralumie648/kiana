//! Native and polling filesystem watches for the local environment.

use std::collections::{HashMap, HashSet};
use std::path::Path as StdPath;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::remote::context::Context;
use async_trait::async_trait;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::remote::env::node::{file_error_code_for, node_io_message, to_file_error_io};
use crate::remote::env::path::{posix, win32};
use crate::remote::env::{
    FileError, FileErrorCode, FileWatcher, WatchCallback, WatchChange, WatchMode, WatchTarget,
};

/// `NodeWatchOptions`：`NodeExecutionEnv` 如何观察文件系统。
///
/// 由 `NodeExecutionEnv` 的 `watch_options` 字段带入 `watch()`；每个字段都是可选的覆盖，
/// `None` 表示使用本文件的默认值。watcher 打开时读取一次，之后不再变化。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeWatchOptions {
    /// 强制模式。默认在 Windows（原生 watcher 保持目录打开，会阻塞其父目录改名）以及不报告
    /// 远端变化的文件系统上选择 `polling`。
    ///
    /// `None` 时由 `open` 决定：Windows 或目标位于不报告远端变化的文件系统上 →
    /// [`crate::remote::env::WatchMode::Polling`]，否则 `Native`。运行中只可能从 `Native` 降级为
    /// `Polling`（原生 watcher 创建或安装失败），不会反向切换。
    pub mode: Option<WatchMode>,
    /// `polling` 模式下两次快照的间隔；默认 2000 ms。
    ///
    /// 非有限、非正或大于 2 147 483 647 的值按 1 ms 处理（对齐 Node `setInterval` 的钳制），
    /// 避免把 NaN/负数直接交给 `Duration::from_secs_f64`。`native` 模式忽略该值。
    pub poll_interval_ms: Option<f64>,
    /// 一个 watcher 覆盖的目录上限；默认 10 000。
    ///
    /// 统计的是所有 target 去重后的目录数（target 根加上递归扫描到的子目录）。超限时：
    /// 首次扫描让 `open` 返回 `invalid`，之后的扫描投递 [`crate::remote::env::WatchChange::Error`]。
    pub max_directories: Option<usize>,
}

/// 解析后的监视目标。
///
/// `path` 是调用方 `resolve_path` 的输出（`NodeExecutionEnv` 会解析成基于 cwd 的绝对路径），
/// 也是快照与事件的键。`recursive` 只有 `WatchTarget.recursive == Some(true)` 才为真；
/// `hidden`/`names` 来自 `exclude`。排除只按条目名匹配，且被排除的目录不会下钻。
#[derive(Debug, Clone)]
struct ResolvedTarget {
    path: String,
    recursive: bool,
    hidden: bool,
    names: HashSet<String>,
}

mod driver;
mod scanner;
mod state;

use driver::{any_unreliable, diff, is_ignorable_watch_error, is_watched_event, run_driver};
use scanner::{
    Entry, EntryKind, Scan, ScanError, Scanner, ancestors_of, excluded, is_within, same_entry,
    scan_error_for_flush, scan_error_for_open, sort_paths_utf16,
};
use state::{DriverMessage, Shared, State, mode_from_u8, mode_to_u8};

const DEBOUNCE_MS: u64 = 50;
/// macOS 上 `fs.watch` 在 libuv 的 FSEvents 流生效前就返回，其间发生的变化不会被报告；
/// 安装 watcher 后这么久再重扫一次可以补上。
const FSEVENTS_SETTLE_MS: u64 = 500;
/// 未指定 `poll_interval_ms` 时的轮询间隔（毫秒）。
const DEFAULT_POLL_MS: f64 = 2000.0;
/// 未指定 `max_directories` 时的目录预算。
const DEFAULT_MAX_DIRECTORIES: usize = 10_000;
/// `polling` 模式下，最近修改的小文件还比较内容：文件系统时间戳粒度内的第二次写入可能
/// 保持 size 与 mtime 不变。
const HASH_MAX_BYTES: u64 = 256 * 1024;
/// 计算内容哈希的时间窗口：`mtime` 距现在小于该值（毫秒）才算"最近修改"。
const HASH_RECENT_MS: f64 = 5000.0;

/// 接受 watch 但不报告别处变化的文件系统（Linux `statfs` 的 magic number）。
const UNRELIABLE_FILE_SYSTEMS: &[u64] = &[
    0x6969,     // NFS
    0x517b,     // SMB
    0xff534d42, // CIFS
    0xfe534d42, // SMB2
    0x65735546, // FUSE（sshfs、Android shared storage）
    0x01021997, // 9P（WSL2 Windows 盘）
    0x0bd00bd0, // Lustre
    0x47504653, // GPFS
    0x00c36400, // Ceph
    0x5346414f, // OpenAFS
    0x6b414653, // kAFS
    0x5dca2df5, // sdcardfs
];

/// 取锁；锁中毒时取回内部值继续，而不是把 panic 传播给调用方（关闭流程不应因此失败）。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn platform_sep() -> &'static str {
    if cfg!(windows) { "\\" } else { "/" }
}

/// 使用本平台 `node:path` 语义的 `dirname`（Windows 走 win32，其余走 posix）。
fn platform_dirname(path: &str) -> String {
    if cfg!(windows) {
        win32::dirname(path)
    } else {
        posix::dirname(path)
    }
}

/// 使用本平台 `node:path` 语义的 `path.relative`。
///
/// 走平台默认包装（Windows 下用进程 cwd）而不是传空 cwd：`win32::relative_with_cwd` 的
/// 前置条件是 cwd 为绝对路径，传空串时只要任一侧是相对路径/根相对盘符路径，内部的
/// `resolve_string_with_cwd` 就会索引空串 panic。快照键通常是绝对路径，此时 cwd 不参与
/// 比较，结果与空 cwd 相同；万一出现相对路径，也退回 Node `path.relative` 的正常语义。
fn platform_relative(from: &str, to: &str) -> String {
    if cfg!(windows) {
        win32::relative(from, to)
    } else {
        posix::relative_with_cwd(from, to, "")
    }
}

// ---------------------------------------------------------------------------
// NodeFileWatcher
// ---------------------------------------------------------------------------

/// 观察文件与目录的变化（TS: `node-watch.ts#NodeFileWatcher`）。
///
/// 句柄只保存共享状态与 driver 的 `JoinHandle`：扫描、去抖与回调都在 driver 任务里，
/// `mode()` 无锁读取原子值。`close` 之后仍可安全再次调用，driver 退出后不会再收到回调。
pub struct NodeFileWatcher {
    /// 与 driver 共享的模式、关闭标志与取消令牌。
    shared: Arc<Shared>,
    /// driver 任务句柄；`close` 取走后为 `None`。
    driver: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for NodeFileWatcher {
    // 只输出当前模式；driver 句柄不进入 Debug 表示。
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NodeFileWatcher")
            .field("mode", &self.mode())
            .finish_non_exhaustive()
    }
}

impl NodeFileWatcher {
    /// 建立覆盖：先安装 watcher，再取之后的变化所比较的快照。
    ///
    /// `resolve_path` 是 TS 第二个参数（`(path) => string`），不是 `Context`。
    ///
    /// # 参数
    /// - `targets`：每个路径先经 `resolve_path` 变成快照键，之后上报的路径也使用这个形式。
    /// - `on_change`：变化回调。`open` 返回后它只在 driver 任务里被调用；例外是首轮同步
    ///   发生降级时，`Overflow` 会在本函数返回前、调用者任务上投递。
    /// - `options`：只在这里读取一次。
    ///
    /// # 模式选择
    /// 显式 `options.mode` 优先；否则 Windows 或任一 target 位于
    /// `UNRELIABLE_FILE_SYSTEMS`（只在 Linux/Android 上探测）→ `Polling`，其余 `Native`。
    ///
    /// # 错误
    /// 只有首轮扫描会返回 `Err`：目录预算超限，或扫描遇到未被当作"目标消失"处理的 I/O
    /// 错误（典型是 target 根被拒绝访问；映射见 `scan_error_for_open`，`FileError.path`
    /// 是出错路径——通常是 target 根，也可能是递归扫描到的子目录）。返回 `Err` 前不会
    /// 启动 driver。原生 watcher 创建失败不在这里报错：安装阶段发现没有 watcher 时降级为
    /// 轮询，并投递一次 `Overflow`。
    ///
    /// # 运行环境
    /// 成功路径会 `tokio::spawn`，因此必须在 tokio 运行时内调用；首轮扫描是同步
    /// `std::fs` 调用，发生在调用者任务上，扫描完成前不会返回。
    pub async fn open(
        targets: &[WatchTarget],
        resolve_path: Arc<dyn Fn(&str) -> String + Send + Sync>,
        on_change: WatchCallback,
        options: &NodeWatchOptions,
    ) -> Result<NodeFileWatcher, FileError> {
        // 先把所有 target 解析成快照键；`recursive` 只有显式 `Some(true)` 才为真。
        let resolved: Vec<ResolvedTarget> = targets
            .iter()
            .map(|target| ResolvedTarget {
                path: resolve_path(&target.path),
                recursive: target.recursive == Some(true),
                hidden: target.exclude.as_ref().and_then(|exclude| exclude.hidden) == Some(true),
                names: target
                    .exclude
                    .as_ref()
                    .and_then(|exclude| exclude.names.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .collect(),
            })
            .collect();
        // Windows 拒绝在目录仍被打开时改名其父目录，而原生 watcher 保持每个被监视目录打开：
        // 观察会破坏父目录的改名，所以 Windows 轮询。
        let mode = match options.mode {
            Some(mode) => mode,
            None => {
                let paths: Vec<String> =
                    resolved.iter().map(|target| target.path.clone()).collect();
                // 不可靠文件系统接受 watch，但不报告别处做的修改；native 会静默漏事件。
                if cfg!(windows) || any_unreliable(&paths) {
                    WatchMode::Polling
                } else {
                    WatchMode::Native
                }
            }
        };
        let shared = Arc::new(Shared {
            mode: AtomicU8::new(mode_to_u8(mode)),
            closed: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            shutdown: CancellationToken::new(),
        });
        // 有界队列：notify 回调在后台线程同步执行，不能阻塞等待 driver；队列满时丢弃新
        // 事件并置位 `overflow`，driver 看到后会补一次去抖重扫，不会漏掉变化。
        let (sender, receiver) = mpsc::channel(64);
        // driver 自己持有 sender 的一个克隆：`#switchToPolling` 会 drop 原生 watcher（以及
        // notify 线程里的 handler），没有这个克隆 `recv()` 会返回 None，driver 随之退出，
        // 轮询再也不会发生。
        let keepalive = sender.clone();
        let watcher = if mode == WatchMode::Native {
            let overflow = Arc::clone(&shared);
            let handler = move |result: notify::Result<Event>| {
                if sender.try_send(DriverMessage::Fs(result)).is_err() {
                    overflow.overflow.store(true, Ordering::SeqCst);
                }
            };
            // `inotify_init1` 失败（EMFILE/ENOSPC 等）：首轮 sync 退回轮询。
            RecommendedWatcher::new(handler, Config::default()).ok()
        } else {
            // polling 模式不安装原生 watcher（TS 也不调用 fs.watch）。
            drop(sender);
            None
        };
        let poll_interval_ms = options.poll_interval_ms.unwrap_or(DEFAULT_POLL_MS);
        // `setInterval` 把非有限、非正或超过 TIMEOUT_MAX 的延迟按 1 ms 处理；
        // `Duration::from_secs_f64` 对 NaN 会 panic，因此这里先按计时器语义收紧。
        let poll_interval = if poll_interval_ms.is_finite()
            && poll_interval_ms > 0.0
            && poll_interval_ms <= 2_147_483_647.0
        {
            Duration::from_secs_f64(poll_interval_ms / 1000.0)
        } else {
            Duration::from_millis(1)
        };
        let mut state = State {
            shared: Arc::clone(&shared),
            targets: resolved,
            on_change,
            poll_interval,
            max_directories: options.max_directories.unwrap_or(DEFAULT_MAX_DIRECTORIES),
            mode,
            watcher,
            installed: HashMap::new(),
            snapshot: HashMap::new(),
            linked_files: HashSet::new(),
            events: HashSet::new(),
            settle_requested: false,
        };
        // 首轮同步建立覆盖并取初始快照；这里同步等待扫描完成，错误直接作为 `open` 的失败。
        if let Err(error) = state.sync(false) {
            state.stop();
            return Err(scan_error_for_open(error));
        }
        // driver 独占 state；`close` 通过 JoinHandle 等它退出。
        let driver = tokio::spawn(run_driver(state, receiver, keepalive));
        Ok(NodeFileWatcher {
            shared,
            driver: Mutex::new(Some(driver)),
        })
    }
}

#[async_trait]
impl FileWatcher for NodeFileWatcher {
    /// 当前模式；原生 watcher 创建或安装失败并降级后，这里会从 `Native` 变成 `Polling`。
    fn mode(&self) -> WatchMode {
        mode_from_u8(self.shared.mode.load(Ordering::SeqCst))
    }

    /// 幂等关闭：置 `closed` → 取消令牌 → 取走并等待 driver 任务。
    ///
    /// 关闭后 `deliver` 直接丢弃变化；driver 退出前会释放 watcher。正在进行的同步扫描不会
    /// 被取消，因此 `close` 会等它结束。若另一个并发 `close` 已经取走句柄，本次调用只设置
    /// 标志并立即返回，不等那个任务。
    async fn close(&self, _context: &dyn Context) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.shared.shutdown.cancel();
        let driver = lock(&self.driver).take();
        if let Some(driver) = driver {
            let _ = driver.await;
        }
    }
}

// ---------------------------------------------------------------------------
// 单元测试（内部状态：TS 用假定时器/桩替换 fs.watch，Rust 直接驱动 driver 与 State）
//
// 涉及文件系统的用例使用真实临时目录，锁定：事件种类过滤、上报路径的 UTF-16 排序、无原生
// watcher 时降级轮询、driver 在 watcher 被 drop 后仍继续轮询，以及 open/flush 两种错误映射在
// `FileError.path` 上的差异。
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
