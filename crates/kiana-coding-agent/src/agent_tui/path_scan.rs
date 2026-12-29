//! 路径索引：Git 文件清单与后台目录扫描，边扫边把路径写进共享结构。
use super::paths::{Kind, choice_for};
use super::*;
use kiana_tui::fuzzy::fuzzy_match;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// 扫描时要跳过的目录名（Git 清单里可能仍然带着它们，走一遍同样过滤）。
const SKIPPED_DIRS: [&str; 5] = [".git", "node_modules", "target", ".venv", "__pycache__"];
/// 真正有上限时的安全阀，命中后菜单会写明只找了多少。
const SCAN_PATHS: usize = 500_000;
const SCAN_BYTES: usize = 64 * 1024 * 1024;
const SCAN_BATCH: usize = 512;

fn usable(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('"')
        && !path.chars().any(char::is_control)
        && crate::terminal_ui::clean(path) == path
}

/// 中间目录段命中跳过名单才算；同名的普通文件（如根下的 `target`）不算。
fn skipped(path: &str) -> bool {
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() && SKIPPED_DIRS.contains(&part) {
            return true;
        }
    }
    false
}

fn skipped_name(name: Option<&str>) -> bool {
    name.is_some_and(|n| SKIPPED_DIRS.contains(&n))
}

#[derive(Clone)]
struct Entry {
    path: Arc<str>,
    lower: Arc<str>,
    name: Arc<str>,
}

#[derive(Default)]
struct IndexState {
    entries: Arc<Vec<Entry>>,
    bytes: usize,
    seen: HashSet<String>,
}

pub(super) struct Index {
    pub(super) root: String,
    state: Mutex<IndexState>,
    pub(super) scanned: AtomicUsize,
    pub(super) finished: AtomicBool,
    limited: AtomicBool,
    cancelled: AtomicBool,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    done: Condvar,
    done_lock: Mutex<()>,
}

/// worker 结束（包括 panic）时也要把 `finished` 置位，菜单才不会一直“还在找”。
struct Finish<'a>(&'a Index);

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.0.mark_finished();
    }
}

