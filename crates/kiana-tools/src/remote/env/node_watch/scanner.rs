use super::*;

/// 快照对单个路径的记忆。目录与祖先只比较身份。
///
/// 种类来自 `lstat`（目录列举）或跟随链接的 `stat`（target 自身）：target 若是指向目录的
/// 符号链接，记录的是 `Directory` 而非 `Symlink`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// 一个路径的完整比较键。
///
/// - `dev`/`ino`：身份，用于发现"同一路径换了一个文件/目录"；
/// - `size`/`mtime_ms`：只在非目录上有意义（`entry_of` 把目录清零）；
/// - `hash`：仅在 polling 模式下、对最近修改的小文件计算，用于发现时间戳粒度内的内容变化。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub(super) kind: EntryKind,
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) size: u64,
    pub(super) mtime_ms: f64,
    pub(super) hash: Option<String>,
}

/// 一次扫描：快照，以及"指向文件的符号链接"的 target（其文件需要单独的 watcher）。
///
/// `snapshot` 包含每个 target 自身（跟随符号链接）、它已存在的祖先（只记身份），以及目录
/// target 下未被排除的条目；只有递归 target 才会继续下钻。`linked_files` 只收"target 本身
/// 是指向文件的符号链接"的情况；递归扫描途中遇到的符号链接不会被跟随。
pub(super) struct Scan {
    pub(super) snapshot: HashMap<String, Entry>,
    pub(super) linked_files: HashSet<String>,
}

/// 已安装 watcher 的路径身份：路径被另一个文件替换时需要新 watcher。
///
/// 用安装时快照里的 `dev`/`ino` 与当前快照比较。非 Unix 平台这两个值恒为 0
/// （见 `metadata_dev`/`metadata_ino`），身份比较因此无法发现同路径替换。
///
/// 目录的 `size`/`mtime_ms` 强制为 0：目录时间戳会随无关兄弟条目的增删/改名变化，
/// 比较它会让无关写入也产生 diff；在 Unix 上目录的替换由 `dev`/`ino` 捕获，非 Unix
/// 二者恒为 0（见 `metadata_dev`/`metadata_ino`），无法发现同路径替换。
fn entry_of(metadata: &std::fs::Metadata, hash: Option<String>) -> Entry {
    let kind = entry_kind(metadata);
    let directory = kind == EntryKind::Directory;
    Entry {
        kind,
        dev: metadata_dev(metadata),
        ino: metadata_ino(metadata),
        size: if directory { 0 } else { metadata.len() },
        mtime_ms: if directory {
            0.0
        } else {
            mtime_millis(metadata)
        },
        hash,
    }
}

fn entry_kind(metadata: &std::fs::Metadata) -> EntryKind {
    let file_type = metadata.file_type();
    if file_type.is_file() {
        EntryKind::File
    } else if file_type.is_dir() {
        EntryKind::Directory
    } else if file_type.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    }
}

#[cfg(unix)]
fn metadata_dev(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.dev()
}

#[cfg(unix)]
fn metadata_ino(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.ino()
}

/// 非 Unix 平台没有可用的 `st_dev`：恒为 0，`Installed` 的身份比较因此无法发现同路径替换。
#[cfg(not(unix))]
fn metadata_dev(_metadata: &std::fs::Metadata) -> u64 {
    0
}

/// 非 Unix 平台没有可用的 `st_ino`：恒为 0。
#[cfg(not(unix))]
fn metadata_ino(_metadata: &std::fs::Metadata) -> u64 {
    0
}

/// `stats.mtimeMs`：Unix 毫秒（浮点，保留小数）。
///
/// `modified()` 失败时返回 0.0；早于 `UNIX_EPOCH` 的时间返回负值（与 JS 的毫秒时间戳一致）。
fn mtime_millis(metadata: &std::fs::Metadata) -> f64 {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => {
                duration.as_secs() as f64 * 1000.0 + duration.subsec_nanos() as f64 / 1_000_000.0
            }
            Err(error) => {
                -(error.duration().as_secs() as f64 * 1000.0
                    + error.duration().subsec_nanos() as f64 / 1_000_000.0)
            }
        },
        Err(_) => 0.0,
    }
}

fn now_millis() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => {
            duration.as_secs() as f64 * 1000.0 + duration.subsec_nanos() as f64 / 1_000_000.0
        }
        Err(_) => 0.0,
    }
}

