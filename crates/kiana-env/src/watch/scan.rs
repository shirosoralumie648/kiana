//! 扫描监视目标及其祖先，记录目录身份和文件元数据。
//! 比较前后快照，并在原生监视范围扩大时补扫。

use super::{
    Entry, FileWatcher, Kind, Mode, Snapshot, ancestors, denied, entry_of, excluded, kind_of,
    sort_like_javascript, with_separator,
};
use crate::errors::Failure;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::hash::Hasher;
use std::io;
use std::time::{Duration, Instant, SystemTime};

/// macOS: FSEvents streams go live after `watch` returns; a rescan this long after installing watchers catches changes
/// made in between.
const FSEVENTS_SETTLE: Duration = Duration::from_millis(500);
/// In polling mode, recently modified small files are also compared by content.
/// 仅在 polling 模式生效：某些文件系统的 mtime 精度不足以区分连续两次写入，
/// 对"最近修改过且足够小"的文件额外做内容哈希，见 `FileWatcher::record`。
const HASH_MAX_BYTES: u64 = 256 * 1024;
/// 只有 mtime 距现在不超过这个时长的文件才算"最近"；哈希只用于捕捉刚发生、mtime 精度可能不足的改动，
/// 超过这个年龄的文件不再读全文，避免每次轮询都重复读盘。
const HASH_RECENT: Duration = Duration::from_secs(5);
const CHANGE_JSON_BUDGET: usize = 1024 * 1024;

/// A failed initial scan is a request error. A failed rescan is a terminal watch event.
pub(super) enum ScanError {
    Budget { max: usize, path: String },
    Io(io::Error, &'static str, String),
}

impl ScanError {
    pub(super) fn failure(&self) -> Failure {
        match self {
            Self::Budget { max, path } => Failure::new(
                self.code(),
                format!("Watched paths exceed {max} directories"),
            )
            .path(path)
            .extra(json!({ "maxDirectories": max })),
            Self::Io(error, syscall, path) => Failure::io(error, syscall, path),
        }
    }

    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Budget { .. } => "max_directories",
            Self::Io(error, ..) if denied(error) => "permission_denied",
            _ => "invalid",
        }
    }

    pub(super) fn event(&self) -> Value {
        let failure = self.failure();
        if matches!(self, Self::Budget { .. }) {
            let mut event = failure.to_json();
            event["kind"] = json!("error");
            event
        } else {
            json!({ "kind": "error", "code": self.code(), "message": failure.message })
        }
    }
}

pub(super) fn change_event(mut paths: Vec<String>, mode: Mode) -> Value {
    let mut budget = CHANGE_JSON_BUDGET - 64; // Envelope, commas and brackets are charged separately.
    for path in &paths {
        let Ok(value) = serde_json::to_value(path) else {
            return json!({ "kind": "change", "overflow": true, "mode": mode.name() });
        };
        let encoded = kiana_json::js_object::stringify(&value).into_bytes();
        let Some(remaining) = budget.checked_sub(encoded.len() + 1) else {
            return json!({ "kind": "change", "overflow": true, "mode": mode.name() });
        };
        budget = remaining;
    }
    sort_like_javascript(&mut paths);
    json!({ "kind": "change", "paths": paths })
}

/// One scan: the snapshot, and targets that are symbolic links to files, whose files need their own watchers.
///
/// 一次扫描的中间结果：
/// - `snapshot`：本轮视图；
/// - `linked_files`：指向文件的符号链接（target 自身），其内容变化只会以目标文件事件出现，需额外 watch；
/// - `counted`：全局目录预算计数，同一目录只算一次；
/// - `traversed`：`(target 下标, 目录)` 去重，保证同一目录对每个 target 只递归一次；
/// - `listed`：本轮 `lstat` 结果缓存，同一路径被多个 target 看到时避免重复系统调用。
struct Scan {
    snapshot: Snapshot,
    linked_files: HashSet<String>,
    /// Directories counted against the limit, and directories traversed per target.
    counted: HashSet<String>,
    traversed: HashSet<(usize, String)>,
    /// Kinds of listed entries without following links.
    listed: HashMap<String, Kind>,
}

