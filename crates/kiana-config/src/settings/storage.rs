//! `FileSettingsStorage` / `InMemorySettingsStorage` / `SettingsStorage` trait。
//!
//! TS: `packages/coding-agent/src/core/settings-manager.ts` 的
//! `SettingsStorage` / `FileSettingsStorage` / `InMemorySettingsStorage`。
//!
//! 与 TS 一样，存储层是**同步**的：`with_lock(scope, fn)` 读出当前文件内容（文件不存在
//! 时为 `None`；存在但 `open`/`read` 失败则返回错误而不是 `None`），交给 `fn`，`fn` 返回
//! `Some(next)` 时写回。TS 的 `fn` 可能抛错（`JSON.parse` 失败等），Rust 侧对应闭包返回
//! `Result`。
//!
//! `FileSettingsStorage` 的加锁语义（`ca-config-models.md` §2.9.3）：
//!
//! 1. 只有文件**已存在**时才在读取前加锁（不存在时不创建锁文件）；
//! 2. 需要写时先 `mkdir -p` 父目录，再（若尚未加锁）加锁，最后写入；
//! 3. 锁是 `proper-lockfile` 的目录锁（`<path>.lock`，`realpath: false`，10×20 ms 重试，
//!    只重试 ELOCKED）——复用 [`crate::auth::lock`] 的实现；
//! 4. 写入 UTF-8、无 BOM、不追加结尾换行（由调用方给出的字符串决定）。
//!
//! # 调用方
//!
//! `settings::mod` 的 [`crate::settings::SettingsManager`] 通过
//! `Arc<dyn SettingsStorage>` 持有一个后端实例：
//!
//! - 加载走只读回调：`with_lock(scope, |current| { ...; Ok(None) })`；
//! - 写盘走读写回调：`with_lock(scope, |current| { ...; Ok(Some(next)) })`，回调在锁内
//!   完成「读当前文件 → 迁移 → 覆盖 modified 字段」的全部计算（见
//!   `SettingsManager::persist_scoped_settings`）。
//!
//! 测试用 [`InMemorySettingsStorage`] 预置 JSON 字符串来跳过真实文件系统。
//!
//! # 注意
//!
//! - `with_lock` 是**同步** API，会在调用线程上做文件 I/O；`SettingsManager` 的写 worker
//!   在 tokio 任务里直接调用它，因此写设置的 I/O 会阻塞该 worker；getter 只读内存快照，
//!   不参与这条 I/O 路径。
//! - 存储层不负责 JSON 解析/校验，也不保证并发调用之间的顺序；互斥只来自
//!   [`FileSettingsStorage`] 在文件已存在时取得的目录锁与 [`InMemorySettingsStorage`]
//!   的 `Mutex`（文件不存在的只读调用不取锁）。

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kiana_core::config::CONFIG_DIR_NAME;
use kiana_core::paths::{PathInputOptions, resolve_path};

use crate::auth::lock::{acquire_lock_sync_with_retry, node_io_error_parts};
use crate::settings::SettingsScope;

/// 存储层的错误（任意 `Error`；`Display` 是 Node 风格的错误文案）。
///
/// TS 的 `withLock` 可以抛任意 `Error`；Rust 侧用装箱错误透传，`to_string()` 即
/// `error.message`。
pub type SettingsStorageError = Box<dyn std::error::Error + Send + Sync>;

/// `withLock` 的回调：`current` 是文件的当前内容（文件不存在时为 `None`），
/// 返回 `Some(next)` 表示写回。若原文件不存在而另一个写入者先创建了文件，
/// 回调会基于锁内的新内容重新计算，避免在回调里产生不可重复的副作用。
pub type SettingsLockCallback<'a> =
    dyn FnMut(Option<&str>) -> Result<Option<String>, SettingsStorageError> + 'a;

