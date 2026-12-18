//! `watch.rs`：Durable `NodeFileWatcher`（packages/durable/src/env/node-watch.ts）的移植，跑在文件旁边，
//! 一次扫描不需要往返。原生事件只触发防抖后的重扫；变化是快照差异加上事件路径，作为该请求的 `change`
//! 事件发出，直到请求被取消。
//!
//! TS 源：packages/env/daemon/src/watch.rs（原 daemon 本身就是 Rust；逐字移植）。
//! `watch`: Durable's `NodeFileWatcher` (packages/durable/src/env/node-watch.ts) running next to the files, so a scan
//! costs no round trips. Native events only trigger a debounced rescan; changes are the difference between snapshots
//! plus the event paths. Events go out as `change` events of the request, which lasts until it is cancelled.
//!
//! # 在系统中的位置
//! 上游：`main.rs` 的请求分发在 `op == "watch"` 时调用 [`run`]；watch 与 `exec`、`pty` 一样独占一个线程，
//! 不占用 16 个工作线程的池子，因为扫描会递归整棵目录树。
//! 下游：`output.rs` 的 `Output::control`（事件帧优先于命令的 bulk 输出）、`sys` 平台层
//! （路径分隔符、文件身份、mtime）、`notify` crate（原生文件系统事件）。
//! 对应 TS：`packages/durable/src/env/node-watch.ts` 的 `NodeFileWatcher`；协议语义见
//! `docs/wiki/reference/spec/durable-rest.md` §2.24。
//!
//! # 设计原因：为什么事件只当"重扫提示"
//! 本模块的判定不依赖原生事件是否完整或逐文件：事件只用来尽快触发一次重扫，
//! 变化最终由两次扫描快照的差异给出，事件路径只作为补充并入结果：
//! 1. 快照比较的字段见 `Entry`，同一套逻辑在 native 与 polling 两种模式下都能工作；
//! 2. 扫描发生在文件旁边，只需要本地系统调用，没有网络往返；
//! 3. 事件路径并入变化集合，用来捕捉"扫描间隙里发生、且快照字段无法区分"的改动；
//! 4. `DEBOUNCE` 把短时间内的多个事件合并成一次重扫。
//!
//! # 执行流程（一次 watch 请求）
//! 1. `parse_targets` 解析 `targets`（路径、是否递归、排除规则）；
//! 2. 选择 `Mode`：显式 `mode` 优先；否则 Windows 或不可靠文件系统（见 `any_unreliable`）用 polling；
//! 3. 首次 `sync(false)` 建立快照（native 模式下同时安装 watcher；polling 模式下 `sync` 扫描一轮后
//!    直接结束，不调用 `reconcile`，因此不会安装任何 watcher），失败直接作为请求错误返回
//!    （若 native watcher 安装失败会退化为 polling，并先发一次 `overflow`）；
//! 4. 发出 `ready` 事件，携带实际模式（`native` / `polling`）；
//! 5. 主循环用 `recv_timeout` 等原生事件，同时按最近的截止时间醒来（取消检查、防抖、FSEvents settle、轮询）；
//!    但 polling 模式不再产生原生事件，防抖与 FSEvents settle 也不会由 polling 路径设置，
//!    正常只按取消检查与轮询到期醒来；
//! 6. `FileWatcher::flush` 重扫并 diff，发出 `change` 事件（路径按 JS 的 UTF-16 顺序排序）；
//! 7. 收到取消后返回 `{}`；重扫出错则发出 `error` 事件并结束。
//!
//! # 状态与不变量
//! - `snapshot` 是"上一次成功扫描"的视图，只在 `sync` 中整体替换；
//! - `installed` 记录每个实际安装的 watcher 及其 dev/ino；目录被删除后同名重建（inode 变化）必须重装；
//! - `events` 是本轮由原生事件推出的候选路径，`flush` 时与 diff 结果合并；
//! - 目录预算 `max_directories` 是全部 target 共享的全局计数，不是每个 target 各算一次。
//!
//! # 注意事项
//! - 事件走 `Output::control`，不会被命令的大量输出堵住；
//! - 取消不是即时中断：空闲时主循环最迟约一个 `CANCEL_POLL` 后观察到标志；若正在扫描/重扫，
//!   要等当前这一轮扫描结束（`sync` 每轮开始会检查一次）；
//! - `error` 事件是终端事件，之后不会再有任何事件；
//! - 客户端传入的路径写法贯穿快照的键，平台返回的规范路径需要经 `watched_spelling` 翻译回来。