pub(super) fn same_entry(a: &Entry, b: &Entry) -> bool {
    a.kind == b.kind
        && a.dev == b.dev
        && a.ino == b.ino
        && a.size == b.size
        && a.mtime_ms == b.mtime_ms
        && a.hash == b.hash
}

/// `path` 的祖先，最近的在前，直到根。
///
/// 包含根（`dirname` 不再变化的那一级，posix 上是 `/` 或相对路径的 `.`）；不要求这些祖先
/// 在文件系统上存在，调用方对 `lstat` 失败的结果直接忽略。
pub(super) fn ancestors_of(path: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = platform_dirname(path);
    loop {
        result.push(current.clone());
        let parent = platform_dirname(&current);
        if parent == current {
            return result;
        }
        current = parent;
    }
}

/// `path` 是 `ancestor` 或在它之下。
///
/// 比较前补分隔符，避免 `/a` 误匹配 `/ab`；`ancestor` 已带尾分隔符时直接做前缀比较。
pub(super) fn is_within(path: &str, ancestor: &str) -> bool {
    if path == ancestor {
        return true;
    }
    let separator = platform_sep();
    if ancestor.ends_with(separator) {
        path.starts_with(ancestor)
    } else {
        path.starts_with(&format!("{ancestor}{separator}"))
    }
}

/// 条目名是否被 target 排除：点号开头的隐藏名，或名单里的精确名字。
///
/// 只在列举某一层时按条目名判断；被排除的目录不会被下钻，因此它下面的整棵子树都不会
/// 进入快照，也不会被上报。
pub(super) fn excluded(target: &ResolvedTarget, name: &str) -> bool {
    (target.hidden && name.starts_with('.')) || target.names.contains(name)
}

/// 拒绝访问：`ErrorKind::PermissionDenied`，或原始错误码为 1 / 13。
///
/// 测试用 EACCES=13 锁定后者（`flush_errors_use_node_messages_without_a_path_field`）。
/// 目录列举中的拒绝被当作"跳过"；target 根上的拒绝会让扫描失败，并在
/// `scan_error_for_open` / `scan_error_for_flush` 中映射为 `permission_denied`
/// （`scan_errors_keep_the_failing_target_path` 锁定 open 阶段）。
fn is_denied(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::PermissionDenied)
        || matches!(error.raw_os_error(), Some(1) | Some(13))
}

