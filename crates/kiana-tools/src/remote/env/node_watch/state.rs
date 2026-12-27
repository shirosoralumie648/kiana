use super::*;

/// （见 `metadata_dev`/`metadata_ino`），身份比较因此无法发现同路径替换。
#[derive(Debug, Clone, Copy)]
pub(super) struct Installed {
    pub(super) dev: u64,
    pub(super) ino: u64,
}

/// 首个相关 notify 事件到重扫之间的固定延迟：同一批写入通常落在窗口内，只扫一次。
/// 窗口内再来事件不会顺延（`run_driver` 只在 `flush_at` 为空时设置），因此持续写入时两次
/// 去抖重扫至少相隔 50 ms；poll/settle 触发的扫描不受此限。
/// 句柄与 driver 之间共享的少量状态。
///
/// - `mode`：让 `NodeFileWatcher::mode()` 不触碰 driver 就能读到当前模式（driver 内另有
///   同名的普通字段，切换时必须同时更新两处）；
/// - `closed`：回调、扫描与 driver 循环的快速退出标志；
/// - `overflow`：事件队列满时由 notify 回调置位，driver 据此补一次去抖重扫；
/// - `shutdown`：`close` 用它唤醒阻塞在 `select!` 里的 driver。
///
/// `mode`/`closed`/`overflow` 用 `SeqCst` 读写；`shutdown` 是 `CancellationToken`（`cancel`/`cancelled`）。
pub(super) struct Shared {
    pub(super) mode: AtomicU8,
    pub(super) closed: AtomicBool,
    pub(super) overflow: AtomicBool,
    pub(super) shutdown: CancellationToken,
}

/// `WatchMode` 在 `AtomicU8` 里的编码；`mode_from_u8` 把其他值都当作 `Native`。
pub(super) fn mode_to_u8(mode: WatchMode) -> u8 {
    match mode {
        WatchMode::Native => 0,
        WatchMode::Polling => 1,
    }
}

pub(super) fn mode_from_u8(value: u8) -> WatchMode {
    if value == 1 {
        WatchMode::Polling
    } else {
        WatchMode::Native
    }
}

/// notify 线程送来的原始事件（成功或错误）。
pub(super) enum DriverMessage {
    Fs(notify::Result<Event>),
}

/// `reconcile_watchers` 的结果。
pub(super) enum ReconcileOutcome {
    /// 是否至少新增了一个 watcher；`true` 时 `sync` 会再扫一轮。
    Added(bool),
    /// 无法安装原生 watcher，调用方应切换到轮询。
    SwitchToPolling,
}

/// driver 独占的可变状态。
///
/// 除 `shared` 外不跨任务共享：driver 启动后由它独占，所有方法都在 driver 任务里调用
/// （例外是 `open` 的首轮 `sync`，发生在 `open` 的调用者任务上），因此没有内部锁。
pub(super) struct State {
    pub(super) shared: Arc<Shared>,
    pub(super) targets: Vec<ResolvedTarget>,
    pub(super) on_change: WatchCallback,
    pub(super) poll_interval: Duration,
    pub(super) max_directories: usize,
    pub(super) mode: WatchMode,
    /// notify watcher 本身；polling 模式或切换后为 `None`。
    pub(super) watcher: Option<RecommendedWatcher>,
    /// watcher 路径 → 安装时看到的目录身份。
    pub(super) installed: HashMap<String, Installed>,
    /// 上一次成功扫描的快照；diff 的基线。
    pub(super) snapshot: HashMap<String, Entry>,
    /// 上一次扫描中"指向文件的符号链接" target。
    pub(super) linked_files: HashSet<String>,
    /// notify 事件已经指出、但尚未随 `Paths` 投递的上报路径。
    pub(super) events: HashSet<String>,
    /// macOS 上本轮新增 watcher 后由 `sync` 置位，driver 据此安排一次 settle 重扫。
    pub(super) settle_requested: bool,
}