mod native;
mod scan;
#[cfg(test)]
mod tests;

use crate::errors::Failure;
use crate::exec::Control;
use crate::frame::{EVENT, Frame};
use crate::output::Output;
use crate::sys;
use notify::{Event, RecommendedWatcher};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// 原生事件的合并窗口：短时间内到达的多个事件只触发一次重扫，避免逐事件扫描。
const DEBOUNCE: Duration = Duration::from_millis(50);
const DEFAULT_POLL_MS: u64 = 2000;
const POLL_MS: std::ops::RangeInclusive<u64> = 10..=24 * 60 * 60 * 1000;
const DEFAULT_MAX_DIRECTORIES: usize = 10_000;
/// How often a waiting watcher looks for a cancel.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// Linux `statfs` magic numbers of file systems that accept watches but do not report changes made elsewhere.
#[cfg(any(target_os = "linux", target_os = "android"))]
const UNRELIABLE_FILE_SYSTEMS: [u64; 12] = [
    0x6969,     // NFS
    0x517b,     // SMB
    0xff534d42, // CIFS
    0xfe534d42, // SMB2
    0x65735546, // FUSE (sshfs, Android shared storage)
    0x01021997, // 9P (WSL2 Windows drives)
    0x0bd00bd0, // Lustre
    0x47504653, // GPFS
    0x00c36400, // Ceph
    0x5346414f, // OpenAFS
    0x6b414653, // kAFS
    0x5dca2df5, // sdcardfs
];

/// 一个被监视的根。`path` 允许暂时不存在（此时 watch 继续运行，等待它出现）；
/// `recursive` 决定是否下探子目录；`hidden` 与 `names` 是该根的排除规则，任一命中即排除（见 `excluded`）。
struct Target {
    path: String,
    recursive: bool,
    hidden: bool,
    names: HashSet<String>,
}

/// 路径类型：文件、目录、符号链接、其他（fifo、socket、设备等）。
/// 符号链接在列目录时用 `lstat` 判定，因此链接本身是 `Symlink` 而不是它指向的类型。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

/// What a snapshot remembers of one path. Directories and ancestors are compared by identity only.
///
/// 快照里每个路径"记得"的字段，`PartialEq` 的结果就是"是否发生变化"：
/// - 非目录项比较类型、设备号、inode、大小和 mtime（符号链接按 `lstat` 的结果比较）；
/// - `hash` 只在 polling 模式下、对最近修改过的小文件计算，用来弥补 mtime 精度不足；
/// - 目录与祖先的 `size`/`mtime` 被固定为 0，只比较 `dev`/`ino`：
///   目录的 mtime 会随无关子项的创建、删除或改名变化，比较它会产生大量噪声。
#[derive(Clone, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    hash: Option<u64>,
}

/// 路径到 `Entry` 的映射，一次扫描的完整结果。键基于客户端传入的路径写法：
/// target 及其祖先沿用原字符串，子项在 target 路径后拼接文件名。
type Snapshot = HashMap<String, Entry>;

/// 变化检测方式。`Native` 依赖 `notify` 报告的文件系统事件；`Polling` 按固定间隔主动重扫。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Native,
    Polling,
}

impl Mode {
    /// `ready` 事件的 `mode` 字段使用这里的名字；`overflow` 事件则在 `switch_to_polling` 里直接写 `"polling"`。
    fn name(self) -> &'static str {
        match self {
            Mode::Native => "native",
            Mode::Polling => "polling",
        }
    }
}

/// 是否为权限拒绝。调用点对它有特殊处理：target 根目录不可读视为扫描失败，
/// 而它下面的子目录无权限只会被跳过。
fn denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