impl FileWatcher<'_> {
    /// 把 `path` 的 `metadata` 记入本轮快照，必要时附带内容哈希。
    ///
    /// polling 模式下的哈希策略：只对"普通文件、大小不超过 `HASH_MAX_BYTES`、mtime 在 `HASH_RECENT` 内"
    /// 的路径读全文算哈希。原因是文件系统 mtime 精度可能不足以区分紧邻的两次写入，
    /// 而大小也可能不变；内容哈希能发现这种改动。读取失败（如文件刚被删除）时 `hash` 保持 `None`，
    /// 退化为只比较元数据，不会让整次扫描失败。
    fn record(&self, scan: &mut Scan, path: &str, metadata: &Metadata, follow: bool) {
        let mut hash = None;
        let recent = metadata
            .modified()
            .map(|modified| {
                SystemTime::now()
                    .duration_since(modified)
                    .map_or(true, |age| age < HASH_RECENT)
            })
            .unwrap_or(false);
        if self.mode == Mode::Polling
            && metadata.is_file()
            && metadata.len() <= HASH_MAX_BYTES
            && recent
        {
            hash = fs::read(path).ok().map(|content| {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                hasher.write(&content);
                hasher.finish()
            });
        }
        scan.snapshot
            .insert(path.to_string(), entry_of(path, metadata, follow, hash));
    }

    /// 把一个目录计入全局预算；超过 `max_directories` 立即失败。
    ///
    /// 预算是所有 target 共享的（`counted` 挂在本次扫描上），为递归扫描与 watcher 安装设置一个保护性上限。
    /// 打开阶段超限变成 `max_directories` 请求错误，后续重扫发同码的 `error` 事件。
    fn count(&self, scan: &mut Scan, path: &str) -> Result<(), ScanError> {
        scan.counted.insert(path.to_string());
        if scan.counted.len() > self.max_directories {
            return Err(ScanError::Budget {
                max: self.max_directories,
                path: path.to_string(),
            });
        }
        Ok(())
    }

    /// 遍历 `directory` 这一层；`index` 是 target 下标，用于按 target 去重。
    ///
    /// 失败策略与参考实现一致：读取失败时，只有 **target 根目录因权限被拒** 才算扫描失败；
    /// 其余情况（根目录在扫描途中消失、子目录不存在/无权限/已不是目录）直接跳过——
    /// 监视一棵树时，子目录被删除或权限收紧不应让整个 watch 结束；其他 IO 错误仍然上抛。
    fn scan_directory(
        &self,
        scan: &mut Scan,
        index: usize,
        directory: &str,
    ) -> Result<(), ScanError> {
        let target = &self.targets[index];
        // 同一目录可能被多个 target 覆盖（target 嵌套）；每个 target 只需遍历一次。
        if !scan.traversed.insert((index, directory.to_string())) {
            return Ok(());
        }
        let skip = |error: io::Error| -> Result<(), ScanError> {
            // The watched directory itself must be readable; below it, unreadable directories are skipped.
            if directory == target.path && denied(&error) {
                return Err(ScanError::Io(error, "scandir", directory.to_string()));
            }
            match error.kind() {
                io::ErrorKind::NotFound
                | io::ErrorKind::PermissionDenied
                | io::ErrorKind::NotADirectory => Ok(()),
                _ => Err(ScanError::Io(error, "scandir", directory.to_string())),
            }
        };
        // 先读完这一层的名字再逐个处理：迭代器自身的错误与 read_dir 的错误走同一 skip 策略；
        // 中途出错时整层放弃（已收集的名字不再处理），等同于"这个目录读不到"。
        let mut names = Vec::new();
        match fs::read_dir(directory) {
            Err(error) => return skip(error),
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => names.push(entry.file_name().to_string_lossy().into_owned()),
                        Err(error) => return skip(error),
                    }
                }
            }
        }
        let prefix = with_separator(directory);
        for name in names {
            if excluded(target, &name) {
                continue;
            }
            let path = format!("{prefix}{name}");
            // 同一路径可能被另一个 target 先看到：复用本轮 `lstat` 缓存，避免重复系统调用。
            let kind = match scan.listed.get(&path) {
                Some(kind) => *kind,
                None => {
                    let Ok(metadata) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    let kind = kind_of(&metadata);
                    scan.listed.insert(path.clone(), kind);
                    // A target's own entry (following links) wins over its listing by another target.
                    // 即：target 自身用 `stat`（跟随链接）写下的条目，不被这里用 `lstat` 的结果覆盖。
                    if !scan.snapshot.contains_key(&path) {
                        self.record(scan, &path, &metadata, false);
                    }
                    kind
                }
            };
            if target.recursive && kind == Kind::Directory {
                self.count(scan, &path)?;
                self.scan_directory(scan, index, &path)?;
            }
        }
        Ok(())
    }

    /// 扫描全部 target，构造一份新快照。
    ///
    /// 对每个 target 依次做三件事：
    /// 1. 记录它的全部祖先（不跟随链接），只保留身份字段——祖先的 dev/ino 变化意味着整棵子树被移动或替换；
    /// 2. 用 `stat` 记录 target 自身（跟随符号链接）；target 暂时不存在时跳过并继续，等待它出现，
    ///    只有权限错误才让扫描失败；若它是"指向文件的符号链接"，记入 `linked_files` 以便单独 watch；
    /// 3. target 是目录时计入预算并递归遍历（是否下探子目录由 `recursive` 决定）。
    ///
    /// 快照的键基于客户端给出的路径写法；祖先条目由 `contains_key` 去重（先写入者生效），
    /// 而 target 自身用 `stat` 写入时会覆盖它先前作为"别人的祖先/子项"留下的条目——
    /// 这正是"跟随符号链接的 target 自身优先"的实现方式。
    fn scan(&self) -> Result<Scan, ScanError> {
        let mut scan = Scan {
            snapshot: Snapshot::new(),
            linked_files: HashSet::new(),
            counted: HashSet::new(),
            traversed: HashSet::new(),
            listed: HashMap::new(),
        };
        for (index, target) in self.targets.iter().enumerate() {
            for ancestor in ancestors(&target.path) {
                if scan.snapshot.contains_key(&ancestor) {
                    continue;
                }
                // Identity only: an ancestor's own timestamps change with every unrelated sibling.
                // 祖先只记录 dev/ino，size/mtime 归零，避免无关兄弟的创建/删除/改名被误报成变化。
                // 取不到祖先 metadata 时直接跳过（不视为失败）：只有 target 自身不可读才是致命错误。
                if let Ok(metadata) = fs::symlink_metadata(&ancestor) {
                    let entry = Entry {
                        size: 0,
                        mtime: (0, 0),
                        ..entry_of(&ancestor, &metadata, false, None)
                    };
                    scan.snapshot.insert(ancestor, entry);
                }
            }
            // The target may be a symbolic link to what is watched; follow it. A missing target is watched for its
            // creation; one that cannot be reached for lack of permission fails.
            // 注意这里是 `stat`（跟随链接）：监视的是链接指向的对象，而不是链接本身。
            let metadata = match fs::metadata(&target.path) {
                Ok(metadata) => metadata,
                Err(error) if denied(&error) => {
                    return Err(ScanError::Io(error, "stat", target.path.clone()));
                }
                // 其他错误（ENOENT 等）视为"暂时不存在"：保留 target，等它创建后由事件/轮询发现。
                Err(_) => continue,
            };
            self.record(&mut scan, &target.path, &metadata, true);
            if metadata.is_file()
                && fs::symlink_metadata(&target.path)
                    .is_ok_and(|link| link.file_type().is_symlink())
            {
                // 指向文件的符号链接：其内容变化以目标文件事件出现，不在链接所在目录的事件里。
                scan.linked_files.insert(target.path.clone());
            }
            if metadata.is_dir() {
                self.count(&mut scan, &target.path)?;
                self.scan_directory(&mut scan, index, &target.path)?;
            }
        }
        Ok(scan)
    }

    /// 比较两次快照，返回变化路径的集合（可能重复，调用方用 `HashSet` 去重）。
    ///
    /// 两个方向都要看：新快照里新增或值不同的路径，以及旧快照里有、新快照里已消失的路径。
    /// "值不同"由 `Entry` 的 `PartialEq` 决定（目录只看 dev/ino）。每条路径都先经过 `reported`，
    /// 这样祖先身份变化会落到某个 target 根上。注意落到哪一个由 `targets` 数组顺序决定：
    /// `reported` 用 `find` 返回第一个包含该路径的 target，而不是层级上最外层的 target
    /// （例如 targets 为 `["/a/b", "/a"]` 时，`"/"` 的祖先变化报告的是 `"/a/b"`）。
    fn diff(&self, previous: &Snapshot, next: &Snapshot) -> Vec<String> {
        let mut changed = Vec::new();
        for (path, entry) in next {
            if previous.get(path) != Some(entry) {
                changed.push(self.reported(path));
            }
        }
        for path in previous.keys() {
            if !next.contains_key(path) {
                changed.push(self.reported(path));
            }
        }
        changed
    }

    /// Rescan, report differences, and install watchers for new directories, rescanning until none are new.
    ///
    /// 为什么需要循环：一个刚创建并立刻写入内容的新目录，在第一轮扫描时还没有它的 watcher；
    /// 只有再扫一轮（此时 `report` 已为 true）才能把这段写入算进差异。最多 10 轮，避免与
    /// 持续变动的目录树形成无限循环。
    ///
    /// `report == false` 用于首次打开：只建立快照，不报告差异，否则所有已存在的文件都会被当成"新增"。
    /// 返回本次发现的变化路径；扫描失败原样上抛，由调用方决定变成请求错误还是 `error` 事件。
    pub(super) fn sync(&mut self, mut report: bool) -> Result<HashSet<String>, ScanError> {
        let mut changed = HashSet::new();
        for _ in 0..10 {
            if self.cancelled() {
                break;
            }
            let scan = self.scan()?;
            if report {
                changed.extend(self.diff(&self.snapshot, &scan.snapshot));
            }
            self.snapshot = scan.snapshot;
            // polling 没有 watcher 需要协调，扫一轮即可；native 下若没有新增 watcher，快照已稳定。
            if self.mode == Mode::Polling || !self.reconcile(&scan.linked_files) {
                break;
            }
            if cfg!(target_os = "macos") {
                self.settle_at = Some(Instant::now() + FSEVENTS_SETTLE);
            }
            // Something written into a new directory before its watcher existed shows up in the next round.
            // 首轮之后都报告差异，逐轮累积，调用方最终拿到的是并集。
            report = true;
        }
        Ok(changed)
    }

    /// Rescan and report what changed; an error ends the watcher.
    ///
    /// 步骤：
    /// 1. 先取走 `events`（本轮事件已消费，无论成败都不留到下一轮）；
    /// 2. `sync(true)` 重扫并 diff；
    /// 3. 合并 diff 与事件路径、按 JS 顺序排序；非空且未取消才发 `change`；
    ///    取消后不再发事件，避免客户端已经关闭请求还收到帧。
    /// 4. 成功返回 `true`；扫描失败发 `error` 事件并返回 `false`，调用方据此结束整个 watch。
    pub(super) fn flush(&mut self) -> bool {
        let events = std::mem::take(&mut self.events);
        match self.sync(true) {
            Ok(mut changed) => {
                changed.extend(events);
                if !changed.is_empty() && !self.cancelled() {
                    self.send(change_event(changed.into_iter().collect(), self.mode));
                }
                true
            }
            Err(error) => {
                self.send(error.event());
                false
            }
        }
    }
}