impl Index {
    pub(super) fn new(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            root: root.to_string_lossy().into_owned(),
            state: Mutex::new(IndexState::default()),
            scanned: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            limited: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            worker: Mutex::new(None),
            done: Condvar::new(),
            done_lock: Mutex::new(()),
        })
    }

    fn mark_finished(&self) {
        let _guard = self.done_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.finished.store(true, Ordering::SeqCst);
        self.done.notify_all();
    }

    /// 等 worker 把 `finished` 置位；返回是否已结束。测试和取消时等事件用，不轮询。
    pub(super) fn wait_until_finished(&self, timeout: Duration) -> bool {
        let guard = self.done_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .done
            .wait_timeout_while(guard, timeout, |_| !self.finished.load(Ordering::SeqCst))
            .unwrap_or_else(|e| e.into_inner());
        drop(guard);
        self.finished.load(Ordering::SeqCst)
    }

    /// 起一个后台线程扫描 root，边扫边把结果写进共享结构；调用方立刻返回。
    pub(super) fn spawn(root: &Path) -> Arc<Self> {
        let index = Self::new(root);
        let worker = Arc::clone(&index);
        let path = root.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("kiana-path-scan".to_owned())
            .spawn(move || {
                let _finish = Finish(&worker);
                worker.scan(&path);
            });
        match spawned {
            Ok(handle) => {
                *index.worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            }
            Err(err) => {
                kiana_core::tracing::warn!("路径扫描线程起不来: {err}");
                index.mark_finished();
            }
        }
        index
    }

    /// 取消后台扫描；最多等 50ms，还没退出就交给后台线程回收，别卡住界面。
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let handle = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(handle) = handle else { return };
        if handle.thread().id() == std::thread::current().id() {
            return;
        }
        if self.wait_until_finished(Duration::from_millis(50)) {
            if handle.join().is_err() {
                kiana_core::tracing::warn!("路径扫描线程异常退出");
            }
            return;
        }
        let reaped = std::thread::Builder::new()
            .name("kiana-path-scan-reap".to_owned())
            .spawn(move || {
                if handle.join().is_err() {
                    kiana_core::tracing::warn!("路径扫描线程异常退出");
                }
            });
        if let Err(err) = reaped {
            kiana_core::tracing::warn!("路径扫描回收线程起不来: {err}");
        }
    }

    fn stopping(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn scan(&self, root: &Path) {
        if !(root.join(".git").exists() && self.scan_git(root)) && !self.stopping() {
            self.scan_walk(root);
        }
    }

    /// Git 项目用 `git ls-files` 的文件清单：已跟踪 + 未被忽略的未跟踪文件。
    /// 边读 stdout 边解析，到安全上限就停子进程；失败（没装 git 等）回退到目录遍历。
    #[expect(
        clippy::disallowed_methods,
        reason = "git ls-files 要流式读 stdout 才能及时停；kiana_core 的同步 helper 会整段缓冲"
    )]
    fn scan_git(&self, root: &Path) -> bool {
        use std::io::Read;
        use std::process::{Command, Stdio};
        let Ok(mut child) = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let Some(mut stdout) = child.stdout.take() else {
            if let Err(err) = child.kill() {
                kiana_core::tracing::debug!("停 git ls-files 失败: {err}");
            }
            if let Err(err) = child.wait() {
                kiana_core::tracing::debug!("等 git ls-files 退出失败: {err}");
            }
            return false;
        };
        let ignore = ignore_matchers(root);
        let mut pending: Vec<u8> = Vec::new();
        let mut batch = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        let mut stopped = false;
        let mut failed = false;
        loop {
            if self.stopping() {
                stopped = true;
                break;
            }
            let n = match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    failed = true;
                    break;
                }
            };
            pending.extend_from_slice(&buf[..n]);
            let mut start = 0;
            while let Some(pos) = pending[start..].iter().position(|&b| b == 0) {
                let end = start + pos;
                if self.offer(&pending[start..end], &ignore, &mut batch) {
                    stopped = true;
                    break;
                }
                start = end + 1;
            }
            pending.drain(..start);
            if stopped {
                break;
            }
        }
        if !stopped && !failed && !pending.is_empty() {
            stopped = self.offer(&pending, &ignore, &mut batch);
        }
        if !batch.is_empty() {
            self.push(batch);
        }
        if stopped || failed {
            if let Err(err) = child.kill() {
                kiana_core::tracing::debug!("停 git ls-files 失败: {err}");
            }
            if let Err(err) = child.wait() {
                kiana_core::tracing::debug!("等 git ls-files 退出失败: {err}");
            }
            return !failed;
        }
        child.wait().is_ok_and(|status| status.success())
    }

    /// 收一条 git 清单里的路径；返回 true 表示到安全上限，该停了。
    fn offer(
        &self,
        raw: &[u8],
        ignores: &[(PathBuf, ignore::gitignore::Gitignore)],
        batch: &mut Vec<String>,
    ) -> bool {
        let Ok(path) = std::str::from_utf8(raw) else {
            return false;
        };
        if path.is_empty() || !usable(path) || skipped(path) {
            return false;
        }
        if is_ignored(ignores, Path::new(&self.root), path) {
            return false;
        }
        // 只收真的普通文件：符号链接、已删掉但还在清单里的路径都不要。
        if !std::fs::symlink_metadata(Path::new(&self.root).join(path))
            .is_ok_and(|meta| meta.file_type().is_file())
        {
            return false;
        }
        batch.push(path.replace(std::path::MAIN_SEPARATOR, "/"));
        if batch.len() >= SCAN_BATCH {
            self.push(std::mem::take(batch));
            return self.limited.load(Ordering::SeqCst);
        }
        false
    }

    fn scan_walk(&self, root: &Path) {
        let walker = ignore::WalkBuilder::new(root)
            .follow_links(false)
            .require_git(false)
            .hidden(false)
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !entry.file_type().is_some_and(|kind| kind.is_dir())
                    || !skipped_name(entry.file_name().to_str())
            })
            .build();
        let mut batch = Vec::new();
        for entry in walker.flatten() {
            if self.stopping() {
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) else {
                continue;
            };
            if !usable(path) {
                continue;
            }
            batch.push(path.replace(std::path::MAIN_SEPARATOR, "/"));
            if batch.len() >= SCAN_BATCH {
                self.push(std::mem::take(&mut batch));
                if self.limited.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
        if !batch.is_empty() {
            self.push(batch);
        }
    }

    pub(super) fn push(&self, paths: Vec<String>) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut *guard;
        let entries = Arc::make_mut(&mut state.entries);
        for path in paths {
            if entries.len() >= SCAN_PATHS || state.bytes >= SCAN_BYTES {
                self.limited.store(true, Ordering::SeqCst);
                break;
            }
            if !state.seen.insert(path.clone()) {
                continue;
            }
            state.bytes += path.len();
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower).to_owned();
            entries.push(Entry {
                path: Arc::from(path),
                lower: Arc::from(lower),
                name: Arc::from(name),
            });
        }
        self.scanned.store(entries.len(), Ordering::SeqCst);
    }

    pub(super) fn scanned_count(&self) -> usize {
        self.scanned.load(Ordering::SeqCst)
    }

    pub(super) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    /// 菜单状态行：还在扫 / 到上限时告诉用户，扫完且完整时为 None。
    pub(super) fn status(&self) -> Option<String> {
        if self.limited.load(Ordering::SeqCst) {
            let n = self.scanned_count();
            return Some(format!("只找了 {n} 个路径，请继续输入缩小范围"));
        }
        if !self.is_finished() {
            let found = self.scanned_count();
            return Some(match found {
                0 => "还在找…".to_owned(),
                n => format!("还在找… 已找到 {n} 个路径"),
            });
        }
        None
    }

    pub(super) fn search(&self, query: &str, kind: Kind) -> Vec<Choice> {
        let query = query.to_lowercase();
        // 先拿一份快照再匹配：别让 50 万条目的匹配占着锁挡住扫描线程。
        let entries = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&state.entries)
        };
        let mut ranked: Vec<(u8, usize, usize)> = Vec::new();
        for (i, entry) in entries.iter().enumerate() {
            if let Some(level) = basic_level(entry, &query) {
                ranked.push((level, entry.path.len(), i));
            }
        }
        if ranked.len() < 12 && query.len() >= 2 {
            let swapped = swapped_query(&query);
            for (i, entry) in entries.iter().enumerate() {
                if basic_level(entry, &query).is_some() {
                    continue;
                }
                let hit = is_subsequence(&query, &entry.lower)
                    || swapped
                        .as_deref()
                        .is_some_and(|s| is_subsequence(s, &entry.lower));
                if hit && fuzzy_match(&query, &entry.path).matches {
                    ranked.push((4, entry.path.len(), i));
                }
            }
        }
        ranked.sort_unstable_by(|a, b| {
            (a.0, a.1, entries[a.2].path.as_ref()).cmp(&(b.0, b.1, entries[b.2].path.as_ref()))
        });
        ranked.truncate(12);
        ranked
            .into_iter()
            .map(|(_, _, i)| choice_for(&entries[i].path, kind))
            .collect()
    }
}