/// 由 metadata 判定路径类型。只按 `FileType` 判断，不会因符号链接而去看目标。
fn kind_of(metadata: &Metadata) -> Kind {
    let file_type = metadata.file_type();
    if file_type.is_file() {
        Kind::File
    } else if file_type.is_dir() {
        Kind::Directory
    } else if file_type.is_symlink() {
        Kind::Symlink
    } else {
        Kind::Other
    }
}

/// What a snapshot remembers of `path`, whose `metadata` came from `stat` (`follow`) or `lstat`.
///
/// `follow` 只影响 `dev`/`ino` 的取得方式：target 自身跟随符号链接，列目录得到的子项不跟随。
/// 目录的 `size`/`mtime` 一律归零，原因见 `Entry`。
fn entry_of(path: &str, metadata: &Metadata, follow: bool, hash: Option<u64>) -> Entry {
    let kind = kind_of(metadata);
    let (dev, ino) = sys::path_identity(path, metadata, follow);
    let directory = kind == Kind::Directory;
    Entry {
        kind,
        dev,
        ino,
        size: if directory { 0 } else { metadata.len() },
        mtime: if directory {
            (0, 0)
        } else {
            sys::mtime(metadata)
        },
        hash,
    }
}

/// Ancestors of `path`, nearest first, up to the root.
fn ancestors(path: &str) -> Vec<String> {
    Path::new(path)
        .ancestors()
        .skip(1)
        .map(|ancestor| ancestor.to_string_lossy().into_owned())
        .collect()
}

/// 给目录补一个平台分隔符；已经以分隔符结尾时原样返回，避免出现 `//`。
fn with_separator(directory: &str) -> String {
    if directory.ends_with(sys::PATH_SEPARATOR) {
        directory.to_string()
    } else {
        format!("{directory}{}", sys::PATH_SEPARATOR)
    }
}

/// Whether `path` is `ancestor` or below it.
///
/// 前缀比较必须带上分隔符：`/a` 是 `/a/b` 的祖先，但不能把 `/ab` 误判为在 `/a` 之下。
fn is_within(path: &str, ancestor: &str) -> bool {
    path == ancestor || path.starts_with(&with_separator(ancestor))
}

/// 按名字判断是否排除：`hidden` 排除以 `.` 开头的名字，`names` 是精确名字集合；任一命中即排除。
/// 规则只看单个路径组件，不看完整路径，调用方负责把它应用到每一层。
fn excluded(target: &Target, name: &str) -> bool {
    (target.hidden && name.starts_with('.')) || target.names.contains(name)
}

/// JavaScript's default sort: by UTF-16 code units.
///
/// 必须与客户端 `Array.prototype.sort()` 的默认顺序一致；UTF-16 code unit 顺序不同于 UTF-8 字节序，
/// 例如 emoji（代理对 D83D DE00）会排在 U+FF5E 之前，而按 UTF-8 字节比较会排到最后。
fn sort_like_javascript(paths: &mut [String]) {
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// Whether any path, or its nearest existing ancestor, is on a file system that does not report remote changes.
///
/// 网络/用户态文件系统（NFS、SMB、FUSE、9P 等，见 `UNRELIABLE_FILE_SYSTEMS`）能安装 watcher，
/// 但不会报告其他机器上的修改，所以命中时强制 polling。判定方式：
/// 对每个 target 从自身到祖先依次尝试 `statfs`，取第一个成功的候选；全部失败视为可靠
/// （拿不到信息时不改变默认行为）。只在 Linux/Android 上有实际实现。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn any_unreliable(targets: &[Target]) -> bool {
    use std::ffi::CString;
    for target in targets {
        // 先看 target 自身；statfs 失败（路径不存在、无权限等）时逐级退到祖先。
        // 文件系统类型由所在挂载点决定，所以第一个 statfs 成功的候选就是答案。
        for candidate in std::iter::once(target.path.clone()).chain(ancestors(&target.path)) {
            let Ok(name) = CString::new(candidate) else {
                // 路径含内嵌 NUL（非法路径）时无法传给 C，跳过该 target 的探测。
                break;
            };
            // SAFETY: an all-zero statfs is valid output storage.
            let mut info: libc::statfs = unsafe { std::mem::zeroed() };
            // SAFETY: name is NUL-terminated and info is writable for the call.
            if unsafe { libc::statfs(name.as_ptr(), &mut info) } != 0 {
                // 该候选 statfs 失败：继续尝试祖先，而不是立刻判定为可靠。
                continue;
            }
            // f_type 在不同平台宽度不同，统一截到 32 位再查表（表里的魔数都是 32 位）。
            #[allow(clippy::unnecessary_cast)]
            let kind = (info.f_type as u64) & 0xffff_ffff;
            if UNRELIABLE_FILE_SYSTEMS.contains(&kind) {
                return true;
            }
            // 第一个能 statfs 成功的候选已代表该路径所在的挂载点，无需再看更上层祖先。
            break;
        }
    }
    false
}

