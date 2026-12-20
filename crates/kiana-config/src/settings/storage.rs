//! `FileSettingsStorage` / `InMemorySettingsStorage` / `SettingsStorage` trait。
//!
//! TS: `packages/coding-agent/src/core/settings-manager.ts` 的
//! `SettingsStorage` / `FileSettingsStorage` / `InMemorySettingsStorage`。
//!
//! 存储层同步执行回调。文件不存在时回调收到 `None`，打开或读取失败时返回错误。
//! 文件后端只用 `with_lock` 读取。写回时用 `with_lock_atomic`，回调返回
//! `Some(next)` 后才会原子替换文件。
//!
//! 读取直接打开原子替换产生的快照。写入在稳定的内核锁文件保护下执行读改写。
//!
//! # 调用方
//!
//! `settings::mod` 的 [`crate::settings::SettingsManager`] 通过
//! `Arc<dyn SettingsStorage>` 持有一个后端实例：
//!
//! - 加载走只读回调：`with_lock(scope, |current| { ...; Ok(None) })`；
//! - 写盘走读写回调：`with_lock_atomic(scope, |current| { ...; Ok(Some(next)) })`，
//!   回调在锁内完成指纹校验、迁移和选择性合并（见
//!   `SettingsManager::persist_scoped_settings`）。
//!
//! 测试用 [`InMemorySettingsStorage`] 预置 JSON 字符串来跳过真实文件系统。
//!
//! # 注意
//!
//! - 文件 I/O 在调用线程同步执行。getter 直接访问内存快照。
//! - 存储层将 JSON 解析和校验交给回调。文件后端通过内核文件锁互斥，内存后端使用
//!   `Mutex`。

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kiana_core::config::CONFIG_DIR_NAME;
use kiana_core::paths::{PathInputOptions, resolve_path};

use crate::atomic_file::AtomicWriteMode;
use crate::auth::lock::node_io_error_parts;
use crate::auth::lock::{LockGuard, LockOptions, try_lock_sync};
use crate::settings::SettingsScope;
use crate::settings::watch::replace_with_internal_mark;

/// 存储层的错误（任意 `Error`；`Display` 是 Node 风格的错误文案）。
///
/// TS 的 `withLock` 可以抛任意 `Error`；Rust 侧用装箱错误透传，`to_string()` 即
/// `error.message`。
pub type SettingsStorageError = Box<dyn std::error::Error + Send + Sync>;

/// `current` 是当前内容（文件不存在时为 `None`）。写回回调可以返回
/// `Some(next)` 替换内容，只读回调返回 `None`。
pub type SettingsLockCallback<'a> =
    dyn FnMut(Option<&str>) -> Result<Option<String>, SettingsStorageError> + 'a;

/// 设置存储后端。回调返回 `Err` 时，后端须保留原内容并向调用方返回该错误。
///
/// 约束 `Send + Sync + 'static` 是因为实例以 `Arc<dyn SettingsStorage>` 的形式被
/// `SettingsManager` 的所有克隆共享（包括写 worker 任务），需要能跨线程使用并在 `Arc`
/// 里长期存活。
pub trait SettingsStorage: Send + Sync + 'static {
    /// 在 `scope` 对应的存储上执行读取回调。内存后端也允许借此预置内容。
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError>;

    /// 持锁读取当前内容，回调返回新内容时原子替换。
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

    fn path_for(&self, scope: SettingsScope) -> io::Result<&str> {
        match scope {
            SettingsScope::Global => Ok(&self.global_settings_path),
            SettingsScope::Project => Ok(&self.project_settings_path),
            _ => Err(unsupported_storage_scope()),
        }
    }
}

