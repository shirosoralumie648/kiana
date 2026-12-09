//! 安装和更新原生文件系统监视器。
//! 处理原生事件，并在监视失败时切换为轮询。

use super::{FileWatcher, Installed, Kind, Mode, ancestors, is_within};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

impl FileWatcher<'_> {
    /// Watch every existing ancestor of each target, each target directory, each target that links to a file, and on
    /// Linux each directory below a recursive target (elsewhere one recursive watcher per target). Returns whether a
    /// watcher was added.
    /// 返回 `true` 表示本轮装了新 watcher，`sync` 会再扫一轮补齐间隙内的变化。
    ///
    /// 三类需要 watch 的路径：
    /// 1. 每个 target 的已存在祖先目录：祖先的身份变化（改名、删除、移动）会影响它下面的 target，
    ///    必须在祖先上装 watcher 才能观察到；
    /// 2. target 目录本身，以及指向文件的符号链接（其内容变化只会以目标文件事件出现）；
    /// 3. Linux/Android 上代码选择逐目录安装（`per_directory`）：递归 target 下已经知道的每个子目录
    ///    各装一个非递归 watcher；其他平台每个 target 一个 watcher，是否递归由 `target.recursive`
    ///    决定（默认 `false` 的 target 得到的是非递归 watcher，而不是递归 watcher）。
    pub(super) fn reconcile(&mut self, linked_files: &HashSet<String>) -> bool {
        let per_directory = cfg!(any(target_os = "linux", target_os = "android"));
        // 值表示安装时是否使用递归模式：祖先目录一律非递归；target 目录在非 Linux 平台按自身
        // `recursive` 决定，在 Linux 上 target 目录本身也非递归（子目录逐项加入）。
        let mut wanted: HashMap<String, bool> = linked_files
            .iter()
            .map(|path| (path.clone(), false))
            .collect();
        for target in &self.targets {
            for ancestor in ancestors(&target.path) {
                if self
                    .snapshot
                    .get(&ancestor)
                    .is_some_and(|entry| entry.kind == Kind::Directory)
                {
                    wanted.entry(ancestor).or_insert(false);
                }
            }
            // target 不存在、或不是目录（普通文件、指向文件的链接等）时没有子树要 watch；
            // 指向文件的链接已由 `linked_files` 单独加入 `wanted`。
            if self
                .snapshot
                .get(&target.path)
                .is_none_or(|entry| entry.kind != Kind::Directory)
            {
                continue;
            }
            wanted.insert(target.path.clone(), target.recursive && !per_directory);
            if target.recursive && per_directory {
                for (path, entry) in &self.snapshot {
                    if entry.kind == Kind::Directory
                        && *path != target.path
                        && is_within(path, &target.path)
                    {
                        wanted.insert(path.clone(), false);
                    }
                }
            }
        }
        // Gone, or replaced: a watcher follows the directory it was installed on, not the path.
        // watcher 绑定的是安装时的 inode：路径仍在但 dev/ino 变了（删除后同名重建、挂载点更换），
        // 旧 watcher 已经看不到新目录，必须卸载后重装。
        let stale: Vec<String> = self
            .installed
            .iter()
            .filter(|(path, installed)| {
                !wanted.contains_key(*path)
                    || self.snapshot.get(*path).is_none_or(|entry| {
                        entry.dev != installed.dev || entry.ino != installed.ino
                    })
            })
            .map(|(path, _)| path.clone())
            .collect();
        for path in stale {
            self.installed.remove(&path);
            if let Some(native) = &mut self.native {
                let _ = native.unwatch(Path::new(&path));
            }
        }
        let mut added = false;
        for (path, recursive) in wanted {
            let Some(entry) = self.snapshot.get(&path) else {
                continue;
            };
            if self.installed.contains_key(&path) {
                continue;
            }
            let (dev, ino) = (entry.dev, entry.ino);
            if self.native.is_none() {
                let sender = self.events_sender.clone();
                // 回调用克隆的发送端把事件送回主循环线程；接收端断开时 `send` 只返回错误，被丢弃。
                match RecommendedWatcher::new(
                    move |event| drop(sender.send(event)),
                    notify::Config::default(),
                ) {
                    Ok(native) => self.native = Some(native),
                    Err(_) => {
                        // 连 watcher 实例都建不起来：原生模式不可用，整个请求退化为 polling。
                        self.switch_to_polling();
                        return false;
                    }
                }
            }
            let mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            match self.native.as_mut().unwrap().watch(Path::new(&path), mode) {
                Ok(()) => {
                    // 记录规范路径（解析符号链接后的写法），事件来自平台时用它翻译回监视路径。
                    // 与原路径相同则不存：翻译时两者没有区别，`watched_spelling` 无需为它比较。
                    let canonical = fs::canonicalize(&path)
                        .ok()
                        .map(|canonical| canonical.to_string_lossy().into_owned())
                        .filter(|canonical| *canonical != path);
                    self.installed.insert(
                        path,
                        Installed {
                            dev,
                            ino,
                            canonical,
                        },
                    );
                    added = true;
                }
                Err(error) => {
                    let gone = match &error.kind {
                        notify::ErrorKind::PathNotFound => true,
                        notify::ErrorKind::Io(io) => {
                            matches!(
                                io.kind(),
                                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                            )
                        }
                        _ => false,
                    };
                    // Out of watches or unsupported: compare snapshots from now on, and say coverage was uncertain.
                    // 路径只是暂时消失/无权限：跳过，不切模式，下一轮扫描会重试安装。
                    if !gone {
                        // 其他错误（如 ENOSPC 耗尽 watch 配额、平台不支持递归）意味着原生覆盖不可靠：
                        // 切到 polling，并先发 `overflow` 告诉客户端这段时间的事件不可信。
                        self.switch_to_polling();
                        return false;
                    }
                }
            }
        }
        added
    }

    /// 从原生事件模式退化为轮询模式。
    ///
    /// 顺序与实现一致：先把 `mode` 置为 `Polling`、`native` 置 `None`、`installed` 清空，
    /// 最后才发一个 `{ kind: "change", overflow: true, mode: "polling" }`。`overflow` 的含义是
    /// "这段时间的覆盖不可靠，请做一次全量重扫"，客户端据此重新拉取完整状态。
    /// 清空 `native` 后不会再产生新的原生事件，变化改由轮询发现；但 `events` 通道里已经入队的
    /// 旧事件仍会被 `run` 的主循环取出交给 `on_event`（那里无条件处理，只是模式不再是 `Native`，
    /// 因此不会据此安排防抖重扫），仍可能并入下一次 `change` 的路径集合。
    /// 幂等：已经是 polling 时直接返回，不会重复发 `overflow`。
    fn switch_to_polling(&mut self) {
        if self.mode == Mode::Polling {
            return;
        }
        self.mode = Mode::Polling;
        self.native = None;
        self.installed.clear();
        self.send(json!({ "kind": "change", "overflow": true, "mode": "polling" }));
    }

    /// Note a native event; returns whether it calls for a rescan.
    /// 返回值只表示"是否需要安排一次 flush"，不表示是否真的发现了变化。
    ///
    /// 处理顺序：
    /// 1. 事件本身是错误（`notify::Result::Err`）→ 移除相关路径的安装记录并安排重扫，重扫会按需重装 watcher；
    /// 2. `Access` 类事件（打开、关闭、读取等）不表示内容变化，直接忽略；
    /// 3. `need_rescan()`（事件队列溢出等）或路径为空 → 必须重扫；
    /// 4. 其余事件逐路径翻译写法、按 `in_scope` 过滤、经 `reported` 归一化后放入 `events`。
    pub(super) fn on_event(&mut self, event: notify::Result<Event>) -> bool {
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                // A watched directory that disappears or fails: rescan, which also replaces its watcher.
                for path in &error.paths {
                    self.installed.remove(&*path.to_string_lossy());
                }
                return true;
            }
        };
        // Reads are not changes (libuv does not ask for them).
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        // 事件流不可靠（如内核队列溢出）或没有给出路径：无法判断具体变化，直接整树重扫。
        if event.need_rescan() || event.paths.is_empty() {
            return true;
        }
        let mut flush = false;
        for path in &event.paths {
            let path = self.watched_spelling(&path.to_string_lossy());
            // Events about unrelated siblings of an ancestor, or about excluded entries, are ignored.
            if self.in_scope(&path) {
                let reported = self.reported(&path);
                self.events.insert(reported);
                flush = true;
            }
        }
        flush
    }
}