/// 非 Linux 平台不探测文件系统类型，一律视为可靠；Windows 的强制 polling 在 `run` 里单独判断。
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn any_unreliable(_targets: &[Target]) -> bool {
    false
}

/// 一个已成功安装的 watcher 记录。
struct Installed {
    /// 安装时路径的 `dev`/`ino`；重扫时不同说明该路径已被删除重建（或挂载点更换），
    /// watcher 跟随的是旧 inode，必须替换。
    dev: u64,
    ino: u64,
    /// The watched path with links resolved, as FSEvents spells event paths (`/private/var` for `/var`).
    ///
    /// 只在解析结果与监视路径不同时有值；用于把平台事件里的规范路径翻译回客户端传入的写法。
    canonical: Option<String>,
}

/// 一个 watch 请求的全部可变状态，只在处理该请求的线程里访问，因此不使用 `Arc`/锁。
struct FileWatcher<'a> {
    /// 请求帧 id，所有事件沿用同一个 id，客户端据此把事件归到对应请求。
    id: u32,
    output: &'a Output,
    control: &'a Control,
    targets: Vec<Target>,
    mode: Mode,
    poll_interval: Duration,
    max_directories: usize,
    /// 上一次成功扫描的结果；`sync` 里整体替换。
    snapshot: Snapshot,
    /// `notify` 的 watcher。切到 polling 后置 `None`；此后不再有原生事件，变化改由轮询发现。
    native: Option<RecommendedWatcher>,
    /// 原生事件通道的发送端；watcher 回调持有它的克隆，主循环持有接收端。
    events_sender: Sender<notify::Result<Event>>,
    /// 路径 → 已安装 watcher 的记录。
    installed: HashMap<String, Installed>,
    /// 本轮由原生事件推出的候选变化路径（已经过 `reported` 归一化）。
    events: HashSet<String>,
    /// macOS FSEvents 的 settle 截止时间：watcher 安装后延迟一小段时间再重扫，补上安装前的空隙。
    settle_at: Option<Instant>,
}