/// `SettingsStorage`：`withLock(scope, fn)`。
///
/// `fn(current)` 的 `current` 是文件的当前内容（文件不存在时为 `None`）；返回
/// `Some(next)` 表示写回。闭包返回 `Err` 时错误原样抛给调用方（TS 的 `JSON.parse` 抛错），
/// 且后端必须保持原内容不变。
///
/// 约束 `Send + Sync + 'static` 是因为实例以 `Arc<dyn SettingsStorage>` 的形式被
/// `SettingsManager` 的所有克隆共享（包括写 worker 任务），需要能跨线程使用并在 `Arc`
/// 里长期存活。
pub trait SettingsStorage: Send + Sync + 'static {
    /// 在 `scope` 对应的存储上持锁执行 `f`。
    ///
    /// 文件原本不存在、又在尝试首次写入前被创建时，对新内容重新执行 `f`。
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError>;

    /// Hold the settings lock while committing a replacement.
    fn with_lock_atomic(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        self.with_lock(scope, f)
    }

    /// 首次迁移 shell 别名前为当前设置文件留一份备份；调用方须持有该作用域的锁。
    fn backup_before_shell_migration(&self, _scope: SettingsScope) -> io::Result<()> {
        Ok(())
    }
}

/// `FileSettingsStorage`：`<agent-dir>/settings.json` 与 `<cwd>/.kiana/settings.json`。
///
/// 两个路径在构造时一次性解析成字符串并保存；之后再改变进程 cwd 或传入相对路径的基准
/// 都不会影响已有实例。`SettingsManager::create*` 用同一对路径写进错误诊断，所以两处
/// 必须用相同的解析规则（本模块的 `resolve_from_cwd` + `join_path`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSettingsStorage {
    global_settings_path: String,
    project_settings_path: String,
}

impl FileSettingsStorage {
    /// TS: `constructor(cwd, agentDir)`：两者都先 `resolvePath`，再 `path.join`。
    pub fn new(cwd: &str, agent_dir: &str) -> Self {
        let resolved_cwd = resolve_from_cwd(cwd);
        let resolved_agent_dir = resolve_from_cwd(agent_dir);
        Self {
            global_settings_path: join_path(&resolved_agent_dir, &["settings.json"]),
            project_settings_path: join_path(&resolved_cwd, &[CONFIG_DIR_NAME, "settings.json"]),
        }
    }

    /// 全局 settings.json 的绝对路径。
    pub fn global_settings_path(&self) -> &str {
        &self.global_settings_path
    }

    /// 项目 settings.json 的绝对路径。
    pub fn project_settings_path(&self) -> &str {
        &self.project_settings_path
    }

    fn path_for(&self, scope: SettingsScope) -> &str {
        match scope {
            SettingsScope::Global => &self.global_settings_path,
            SettingsScope::Project => &self.project_settings_path,
        }
    }
}

impl SettingsStorage for FileSettingsStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        let path = PathBuf::from(self.path_for(scope));
        let file_exists = path.exists();

        // 只有文件存在时才加锁：读取一个不存在的文件不需要锁，也不创建 `.kiana` 目录。
        let mut guard = if file_exists {
            Some(
                acquire_lock_sync_with_retry(&path)
                    .map_err(|error| -> SettingsStorageError { Box::new(error) })?,
            )
        } else {
            None
        };

        let current = if file_exists {
            Some(read_utf8_lossy(&path)?)
        } else {
            None
        };

        // 回调在锁内执行（文件存在时已经持锁）；返回 `Some(next)` 才写回，返回 `None` 的
        // 只读调用不会创建目录、也不加锁。
        let next = f(current.as_deref())?;
        if let Some(mut next) = next {
            // 只有真正要写时才创建目录。
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
                && !parent.exists()
            {
                fs::create_dir_all(parent)
                    .map_err(|error| node_fs_error_with_path(&error, "mkdir", parent))?;
            }
            if guard.is_none() {
                guard = Some(acquire_lock_sync_with_retry(&path)?);
                // An atomic settings edit may have created the file since the first read.
                if path.exists() {
                    let current = read_utf8_lossy(&path)?;
                    let Some(updated) = f(Some(&current))? else {
                        return Ok(());
                    };
                    next = updated;
                }
            }
            write_utf8(&path, &next)?;
        }

        // `LockGuard` 的 `Drop` 会释放锁；显式 drop 让释放发生在返回之前。
        drop(guard);
        Ok(())
    }

    fn with_lock_atomic(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        let path = Path::new(self.path_for(scope));
        with_lock_atomic_file(path, scope == SettingsScope::Global, |target, current| {
            let current = current.as_deref().map(String::from_utf8_lossy);
            if let Some(next) = f(current.as_deref())? {
                write_settings_atomic(target, next.as_bytes())
                    .map_err(|error| node_fs_error_with_path(&error, "write", target))?;
            }
            Ok(())
        })
    }

    fn backup_before_shell_migration(&self, scope: SettingsScope) -> io::Result<()> {
        backup_settings_before_shell_migration(Path::new(self.path_for(scope)))
    }
}