impl SettingsStorage for FileSettingsStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        with_lock_file_read(Path::new(self.path_for(scope)?), f)
    }

    fn with_lock_atomic(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        with_lock_file_write(
            Path::new(self.path_for(scope)?),
            scope == SettingsScope::Global,
            f,
        )
    }

    fn backup_before_shell_migration(&self, scope: SettingsScope) -> io::Result<()> {
        backup_settings_before_shell_migration(Path::new(self.path_for(scope)?))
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

    fn slot(&self, scope: SettingsScope) -> io::Result<&Mutex<Option<String>>> {
        match scope {
            SettingsScope::Global => Ok(&self.global),
            SettingsScope::Project => Ok(&self.project),
            _ => Err(unsupported_storage_scope()),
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
            .slot(scope)?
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

fn unsupported_storage_scope() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "设置存储后端仅支持全局和项目作用域",
    )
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

pub(super) fn with_lock_file_read(
    path: &Path,
    f: &mut SettingsLockCallback<'_>,
) -> Result<(), SettingsStorageError> {
    let exists = guard_settings_path(path, true)
        .map_err(|error| node_fs_error_with_path(&error, "stat", path))?
        .is_some();
    let current = if exists {
        read_optional_settings_bytes(path)?
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };
    if f(current.as_deref())?.is_some() {
        return Err(io::Error::other("with_lock is read-only for settings files").into());
    }
    Ok(())
}

pub(super) fn with_lock_file_write(
    path: &Path,
    follow_symlink: bool,
    f: &mut SettingsLockCallback<'_>,
) -> Result<(), SettingsStorageError> {
    with_lock_atomic_file(path, follow_symlink, |target, current| {
        let current = current.as_deref().map(String::from_utf8_lossy);
        if let Some(next) = f(current.as_deref())? {
            write_settings_atomic(target, next.as_bytes())
                .map_err(|error| node_fs_error_with_path(&error, "write", target))?;
        }
        Ok(())
    })
}

/// A concurrent CLI edit can hold the file lock while validating the
/// merged settings and syncing its replacement. Wait for that writer,
/// then re-read the file exactly once. Never replay the edit callback.
fn acquire_settings_lock(path: &Path) -> Result<LockGuard, SettingsStorageError> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    let options = LockOptions::sync_default();
    loop {
        match try_lock_sync(path, &options) {
            Ok(lock) => return Ok(lock),
            Err(error) if error.is_locked() && Instant::now() < deadline => {
                std::thread::sleep(
                    Duration::from_millis(20)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// 在原子写所用的锁内读取原始字节，并执行包括写后操作在内的回调。
pub(super) fn with_lock_atomic_file<T, E: From<SettingsStorageError>>(
    path: &Path,
    follow_symlink: bool,
    f: impl FnOnce(&Path, Option<Vec<u8>>) -> Result<T, E>,
) -> Result<T, E> {
    reject_verbatim_unc_path(path)
        .map_err(|error| node_fs_error_with_path(&error, "stat", path))?;
    let parent = settings_parent(path);
    fs::create_dir_all(parent).map_err(|error| node_fs_error_with_path(&error, "mkdir", parent))?;
    let _guard = acquire_settings_lock(path)?;
    let file_exists = guard_settings_path(path, follow_symlink)
        .map_err(|error| node_fs_error_with_path(&error, "stat", path))?
        .is_some();
    // 全局配置可以通过符号链接管理，替换目标时仍使用配置路径的锁。
    let target = if file_exists && follow_symlink && path.is_symlink() {
        Some(
            fs::canonicalize(path)
                .map_err(|error| node_fs_error_with_path(&error, "stat", path))?,
        )
    } else {
        None
    };
    let target = target.as_deref().unwrap_or(path);
    let current = file_exists
        .then(|| read_settings_bytes(target))
        .transpose()?;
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

#[cfg(unix)]
pub(super) fn set_private_permissions(file: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
pub(super) fn set_private_permissions(_file: &fs::File) -> io::Result<()> {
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

fn read_optional_settings_bytes(path: &Path) -> Result<Option<Vec<u8>>, SettingsStorageError> {
    let Some(mut file) =
        open_settings_file(path).map_err(|error| node_fs_error_with_path(&error, "open", path))?
    else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| node_fs_error_without_path(&error, "read"))?;
    Ok(Some(bytes))
}

pub(super) fn read_settings_bytes(path: &Path) -> Result<Vec<u8>, SettingsStorageError> {
    read_optional_settings_bytes(path)?.ok_or_else(|| {
        node_fs_error_with_path(&io::Error::from(io::ErrorKind::NotFound), "open", path)
    })
}

/// 只打开常规设置文件，路径不存在时返回 `None`。
pub(super) fn open_settings_file(path: &Path) -> io::Result<Option<fs::File>> {
    if guard_settings_path(path, true)?.is_none() {
        return Ok(None);
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // 路径可能在检查后变成 FIFO。以非阻塞方式打开，再检查已打开的文件。
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(disallowed_settings_file());
    }
    Ok(Some(file))
}

fn guard_settings_path(path: &Path, follow_symlink: bool) -> io::Result<Option<fs::Metadata>> {
    reject_verbatim_unc_path(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = if follow_symlink && metadata.is_symlink() {
        match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(disallowed_settings_file());
            }
            Err(error) => return Err(error),
        }
    } else {
        metadata
    };
    if !metadata.is_file() {
        return Err(disallowed_settings_file());
    }
    Ok(Some(metadata))
}

fn reject_verbatim_unc_path(_path: &Path) -> io::Result<()> {
    // UNC 是 Windows 的路径命名空间。在 Linux 等平台上不按 UNC 解释路径。
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = _path.components().next()
        && matches!(prefix.kind(), std::path::Prefix::VerbatimUNC(..))
    {
        return Err(disallowed_settings_file());
    }
    Ok(())
}

fn disallowed_settings_file() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "settings file is read-only or not a regular file",
    )
}

pub(super) fn settings_write_permissions(
    path: &Path,
    follow_symlink: bool,
) -> io::Result<Option<fs::Permissions>> {
    let permissions =
        guard_settings_path(path, follow_symlink)?.map(|metadata| metadata.permissions());
    if permissions.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(disallowed_settings_file());
    }
    Ok(permissions)
}

/// 将完整内容保存到同目录的临时文件，再原子替换现有设置文件。
pub(super) fn write_settings_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_settings_atomic_before_rename(path, contents, || Ok(()))
}

/// 在提交已同步的临时文件前执行检查，检查失败时临时文件随即清理。
pub(super) fn write_settings_atomic_before_rename<E: From<io::Error>>(
    path: &Path,
    contents: &[u8],
    before_rename: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    settings_write_permissions(path, false)?;
    let mode = if path
        .file_name()
        .is_some_and(|name| name == "settings.local.json")
    {
        AtomicWriteMode::Private
    } else {
        AtomicWriteMode::PreserveOrPrivate
    };
    if let Err(error) = replace_with_internal_mark(path, contents, mode, before_rename)? {
        // 文件已替换。继续发布设置状态和审计，避免误走重命名前的失败流程。
        crate::logging::log(
            crate::logging::LogLevel::Warn,
            "settings",
            &format!(
                "Failed to sync parent directory of {}: {error}",
                path.display()
            ),
        );
    }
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
    fn settings_edits_wait_for_a_slow_writer_then_read_the_published_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let lock = acquire_settings_lock(&path).unwrap();
        let pending = path.clone();
        let worker = std::thread::spawn(move || {
            with_lock_atomic_file::<_, SettingsStorageError>(&pending, false, |_, bytes| Ok(bytes))
        });
        std::thread::sleep(std::time::Duration::from_millis(350));
        fs::write(&path, b"{}").unwrap();
        drop(lock);
        assert_eq!(worker.join().unwrap().unwrap().unwrap(), b"{}");
    }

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
        let error = read_settings_bytes(directory.path()).expect_err("reading a directory fails");
        assert_eq!(
            error.to_string(),
            format!(
                "EACCES: settings file is read-only or not a regular file, open '{}'",
                directory.path().display()
            )
        );

        let error =
            write_settings_atomic(directory.path(), b"x").expect_err("replacing a directory fails");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(directory.path().is_dir());
    }

    #[test]
    fn persist_failure_keeps_original_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let original = br#"{"settingsVersion":1,"theme":"light"}"#;
        fs::write(&path, original).unwrap();
        let entries = || {
            fs::read_dir(directory.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = entries();

        let error = write_settings_atomic_before_rename(
            &path,
            br#"{"settingsVersion":1,"theme":"dark"}"#,
            || {
                assert_eq!(entries().len(), before.len() + 1);
                Err(io::Error::other("注入重命名前的失败"))
            },
        )
        .unwrap_err();

        assert_eq!(error.to_string(), "注入重命名前的失败");
        let after = fs::read(&path).unwrap();
        assert_eq!(after, original);
        let parsed = kiana_json::parse(std::str::from_utf8(&after).unwrap()).unwrap();
        assert_eq!(parsed["theme"], "light");
        assert_eq!(entries(), before);
    }

    #[cfg(unix)]
    #[test]
    fn writing_to_dev_full_matches_the_node_message() {
        let dev_full = Path::new("/dev/full");
        if !dev_full.exists() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let original = b"{\"theme\":\"dark\"}";
        fs::write(&path, original).unwrap();
        let error = write_settings_atomic_before_rename(&path, b"{}", || {
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
            fs::OpenOptions::new()
                .write(true)
                .open(dev_full)?
                .write_all(b"x")
        })
        .expect_err("writing /dev/full fails");
        let error = node_fs_error_with_path(&error, "write", &path);
        assert_eq!(
            error.to_string(),
            format!(
                "ENOSPC: no space left on device, write '{}'",
                path.display()
            )
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn crash_and_cancel_rename_failure_cleans_up_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        write_settings_atomic_before_rename(&path, b"{}", || fs::create_dir(&path))
            .expect_err("replacing a directory fails");
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