impl FileWatcher<'_> {
    /// 发一个 `EVENT` 帧给该请求的客户端。走 `Output::control`，保证事件排在命令的大量输出之前。
    fn send(&self, json: Value) {
        self.output.control(Frame::new(EVENT, self.id, json));
    }

    /// 是否收到取消。
    ///
    /// 只看 `Control::aborted`：普通取消会设置它。`Control::cancel(true)`（`{ mode: "kill" }`）
    /// 只设置 `killed`，本模块不读取该字段，因此 kill 模式不会让 watch 主循环退出；
    /// `docs/wiki/reference/control-protocol-v3.md` 的取消一节只约定"watch 停止并返回 `{}`"，未单列 kill，调用方应使用普通取消。
    fn cancelled(&self) -> bool {
        self.control.aborted.load(Ordering::SeqCst)
    }

    /// An ancestor that changed identity moved every target below it; report those targets.
    ///
    /// 用于把内部路径归一化成客户端关心的路径：
    /// - 路径本身在某个 target 内 → 原样返回；
    /// - 路径是某个 target 的祖先 → 返回该 target 的根（祖先的身份变化会影响整棵 target）；
    /// - 都不匹配 → 原样返回。
    fn reported(&self, path: &str) -> String {
        if self
            .targets
            .iter()
            .any(|target| is_within(path, &target.path))
        {
            return path.to_string();
        }
        self.targets
            .iter()
            .find(|target| is_within(&target.path, path))
            .map_or_else(|| path.to_string(), |target| target.path.clone())
    }

    /// 判断原生事件路径是否属于某个 target 的监视范围。
    /// 调用方（`on_event`）已在之前过滤掉 `Access` 事件。
    ///
    /// 规则（按 target 依次尝试）：
    /// - 路径是 target 的祖先 → 在范围内（祖先的身份变化会移动 target）；
    /// - 路径不在 target 之下 → 跳过；
    /// - 非递归 target 只接受一层子项（相对路径含分隔符即拒绝）；
    /// - 任一路径组件命中该 target 的排除规则 → 跳过。
    fn in_scope(&self, path: &str) -> bool {
        for target in &self.targets {
            if is_within(&target.path, path) {
                return true;
            }
            if !is_within(path, &target.path) || path == target.path {
                continue;
            }
            let relative = &path[with_separator(&target.path).len()..];
            let components: Vec<&str> = relative.split(sys::PATH_SEPARATOR).collect();
            if !target.recursive && components.len() > 1 {
                continue;
            }
            if components.iter().any(|name| excluded(target, name)) {
                continue;
            }
            return true;
        }
        false
    }

    /// An event path in the spelling of the watched path it is under.
    ///
    /// 有些平台会把事件路径规范化为解析链接后的写法（macOS 的 `/var` 实际是 `/private/var`），
    /// 而快照的键是客户端传入的写法。这里在 `installed` 里找"能包含该路径的最长规范前缀"，
    /// 用对应的监视路径前缀替换，保证事件路径与快照键可以直接比较/去重。
    fn watched_spelling(&self, path: &str) -> String {
        let mut best: Option<(&str, &str)> = None;
        for (watched, installed) in &self.installed {
            if let Some(canonical) = &installed.canonical
                && is_within(path, canonical)
                && best.is_none_or(|(_, longest)| canonical.len() > longest.len())
            {
                best = Some((watched, canonical));
            }
        }
        match best {
            Some((watched, canonical)) => format!("{watched}{}", &path[canonical.len()..]),
            None => path.to_string(),
        }
    }
}