impl State {
    pub(super) fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// 同时更新 driver 内字段与共享原子值；两处不一致会让 `mode()` 返回过期模式。
    pub(super) fn set_mode(&mut self, mode: WatchMode) {
        self.mode = mode;
        self.shared.mode.store(mode_to_u8(mode), Ordering::SeqCst);
    }

    /// 投递一次变化；关闭后与回调 panic 都被吞掉。
    ///
    /// 通常只在 driver 任务里调用；例外是 `open` 的首轮同步若发生降级，`Overflow` 会在
    /// `open` 返回之前、调用者任务上投递。
    ///
    /// `catch_unwind` + `AssertUnwindSafe` 用来对齐 TS `#deliver` 的 try/catch：回调即使
    /// panic，也不会终止 driver；首轮同步期间（`open` 返回前）发生 panic 时也不会从
    /// `open` 逃逸给调用者。
    pub(super) fn deliver(&self, change: WatchChange) {
        if self.is_closed() {
            return;
        }
        let callback = self.on_change.clone();
        // 回调抛错不能停止观察（TS 的 `#deliver` 吞掉异常）。
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(change)));
    }

    /// 标记关闭并释放 watcher/安装记录；不投递任何变化。
    pub(super) fn stop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        self.watcher = None;
        self.installed.clear();
    }

    fn scan(&self) -> Result<Scan, ScanError> {
        Scanner::new(self).run()
    }

    /// 重扫、报告差异、为新目录安装 watcher，直到没有新目录（最多 10 轮）。
    ///
    /// # 参数
    /// `report` 只影响第一轮：为 `false` 时首轮只建立覆盖，不把 diff 收进 `changed`
    /// （`open` 用这种方式初始化）；只要循环继续，后续轮次都会报告。
    ///
    /// # 每轮状态机
    /// 1. `scan()`；若期间已关闭则直接退出（不安装 watcher、不采纳快照）。
    /// 2. `report` 为真时对 `diff(旧快照, 新快照)` 的每个路径做 `reported` 归并。
    /// 3. polling 模式跳过 watcher 调和；native 模式调用 `reconcile_watchers`。
    /// 4. 采纳新快照，然后看调和结果：
    ///    - `Added(false)`：没有新 watcher，结束；
    ///    - `Added(true)`：macOS 记账一次 settle；继续下一轮（`report` 置真），让新目录
    ///      watcher 安装前写进去的内容在下一轮 diff 中出现；
    ///    - `SwitchToPolling`：投递 `Overflow` 后结束。
    ///
    /// 扫描错误原样向上返回，旧快照保持不变（调用方决定是 `open` 失败还是 `WatchChange::Error`）。
    pub(super) fn sync(&mut self, report: bool) -> Result<SyncOutcome, ScanError> {
        let mut changed: HashSet<String> = HashSet::new();
        let mut switched = false;
        let mut report = report;
        for _ in 0..10 {
            if self.is_closed() {
                break;
            }
            let scan = self.scan()?;
            // 扫描期间被关闭：这里再检查一次，避免为即将丢弃的状态安装 watcher。
            if self.is_closed() {
                break;
            }
            if report {
                for path in diff(&self.snapshot, &scan.snapshot) {
                    let reported = self.reported(&path);
                    changed.insert(reported);
                }
            }
            let outcome = if self.mode == WatchMode::Polling {
                ReconcileOutcome::Added(false)
            } else {
                self.reconcile_watchers(&scan.snapshot, &scan.linked_files)
            };
            self.snapshot = scan.snapshot;
            self.linked_files = scan.linked_files;
            match outcome {
                ReconcileOutcome::Added(false) => break,
                ReconcileOutcome::Added(true) => {
                    if cfg!(target_os = "macos") {
                        self.settle_requested = true;
                    }
                }
                ReconcileOutcome::SwitchToPolling => {
                    self.switch_to_polling();
                    switched = true;
                    break;
                }
            }
            // 在新目录 watcher 存在之前写入的内容会在下一轮出现。
            report = true;
        }
        Ok(SyncOutcome { changed, switched })
    }

    /// 把一条变化路径归并成上报路径。
    ///
    /// 规则：
    /// - 路径在某 target 之内（target 是它的祖先）→ 原样上报；
    /// - 否则路径是某 target 的祖先（target 随祖先被移动/重建）→ 上报该 target；
    /// - 都不是 → 原样上报。
    ///
    /// 被上报的祖先路径会覆盖它下面的所有 target，调用方（`covers` 类消费方）按祖先展开。
    fn reported(&self, path: &str) -> String {
        if self
            .targets
            .iter()
            .any(|target| is_within(path, &target.path))
        {
            return path.to_owned();
        }
        self.targets
            .iter()
            .find(|target| is_within(&target.path, path))
            .map(|target| target.path.clone())
            .unwrap_or_else(|| path.to_owned())
    }

    /// 让已安装的 watcher 集合与本次快照一致，返回是否需要重扫或降级。
    ///
    /// 需要 watcher 的路径（值表示是否用递归 watcher）：
    /// - `linked_files` 里的链接（非递归）；
    /// - 每个 target 已存在的目录祖先（非递归）；
    /// - 目录 target 本身：非递归 target 用非递归 watcher；递归 target 在 Linux/Android
    ///   之外用一个递归 watcher，在 Linux/Android 上因为 inotify 只监视单个目录（libuv 的
    ///   `fs.watch` 也同样不递归），改为给树内每个目录各装一个非递归 watcher；
    /// - 同一路径既是某 target 的祖先又是另一个 target 的根时，根那次写入的 `recursive`
    ///   覆盖祖先阶段的 `false`。
    ///
    /// 移除条件：不再需要，或快照中该路径的 `dev`/`ino` 与安装时不同（路径被另一个条目
    /// 替换，旧 watcher 仍跟着旧 inode）。`unwatch` 的错误被忽略。
    ///
    /// 安装失败：`PathNotFound` 与 `NotFound`/`PermissionDenied` 忽略（路径在安装前消失，
    /// 下次 sync 再试）；其他错误（watch 配额、后端不支持）返回 `SwitchToPolling`。
    /// `watcher` 为 `None`（如 `inotify_init` 失败）同样返回 `SwitchToPolling`。
    pub(super) fn reconcile_watchers(
        &mut self,
        snapshot: &HashMap<String, Entry>,
        linked_files: &HashSet<String>,
    ) -> ReconcileOutcome {
        let mut wanted: HashMap<String, bool> = HashMap::new();
        for path in linked_files {
            wanted.insert(path.clone(), false);
        }
        let per_directory = cfg!(any(target_os = "linux", target_os = "android"));
        for target in &self.targets {
            // 祖先目录的事件覆盖它下面的 target；只给已存在的目录装 watcher。
            for ancestor in ancestors_of(&target.path) {
                if snapshot.get(&ancestor).map(|entry| entry.kind) == Some(EntryKind::Directory)
                    && !wanted.contains_key(&ancestor)
                {
                    wanted.insert(ancestor, false);
                }
            }
            if snapshot.get(&target.path).map(|entry| entry.kind) != Some(EntryKind::Directory) {
                continue;
            }
            let recursive_root = target.recursive && !per_directory;
            wanted.insert(target.path.clone(), recursive_root);
            if target.recursive && per_directory {
                // inotify 只监视单个目录；libuv 的 fs.watch 在 Linux 也不支持 recursive，
                // 因此与 TS 一样逐个目录安装非递归 watcher。
                for (path, entry) in snapshot {
                    if entry.kind == EntryKind::Directory
                        && path != &target.path
                        && is_within(path, &target.path)
                    {
                        wanted.insert(path.clone(), false);
                    }
                }
            }
        }
        let installed_paths: Vec<String> = self.installed.keys().cloned().collect();
        for path in installed_paths {
            let entry = snapshot.get(&path);
            let keep = wanted.contains_key(&path)
                && entry.is_some_and(|entry| {
                    let installed = self.installed[&path];
                    entry.dev == installed.dev && entry.ino == installed.ino
                });
            if !keep {
                if let Some(watcher) = self.watcher.as_mut() {
                    let _ = watcher.unwatch(StdPath::new(&path));
                }
                self.installed.remove(&path);
            }
        }
        let mut added = false;
        for (path, recursive) in wanted {
            let Some(entry) = snapshot.get(&path) else {
                continue;
            };
            if self.installed.contains_key(&path) {
                continue;
            }
            let Some(watcher) = self.watcher.as_mut() else {
                // 没有全局 watcher（例如 `inotify_init` 失败）：与 TS 的逐目录
                // `fs.watch` 失败一样退回轮询。
                return ReconcileOutcome::SwitchToPolling;
            };
            let recursive_mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            match watcher.watch(StdPath::new(&path), recursive_mode) {
                Ok(()) => {
                    self.installed.insert(
                        path,
                        Installed {
                            dev: entry.dev,
                            ino: entry.ino,
                        },
                    );
                    added = true;
                }
                Err(error) => {
                    // 超出 watch 配额或不支持：改为快照对比，并声明覆盖范围不确定。
                    if !is_ignorable_watch_error(&error) {
                        return ReconcileOutcome::SwitchToPolling;
                    }
                }
            }
        }
        ReconcileOutcome::Added(added)
    }

    /// 一次性降级为轮询：丢掉原生 watcher、清空安装记录，并投递 `Overflow` 表示此前的
    /// 事件覆盖可能不完整。不会自动切回 `Native`。
    ///
    /// 定时器的重置不在这里做：driver 每轮末尾看到 `mode == Polling` 会清掉去抖/settle，
    /// 并补上轮询定时器。
    pub(super) fn switch_to_polling(&mut self) {
        if self.mode == WatchMode::Polling {
            return;
        }
        self.set_mode(WatchMode::Polling);
        self.watcher = None;
        self.installed.clear();
        self.deliver(WatchChange::Overflow);
    }

    /// 处理一条 notify 事件；返回是否需要安排一次去抖重扫。
    ///
    /// - 成功事件：只接受 Create/Modify/Remove 与 Rescan 请求（见 `is_watched_event`）；
    ///   `paths` 为空表示"整个目录变化"（libuv 的 filename 为 null），仍需要重扫；其余每条
    ///   路径先按 `linked_files` 精确匹配，再按 `in_scope` 过滤，最后用 `reported` 归并进
    ///   `events`。任一相关路径都会返回 `true`。
    /// - 错误事件：按 `error.paths` 移除对应安装项（目录可能已消失），总是返回 `true`，
    ///   让重扫重建 watcher 或暴露真正的错误。
    pub(super) fn handle_event(&mut self, result: notify::Result<Event>) -> bool {
        if self.is_closed() {
            return false;
        }
        match result {
            Ok(event) => {
                // libuv 的 inotify mask 只订阅 ATTRIB/CREATE/MODIFY/DELETE/DELETE_SELF/
                // MOVE_SELF/MOVED_FROM/MOVED_TO，没有 IN_OPEN/IN_CLOSE_WRITE；notify 会为
                // 它们产生 `Access` 事件，而扫描本身（readdir）就会打开被监视目录、触发
                // `Access(Open)`。只接受 Create/Modify/Remove 与“重扫”请求，否则空闲时永远
                // 有"变化"。
                if !is_watched_event(&event) {
                    return false;
                }
                if event.paths.is_empty() {
                    return true;
                }
                let mut relevant_any = false;
                for path in &event.paths {
                    let path = path.to_string_lossy().into_owned();
                    // 被链接的文件变化不是链接所在目录的事件：报告 target。
                    if self.linked_files.contains(&path) {
                        self.events.insert(path);
                        relevant_any = true;
                        continue;
                    }
                    if self.in_scope(&path) {
                        let reported = self.reported(&path);
                        self.events.insert(reported);
                        relevant_any = true;
                    }
                }
                relevant_any
            }
            Err(error) => {
                // 目录消失或失败：重扫会重建 watcher。
                for path in &error.paths {
                    let path = path.to_string_lossy().into_owned();
                    if self.installed.remove(&path).is_some()
                        && let Some(watcher) = self.watcher.as_mut()
                    {
                        let _ = watcher.unwatch(StdPath::new(&path));
                    }
                }
                true
            }
        }
    }

    /// 事件路径是否落在某个 target 的观察范围内。
    ///
    /// 两种接受情况：
    /// - 路径是 target 本身或其祖先：它的变化可能移动/重建整个 target；
    /// - 路径在 target 之下：非递归 target 只接受直接子项，并且相对路径的任一组件命中
    ///   排除规则（隐藏名或名单）就不接受。
    ///
    /// 祖先目录的事件会带来无关兄弟路径，必须先过滤，否则排除项也会被上报
    /// （一致性用例 `watch skips excluded entries and reports a rename out of them` 锁定）。
    fn in_scope(&self, path: &str) -> bool {
        for target in &self.targets {
            if is_within(&target.path, path) {
                return true;
            }
            if !is_within(path, &target.path) || path == target.path {
                continue;
            }
            let relative_target = platform_relative(&target.path, path);
            let components: Vec<&str> = relative_target.split(platform_sep()).collect();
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

    /// 重扫并投递差异；错误时投递 `{ error }` 并停止。
    ///
    /// 顺序：先取走 `events`（notify 事件已经指出的上报路径），再 `sync(true)`；两者合并后
    /// 非空才按 UTF-16 码元排序并投递一次 `WatchChange::Paths`。扫描失败时事件被丢弃，
    /// 投递 `WatchChange::Error` 后 `stop()`——此后不会再有回调（与 TS 的 `#flush` 一致）。
    ///
    /// 返回值描述本次 flush 造成的状态变化；`run_driver` 目前不读它，而是直接检查
    /// `state.is_closed()` 与 `state.mode`。
    pub(super) fn flush(&mut self) -> FlushOutcome {
        let events: Vec<String> = self.events.drain().collect();
        let outcome = match self.sync(true) {
            Ok(outcome) => outcome,
            Err(error) => {
                let file_error = scan_error_for_flush(error);
                self.deliver(WatchChange::Error(file_error));
                self.stop();
                return FlushOutcome::Stopped;
            }
        };
        let mut changed = outcome.changed;
        for path in events {
            changed.insert(path);
        }
        if !changed.is_empty() {
            let mut paths: Vec<String> = changed.into_iter().collect();
            sort_paths_utf16(&mut paths);
            self.deliver(WatchChange::Paths(paths));
        }
        if outcome.switched {
            FlushOutcome::SwitchedToPolling
        } else {
            FlushOutcome::Continue
        }
    }

    /// 读取并清除 settle 请求（macOS 新增 watcher 后由 driver 安排一次延迟重扫）。
    pub(super) fn take_settle_request(&mut self) -> bool {
        std::mem::take(&mut self.settle_requested)
    }
}

/// 一次 `sync` 的结果：变化路径（已经过 `reported` 归并）与是否降级到轮询。
pub(super) struct SyncOutcome {
    pub(super) changed: HashSet<String>,
    pub(super) switched: bool,
}

/// `flush` 的结果。
///
/// `run_driver` 目前忽略它，改为检查 `State` 的 `closed`/`mode` 字段；当前调用方
/// （`run_driver` 与仓库内测试）都不使用该返回值。
pub(super) enum FlushOutcome {
    /// 继续当前模式。
    Continue,
    /// 本次 flush 中降级到了轮询。
    SwitchedToPolling,
    /// 扫描失败，观察已停止。
    Stopped,
}