/// `InMemorySettingsStorage`：两个作用域各存一份 JSON 字符串。
///
/// 两个作用域各有一把 `Mutex`，互不阻塞；`with_lock` 在持锁期间执行回调，回调成功返回
/// `Some` 才替换字符串，返回 `Err` 时内容保持不变。锁中毒（回调 panic）后继续使用内部值。
#[derive(Debug, Default)]
pub struct InMemorySettingsStorage {
    global: Mutex<Option<String>>,
    project: Mutex<Option<String>>,
}

impl InMemorySettingsStorage {
    /// 空的存储。
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(&self, scope: SettingsScope) -> &Mutex<Option<String>> {
        match scope {
            SettingsScope::Global => &self.global,
            SettingsScope::Project => &self.project,
        }
    }
}

impl SettingsStorage for InMemorySettingsStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        let mut slot = self
            .slot(scope)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 回调在持锁期间执行；`?` 让错误原样返回，且不会修改已存的内容。
        let next = f(slot.as_deref())?;
        if let Some(next) = next {
            *slot = Some(next);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 路径
// ---------------------------------------------------------------------------

/// `resolvePath(input)`（`baseDir` 默认 `process.cwd()`）。
///
/// 相对路径按**调用时**的进程 cwd 解析；cwd 读取失败时退回 `"."` 继续（Node 的
/// `process.cwd()` 在这种情况下会抛错；该分支未在本文件的测试中覆盖）。
pub(crate) fn resolve_from_cwd(input: &str) -> String {
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string());
    resolve_path(input, &cwd, &PathInputOptions::default())
}