/// 项目里各级 `.ignore`（ripgrep 风格）也要生效：Git 清单只按 .gitignore 过滤。
/// 返回按目录深度从浅到深排好的 `(目录, 匹配器)`；判定时从最深的开始找。
fn ignore_matchers(root: &Path) -> Vec<(PathBuf, ignore::gitignore::Gitignore)> {
    let mut dirs = vec![root.to_path_buf()];
    let mut matchers: Vec<(PathBuf, ignore::gitignore::Gitignore)> = Vec::new();
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !skipped_name(entry.file_name().to_str()) {
                    dirs.push(entry.path());
                }
            } else if entry.file_name() == ".ignore" {
                let mut builder = ignore::gitignore::GitignoreBuilder::new(&dir);
                if let Some(err) = builder.add(entry.path()) {
                    kiana_core::tracing::debug!("读 .ignore 失败: {err}");
                }
                if let Ok(matcher) = builder.build() {
                    matchers.push((dir.clone(), matcher));
                }
            }
        }
    }
    matchers.sort_by_key(|(dir, _)| dir.components().count());
    matchers
}

/// 从最深的 `.ignore` 开始匹配：先命中白名单就放行，先命中忽略规则就排除。
/// `matched_path_or_any_parents` 要求相对该匹配器根目录的路径，所以先按组件剥前缀。
fn is_ignored(
    matchers: &[(PathBuf, ignore::gitignore::Gitignore)],
    root: &Path,
    path: &str,
) -> bool {
    let absolute = root.join(path);
    for (dir, matcher) in matchers.iter().rev() {
        let Ok(relative) = absolute.strip_prefix(dir) else {
            continue;
        };
        let matched = matcher.matched_path_or_any_parents(relative, false);
        if matched.is_ignore() {
            return true;
        }
        if matched.is_whitelist() {
            return false;
        }
    }
    false
}

fn basic_level(entry: &Entry, query: &str) -> Option<u8> {
    if entry.name.as_ref() == query {
        Some(0)
    } else if entry.name.starts_with(query) {
        Some(1)
    } else if entry.name.contains(query) {
        Some(2)
    } else if entry.lower.contains(query) {
        Some(3)
    } else {
        None
    }
}

/// 模糊匹配前的便宜预筛：query 的字符按顺序出现在小写路径里。
fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|c| chars.any(|h| h == c))
}

/// 与 `kiana_tui::fuzzy::fuzzy_match` 的 ASCII 字母/数字交换兜底同形，用来预筛。
fn swapped_query(query: &str) -> Option<String> {
    let bytes = query.as_bytes();
    let letters_end = bytes
        .iter()
        .position(|b| !b.is_ascii_lowercase())
        .unwrap_or(bytes.len());
    if letters_end > 0
        && letters_end < bytes.len()
        && bytes[letters_end..].iter().all(|b| b.is_ascii_digit())
    {
        return Some(format!(
            "{}{}",
            &query[letters_end..],
            &query[..letters_end]
        ));
    }
    let digits_end = bytes
        .iter()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(bytes.len());
    if digits_end > 0
        && digits_end < bytes.len()
        && bytes[digits_end..].iter().all(|b| b.is_ascii_lowercase())
    {
        return Some(format!("{}{}", &query[digits_end..], &query[..digits_end]));
    }
    None
}

pub(super) struct ResultSet {
    pub(super) query: String,
    pub(super) kind: Kind,
    pub(super) index: Arc<Index>,
    pub(super) choices: Vec<Choice>,
    pub(super) scanned: usize,
}

#[cfg(test)]
mod tests;