/// 解析请求里的 `targets` 数组。
///
/// 默认值：`recursive` 为 `false`，`exclude.hidden` 为 `false`，`exclude.names` 缺失/非数组时为空集。
/// 容忍策略：`names` 里的非字符串项被静默丢弃；缺 `targets` 或某项缺 `path` 都返回同一条
/// `EINVAL`（与参考实现共用一个 `invalid` 闭包，错误文案相同）。
fn parse_targets(json: &Value) -> Result<Vec<Target>, Failure> {
    let invalid = || Failure::new("EINVAL", "watch needs targets");
    json["targets"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|target| {
            Ok(Target {
                path: target["path"].as_str().ok_or_else(invalid)?.to_string(),
                recursive: target["recursive"].as_bool().unwrap_or(false),
                hidden: target["exclude"]["hidden"].as_bool().unwrap_or(false),
                names: target["exclude"]["names"]
                    .as_array()
                    .map(|names| {
                        names
                            .iter()
                            .filter_map(|name| name.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Watch until cancelled: a `ready` event once coverage is established, then `change` events, or an `error` event
/// after which nothing follows.
///
/// `op == "watch"` 的处理函数，也是本模块唯一的公开入口。
///
/// 参数：
/// 同一请求 id 用于 `ready`、`change`、`error` 事件及最终回复。
///
/// 事件序列：首次 `sync` 期间若原生 watcher 安装失败，会先发一次 `overflow`（此时模式已切到 polling）；
/// 随后 `ready`（恰好一次）→ 若干 `change` → 取消时 `result`。
/// 若重扫失败，则先发一次 `error`，随后同样以 `result` 结束，之后不会再有事件。
///
/// 模式选择：显式 `mode` 优先；否则 Windows（watcher 长期占用目录句柄，会阻止重命名）和
/// 不可靠文件系统（见 `any_unreliable`）用 polling，其余用 native。
pub fn run(id: u32, json: &Value, output: &Output, control: &Control) -> Result<Value, Failure> {
    let targets = parse_targets(json)?;
    let poll_interval = if json["pollIntervalMs"].is_null() {
        DEFAULT_POLL_MS
    } else {
        json["pollIntervalMs"]
            .as_u64()
            .filter(|ms| POLL_MS.contains(ms))
            .ok_or_else(|| {
                Failure::new(
                    "EINVAL",
                    "watch pollIntervalMs must be within 10..=86400000",
                )
            })?
    };
    let max_directories = match json["maxDirectories"].as_u64() {
        Some(max) => usize::try_from(max)
            .map_err(|_| Failure::new("EINVAL", "watch maxDirectories is too large"))?,
        None => DEFAULT_MAX_DIRECTORIES,
    };
    let mode = match json["mode"].as_str() {
        Some("native") => Mode::Native,
        Some("polling") => Mode::Polling,
        _ if cfg!(windows) || any_unreliable(&targets) => Mode::Polling,
        _ => Mode::Native,
    };
    let (events_sender, events) = mpsc::channel();
    let mut watcher = FileWatcher {
        id,
        output,
        control,
        targets,
        mode,
        poll_interval: Duration::from_millis(poll_interval),
        max_directories,
        snapshot: Snapshot::new(),
        native: None,
        events_sender,
        installed: HashMap::new(),
        events: HashSet::new(),
        settle_at: None,
    };
    // 首次同步只建立快照和 watcher。
    watcher.sync(false).map_err(|error| error.failure())?;
    // `ready` 必须在首次 sync 之后发：客户端看到它时快照已经可用，之后的变化不会漏。
    watcher.send(json!({ "kind": "ready", "mode": watcher.mode.name() }));
    let mut flush_at: Option<Instant> = None;
    let mut poll_at = Instant::now() + watcher.poll_interval;
    loop {
        if watcher.cancelled() {
            return Ok(json!({}));
        }
        let now = Instant::now();
        // 取所有可能醒来的时间中最早的一个：取消检查、防抖截止、FSEvents settle、轮询到期。
        // `recv_timeout` 到点就返回，避免忙等；没有事件时也按这个节拍检查取消。
        let mut wake = now + CANCEL_POLL;
        for at in [flush_at, watcher.settle_at].into_iter().flatten() {
            wake = wake.min(at);
        }
        if watcher.mode == Mode::Polling {
            wake = wake.min(poll_at);
        }
        match events.recv_timeout(wake.saturating_duration_since(now)) {
            Ok(event) => {
                // 事件只用于"排定一次防抖后的重扫"；真正的变化由 flush 里的快照 diff 决定。
                // 只有 native 模式需要防抖；polling 模式没有原生事件。
                if watcher.on_event(event) && flush_at.is_none() && watcher.mode == Mode::Native {
                    flush_at = Some(Instant::now() + DEBOUNCE);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // watcher 自己持有发送端（`events_sender`），接收端不可能先看到断开。
            Err(RecvTimeoutError::Disconnected) => unreachable!("the watcher holds a sender"),
        }
        let now = Instant::now();
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        let polling_due = watcher.mode == Mode::Polling && poll_at <= now;
        // 事件之外的醒来原因：防抖到期、FSEvents settle 到期、polling 到期。三者任一都触发一次 flush。
        if due(flush_at) || due(watcher.settle_at) || polling_due {
            if due(flush_at) {
                flush_at = None;
            }
            if due(watcher.settle_at) {
                watcher.settle_at = None;
            }
            // flush 只有在发出 `error` 事件后才返回 false：那之后 watcher 已结束。
            if !watcher.flush() {
                return Ok(json!({}));
            }
            if polling_due {
                poll_at = Instant::now() + watcher.poll_interval;
            }
        }
    }
}