/// `[...changed].sort()`：`Array.prototype.sort` 的默认比较是 UTF-16 码元顺序，不是 UTF-8
/// 字节顺序（例如 U+1F600 的代理对 D83D DE00 排在 U+E000 之前，而 UTF-8 字节相反）。
///
/// 只在投递 `WatchChange::Paths` 前调用；`diff` 的输出顺序来自 `HashMap` 遍历，本身不稳定。
pub(super) fn sort_paths_utf16(paths: &mut [String]) {
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// 扫描错误：目录预算、I/O 失败。I/O 错误带上触发它的 syscall 与路径，让消息和
/// `FileError.path` 与 TS 抛出的 Node 错误一致。
///
/// `ScanError::Io` 在 `open` 与后续 `flush` 里映射成不同的 `FileError`：前者保留
/// `path`，后者不带 `path`（见下面两个转换函数）；`ScanError::Budget` 在两处都不带
/// `path`。
#[derive(Debug)]
pub(super) enum ScanError {
    Budget(usize),
    Io {
        error: std::io::Error,
        syscall: &'static str,
        path: String,
    },
}

impl ScanError {
    pub(super) fn io(error: std::io::Error, syscall: &'static str, path: &str) -> Self {
        ScanError::Io {
            error,
            syscall,
            path: path.to_owned(),
        }
    }
}

/// `open()` 阶段：目录预算 → `FileError("invalid", message)`；其余按 `toFileError` 映射
/// （Node 错误带 `path`，因此 `FileError.path` 是出错的 target 路径）。
pub(super) fn scan_error_for_open(error: ScanError) -> FileError {
    match error {
        ScanError::Budget(max) => FileError::new(
            FileErrorCode::Invalid,
            format!("Watched paths exceed {max} directories"),
        ),
        ScanError::Io {
            error,
            syscall,
            path,
        } => to_file_error_io(&error, syscall, Some(&path)),
    }
}

/// `#flush` 阶段：`isDenied` → `permission_denied`，否则 `invalid`；消息取原始错误的
/// message（含 syscall 与路径），`FileError` 不带 `path`（TS 的 `new FileError(code, message)`）。
pub(super) fn scan_error_for_flush(error: ScanError) -> FileError {
    match error {
        ScanError::Budget(max) => FileError::new(
            FileErrorCode::Invalid,
            format!("Watched paths exceed {max} directories"),
        ),
        ScanError::Io {
            error,
            syscall,
            path,
        } => {
            let code = if is_denied(&error) {
                FileErrorCode::PermissionDenied
            } else {
                FileErrorCode::Invalid
            };
            FileError::new(code, node_io_message(&error, syscall, Some(&path), None))
        }
    }
}

/// 一次扫描的构建器（对应 `#scan` 里的局部集合与闭包）。
///
/// - `snapshot` / `linked_files`：本次扫描的产物；
/// - `counted`：跨 target 去重的目录预算集合，决定何时返回 `ScanError::Budget`；
/// - `traversed`：`(target 下标, 目录)` 的遍历去重。同一目录在不同 target 下仍会按各自的
///   递归与排除规则重新遍历，因此键里带 target 下标；
/// - `listed`：已经 `lstat` 过的条目种类缓存，重叠 target 看到同一路径时复用，不再 syscall。
pub(super) struct Scanner<'a> {
    state: &'a State,
    snapshot: HashMap<String, Entry>,
    linked_files: HashSet<String>,
    counted: HashSet<String>,
    traversed: HashSet<String>,
    listed: HashMap<String, EntryKind>,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(state: &'a State) -> Self {
        Scanner {
            state,
            snapshot: HashMap::new(),
            linked_files: HashSet::new(),
            counted: HashSet::new(),
            traversed: HashSet::new(),
            listed: HashMap::new(),
        }
    }

    /// 把目录计入预算；去重后超过 `max_directories` 即中止整次扫描。
    ///
    /// target 根无条件计数（即使非递归）；子目录只在递归 target 下计数。
    fn count_directory(&mut self, path: &str) -> Result<(), ScanError> {
        self.counted.insert(path.to_owned());
        if self.counted.len() > self.state.max_directories {
            return Err(ScanError::Budget(self.state.max_directories));
        }
        Ok(())
    }

    /// 把一个路径写入快照；polling 模式下顺带为"最近修改的小文件"计算内容哈希。
    ///
    /// 哈希只用来捕获时间戳粒度内的第二次写入。读取失败（权限、文件已消失）时 `hash`
    /// 为 `None`，该文件仍按 size/mtime 比较，不会让扫描失败。
    fn record(&mut self, path: &str, metadata: &std::fs::Metadata) {
        let hash = if self.state.mode == WatchMode::Polling
            && metadata.is_file()
            && metadata.len() <= HASH_MAX_BYTES
            && now_millis() - mtime_millis(metadata) < HASH_RECENT_MS
        {
            std::fs::read(path).ok().map(|content| hex_digest(&content))
        } else {
            None
        };
        self.snapshot
            .insert(path.to_owned(), entry_of(metadata, hash));
    }

    /// 列出一层目录并把条目写进快照；递归 target 继续下钻。
    ///
    /// 同一个 `(index, directory)` 只处理一次；不同 target 对同一目录会各自按自己的规则
    /// 重新遍历。错误策略：target 根被拒绝访问 → 整次扫描失败；其余 `NotFound` /
    /// `PermissionDenied` / `NotADirectory` 视为"扫描期间消失或不可读"而跳过；其他 I/O
    /// 错误向上传播。
    fn scan_directory(
        &mut self,
        index: usize,
        target: &ResolvedTarget,
        directory: &str,
    ) -> Result<(), ScanError> {
        // 按 target 区分遍历：重叠 target 的递归与排除规则可能不同。
        let key = format!("{index}\0{directory}");
        if !self.traversed.insert(key) {
            return Ok(());
        }
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                // 被监视目录本身必须可读；其下的不可读目录跳过。
                if directory == target.path && is_denied(&error) {
                    return Err(ScanError::io(error, "scandir", directory));
                }
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotADirectory
                ) {
                    return Ok(());
                }
                return Err(ScanError::io(error, "scandir", directory));
            }
        };
        let separator = platform_sep();
        for entry in entries {
            // 单个条目的读取错误只在目录消失/无权限时跳过，其他错误中止扫描。
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) {
                        continue;
                    }
                    return Err(ScanError::io(error, "scandir", directory));
                }
            };
            // 文件名经 `to_string_lossy` 变成字符串：非 UTF-8 名字可能对不上真实路径，
            // 紧随其后的 `lstat` 失败时该条目被跳过。
            let name = entry.file_name().to_string_lossy().into_owned();
            if excluded(target, &name) {
                continue;
            }
            let path = if directory.ends_with(separator) {
                format!("{directory}{name}")
            } else {
                format!("{directory}{separator}{name}")
            };
            let mut kind = self.listed.get(&path).copied();
            if kind.is_none() {
                // `listed` 跨 target 共享：第一次见到这个路径时用 `lstat` 定种类（不跟随
                // 符号链接），重复见到时直接复用。
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                let discovered = entry_kind(&metadata);
                self.listed.insert(path.clone(), discovered);
                // target 自身的条目（跟随链接）优先于另一个 target 对它的列举。
                if !self.snapshot.contains_key(&path) {
                    self.record(&path, &metadata);
                }
                kind = Some(discovered);
            }
            // 只有递归 target 下钻；符号链接即使指向目录（kind == Symlink）也不跟随。
            if target.recursive && kind == Some(EntryKind::Directory) {
                self.count_directory(&path)?;
                self.scan_directory(index, target, &path)?;
            }
        }
        Ok(())
    }

    /// 构建一次完整快照：target 自身、已存在的祖先、目录内容。
    ///
    /// 每个 target 的处理顺序：
    /// 1. 由近到远记录已存在的祖先，只保留身份（size/mtime 清零）——祖先的时间戳会随同一
    ///    目录里的无关兄弟条目变化，比较它会产生噪声；
    /// 2. `stat` target 本身（跟随符号链接）：被拒绝 → 整次扫描失败；其他错误（通常是不存在）
    ///    → 跳过，表示观察它的"出现"；
    /// 3. 记录 target；若它是"指向文件的符号链接"，加入 `linked_files`；
    /// 4. 目录 target 计入预算并列举；仅 `target.recursive` 为真时继续下钻。
    ///
    /// 快照里同一路径一般以先写入者为准；例外是 target 自身：它无条件覆盖之前某个 target
    /// 递归列举时留下的 `lstat` 结果（跟随链接与不跟随的区别）。
    pub(super) fn run(mut self) -> Result<Scan, ScanError> {
        let targets = self.state.targets.clone();
        for (index, target) in targets.iter().enumerate() {
            // 阶段 1：祖先只比较身份；缺失的祖先忽略，`ancestors_of` 仍会走到文件系统根。
            for ancestor in ancestors_of(&target.path) {
                if self.snapshot.contains_key(&ancestor) {
                    continue;
                }
                // 只比较身份：祖先自己的时间戳会随无关的兄弟条目变化。
                if let Ok(metadata) = std::fs::symlink_metadata(&ancestor) {
                    let mut entry = entry_of(&metadata, None);
                    entry.size = 0;
                    entry.mtime_ms = 0.0;
                    self.snapshot.insert(ancestor, entry);
                }
            }
            // 阶段 2：target 本身可能是符号链接：跟随它。缺失的 target 被监视其"出现"；因权限不可达则失败。
            let metadata = match std::fs::metadata(&target.path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    if is_denied(&error) {
                        return Err(ScanError::io(error, "stat", &target.path));
                    }
                    continue;
                }
            };
            // 阶段 3：target 自身的条目总是覆盖之前的记录（`metadata` 来自跟随链接的 stat）。
            self.record(&target.path, &metadata);
            if metadata.is_file()
                && std::fs::symlink_metadata(&target.path)
                    .map(|link| link.file_type().is_symlink())
                    .unwrap_or(false)
            {
                // 链接文件的变化不会出现在链接所在目录的事件里，需要单独观察链接路径。
                self.linked_files.insert(target.path.clone());
            }
            // 阶段 4：目录 target 计入预算并列举（预算从这里开始计）；仅 `target.recursive`
            // 为真时继续下钻。
            if metadata.is_dir() {
                self.count_directory(&target.path)?;
                let target = target.clone();
                self.scan_directory(index, &target, &target.path)?;
            }
        }
        Ok(Scan {
            snapshot: self.snapshot,
            linked_files: self.linked_files,
        })
    }
}

/// SHA-256 的小写十六进制表示，对应 Node `createHash("sha256").digest("hex")`。
fn hex_digest(content: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}