/// `path.join(base, parts...)`（posix/Windows 的原生分隔符）。
pub(crate) fn join_path(base: &str, parts: &[&str]) -> String {
    let mut path = PathBuf::from(base);
    for part in parts {
        path.push(part);
    }
    path.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------------------
// 文件 I/O
// ---------------------------------------------------------------------------

/// 在原子写所用的锁内读取原始字节，并执行包括写后操作在内的回调。
pub(super) fn with_lock_atomic_file<T, E: From<SettingsStorageError>>(
    path: &Path,
    follow_symlink: bool,
    f: impl FnOnce(&Path, Option<Vec<u8>>) -> Result<T, E>,
) -> Result<T, E> {
    let parent = settings_parent(path);
    fs::create_dir_all(parent).map_err(|error| node_fs_error_with_path(&error, "mkdir", parent))?;
    let _guard = acquire_lock_sync_with_retry(path).map_err(SettingsStorageError::from)?;
    // 全局配置可以通过符号链接管理，替换目标时仍使用配置路径的锁。
    let target = if follow_symlink && path.is_symlink() {
        Some(
            fs::canonicalize(path)
                .map_err(|error| node_fs_error_with_path(&error, "stat", path))?,
        )
    } else {
        None
    };
    let target = target.as_deref().unwrap_or(path);
    let current = match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_file() => Some(read_settings_bytes(target)?),
        Ok(_) => {
            let error: SettingsStorageError = Box::new(FsStorageError {
                message: format!("{} must be a regular settings file", target.display()),
            });
            return Err(error.into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(node_fs_error_with_path(&error, "stat", target).into()),
    };
    f(target, current)
}

fn settings_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(super) fn backup_settings_version(
    path: &Path,
    version: u64,
    ts: chrono::DateTime<chrono::Utc>,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    let mut prefix = path.as_os_str().to_os_string();
    prefix.push(format!(
        ".bak.v{version}.{}",
        ts.format("%Y%m%dT%H%M%S%3fZ")
    ));
    let mut temp = tempfile::NamedTempFile::new_in(settings_parent(path))?;
    set_private_permissions(temp.as_file())?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    let mut index = 0u64;
    loop {
        let mut candidate = prefix.clone();
        if index != 0 {
            candidate.push(format!("-{index}"));
        }
        let backup = PathBuf::from(candidate);
        match temp.persist_noclobber(&backup) {
            Ok(_) => return Ok(backup),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                temp = error.file;
                index += 1;
            }
            Err(error) => return Err(error.error),
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SettingsVersionBackup {
    pub ts: chrono::NaiveDateTime,
    index: u64,
    pub version: u64,
    pub path: PathBuf,
}

/// 查找 S5 命名的常规文件，按时间和同毫秒的编号从新到旧排列。
pub(super) fn find_settings_version_backups(path: &Path) -> io::Result<Vec<SettingsVersionBackup>> {
    let Some(name) = path.file_name() else {
        return Ok(Vec::new());
    };
    let mut prefix = name.to_os_string();
    prefix.push(".bak.v");
    let mut backups = Vec::new();
    let entries = match fs::read_dir(settings_parent(path)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(backups),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some((version, suffix)) = name
            .as_encoded_bytes()
            .strip_prefix(prefix.as_encoded_bytes())
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|name| name.split_once('.'))
        else {
            continue;
        };
        let (ts, index) = suffix.split_once('-').unwrap_or((suffix, "0"));
        if let (Ok(version), Ok(ts), Ok(index)) = (
            version.parse::<u64>(),
            chrono::NaiveDateTime::parse_from_str(ts, "%Y%m%dT%H%M%S%3fZ"),
            index.parse::<u64>(),
        ) && entry.file_type()?.is_file()
        {
            backups.push(SettingsVersionBackup {
                ts,
                index,
                version,
                path: entry.path(),
            });
        }
    }
    backups.sort_unstable_by(|left, right| right.cmp(left));
    Ok(backups)
}

pub(super) fn retain_settings_version_backups(path: &Path) -> io::Result<()> {
    retain_settings_version_backups_protecting(path, None)
}

pub(super) fn retain_settings_version_backups_protecting(
    path: &Path,
    keep: Option<&Path>,
) -> io::Result<()> {
    let backups = find_settings_version_backups(path)?;
    let excess = backups.len().saturating_sub(3);
    // 强制回滚必须留下被覆盖的字节，系统时钟回拨时也不能删掉新建的备份。
    for backup in backups
        .into_iter()
        .rev()
        .filter(|backup| keep != Some(backup.path.as_path()))
        .take(excess)
    {
        fs::remove_file(backup.path)?;
    }
    Ok(())
}

pub(super) fn append_migration_audit(
    path: &Path,
    mut line: String,
) -> Result<(), SettingsStorageError> {
    fs::create_dir_all(settings_parent(path))?;
    let _guard = acquire_lock_sync_with_retry(path)?;
    if path.is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "migration audit file must not be a symlink",
        )
        .into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    set_private_permissions(&file)?;
    let length = file.metadata()?.len();
    if length != 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        // 截断的旧记录保留在原处，新记录仍从独立的 JSON 行开始。
        if last[0] != b'\n' {
            line.insert(0, '\n');
        }
    }
    line.push('\n');
    if let Err(error) = file
        .write_all(line.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = file.set_len(length);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_permissions(file: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_permissions(_file: &fs::File) -> io::Result<()> {
    Ok(())
}

pub(super) fn backup_settings_before_shell_migration(path: &Path) -> io::Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let mut backup = path.as_os_str().to_os_string();
    backup.push(".pre-shell-migration.bak");
    let backup = PathBuf::from(backup);
    match fs::symlink_metadata(&backup) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    // 复制失败时不能留下残缺的备份文件，否则后续重试会因备份已存在而跳过。
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    fs::copy(path, temp.path())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(backup) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

/// `readFileSync(path, "utf-8")`：Node 用 UTF-8 解码，非法字节替换为 U+FFFD。
///
/// Node 先 `open` 再 `read`：`open` 失败时错误带路径（`syscall: "open"`），`read` 失败时
/// 不带路径（例如读目录：`EISDIR: illegal operation on a directory, read`）。
fn read_utf8_lossy(path: &Path) -> Result<String, SettingsStorageError> {
    let bytes = read_settings_bytes(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_settings_bytes(path: &Path) -> Result<Vec<u8>, SettingsStorageError> {
    let mut file =
        fs::File::open(path).map_err(|error| node_fs_error_with_path(&error, "open", path))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| node_fs_error_without_path(&error, "read"))?;
    Ok(bytes)
}

/// `writeFileSync(path, contents, "utf-8")`：UTF-8，无 BOM，不追加换行。
///
/// `open` 失败带路径；`write` 失败不带路径（Node/libuv 的
/// `ENOSPC: no space left on device, write`）。
///
/// 不是原子写：`File::create` 先截断已有内容，`write_all` 中途失败时磁盘上可能留下
/// 空文件或半截内容（没有临时文件 + rename 的兜底）。
fn write_utf8(path: &Path, contents: &str) -> Result<(), SettingsStorageError> {
    let mut file =
        fs::File::create(path).map_err(|error| node_fs_error_with_path(&error, "open", path))?;
    file.write_all(contents.as_bytes())
        .map_err(|error| node_fs_error_without_path(&error, "write"))
}

/// Write settings without truncating the existing file on failure.
pub(super) fn write_settings_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let permissions = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.permissions().readonly() => {
            Some(metadata.permissions())
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "settings file is read-only or not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    if let Some(permissions) = permissions {
        temp.as_file().set_permissions(permissions)?;
    }
    temp.write_all(contents)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

/// Node/libuv 风格的 `CODE: message, syscall 'path'`（`open` / `mkdir` 等带路径的调用）。
fn node_fs_error_with_path(
    error: &io::Error,
    syscall: &'static str,
    path: &Path,
) -> SettingsStorageError {
    let (code, message) = node_io_error_parts(error);
    Box::new(FsStorageError {
        message: format!("{code}: {message}, {syscall} '{}'", path.display()),
    })
}

/// Node/libuv 风格的 `CODE: message, syscall`（`read` / `write` 不带路径）。
fn node_fs_error_without_path(error: &io::Error, syscall: &'static str) -> SettingsStorageError {
    let (code, message) = node_io_error_parts(error);
    Box::new(FsStorageError {
        message: format!("{code}: {message}, {syscall}"),
    })
}

#[derive(Debug)]
struct FsStorageError {
    message: String,
}

impl std::fmt::Display for FsStorageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for FsStorageError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_backups_use_numeric_suffixes_and_keep_the_newest_three() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let ts = "2026-11-27T12:00:00.123Z".parse().unwrap();
        let backup = |bytes: &[u8]| backup_settings_version(&path, 0, ts, bytes).unwrap();
        let backups = [
            backup(b"first"),
            backup(b"second"),
            backup(b"third"),
            backup(b"fourth"),
        ];
        let base = "settings.json.bak.v0.20261127T120000123Z";
        assert_eq!(backups[0], temp.path().join(base));
        assert_eq!(backups[1], temp.path().join(format!("{base}-1")));
        assert_eq!(backups[2], temp.path().join(format!("{base}-2")));
        assert_eq!(backups[3], temp.path().join(format!("{base}-3")));

        retain_settings_version_backups(&path).unwrap();

        assert!(!backups[0].exists());
        assert_eq!(fs::read(&backups[1]).unwrap(), b"second");
        assert_eq!(fs::read(&backups[2]).unwrap(), b"third");
        assert_eq!(fs::read(&backups[3]).unwrap(), b"fourth");
    }

    #[cfg(unix)]
    #[test]
    fn node_fs_errors_use_node_code_description_and_syscall() {
        let open_path = Path::new("/tmp/settings.json");
        let no_entry = node_fs_error_with_path(
            &io::Error::from_raw_os_error(libc::ENOENT),
            "open",
            open_path,
        );
        assert_eq!(
            no_entry.to_string(),
            "ENOENT: no such file or directory, open '/tmp/settings.json'"
        );

        let eacces = node_fs_error_with_path(
            &io::Error::from_raw_os_error(libc::EACCES),
            "open",
            open_path,
        );
        assert_eq!(
            eacces.to_string(),
            "EACCES: permission denied, open '/tmp/settings.json'"
        );

        // 读目录：Node 在 read 阶段报错，不带路径。
        let eisdir_read =
            node_fs_error_without_path(&io::Error::from_raw_os_error(libc::EISDIR), "read");
        assert_eq!(
            eisdir_read.to_string(),
            "EISDIR: illegal operation on a directory, read"
        );

        // 打开/写入目录：Node 在 open 阶段报错，带路径。
        let eisdir_open = node_fs_error_with_path(
            &io::Error::from_raw_os_error(libc::EISDIR),
            "open",
            open_path,
        );
        assert_eq!(
            eisdir_open.to_string(),
            "EISDIR: illegal operation on a directory, open '/tmp/settings.json'"
        );

        // 写满的磁盘：Node 在 write 阶段报错，不带路径（`/dev/full` 实测）。
        let enospc =
            node_fs_error_without_path(&io::Error::from_raw_os_error(libc::ENOSPC), "write");
        assert_eq!(enospc.to_string(), "ENOSPC: no space left on device, write");

        let eio = node_fs_error_without_path(&io::Error::from_raw_os_error(libc::EIO), "read");
        assert_eq!(eio.to_string(), "EIO: i/o error, read");

        let erofs = node_fs_error_with_path(
            &io::Error::from_raw_os_error(libc::EROFS),
            "open",
            open_path,
        );
        assert_eq!(
            erofs.to_string(),
            "EROFS: read-only file system, open '/tmp/settings.json'"
        );
    }

    #[cfg(unix)]
    #[test]
    fn reading_a_directory_matches_the_node_message() {
        let directory = tempfile::tempdir().expect("tempdir");
        let error = read_utf8_lossy(directory.path()).expect_err("reading a directory fails");
        assert_eq!(
            error.to_string(),
            "EISDIR: illegal operation on a directory, read"
        );

        write_utf8(directory.path(), "x").expect_err("writing a directory fails");
        let error = write_utf8(directory.path(), "x").expect_err("writing a directory fails");
        assert!(
            error
                .to_string()
                .starts_with("EISDIR: illegal operation on a directory"),
            "unexpected message: {error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn writing_to_dev_full_matches_the_node_message() {
        let dev_full = Path::new("/dev/full");
        if !dev_full.exists() {
            return;
        }
        let error = write_utf8(dev_full, "x").expect_err("writing /dev/full fails");
        assert_eq!(error.to_string(), "ENOSPC: no space left on device, write");
    }
}
