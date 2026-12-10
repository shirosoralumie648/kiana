use crate::errors::Failure;
use crate::sys::{OpenMode, synthetic};
use std::collections::hash_map::RandomState;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_ALWAYS, CreateFileW, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_DATA, GetFileInformationByHandle, MOVEFILE_REPLACE_EXISTING, MoveFileExW,
    OPEN_ALWAYS, OPEN_EXISTING,
};

/// Windows 路径分隔符。`watch.rs` 用它拼目录前缀、`main.rs` 在 `hello.separator` 里上报。
pub const PATH_SEPARATOR: &str = "\\";

/// 定位读：`seek_read` 从 `offset` 读且不移动文件指针。
///
/// 与 Unix 的 `pread` 对应，可能短读；`fs::pread` 负责循环补齐。
pub fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    file.seek_read(buffer, offset)
}

/// Modification time as seconds and nanoseconds since the epoch; before 1970 the seconds are negative.
///
/// `modified()` 不受支持时退化为 `(0, 0)`；1970 年前的时刻用“负秒 + 正纳秒”表示，
/// 例如 -1.5 秒记作 `(-2, 500_000_000)`，保证 `secs * 1e9 + nanos` 仍等于真实时间。
pub fn mtime(metadata: &Metadata) -> (i64, i64) {
    let Ok(time) = metadata.modified() else {
        return (0, 0);
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (after.as_secs() as i64, i64::from(after.subsec_nanos())),
        Err(before) => {
            let before = before.duration();
            let nanos = i64::from(before.subsec_nanos());
            if nanos == 0 {
                (-(before.as_secs() as i64), 0)
            } else {
                (-(before.as_secs() as i64) - 1, 1_000_000_000 - nanos)
            }
        }
    }
}

/// File index numbers need a handle per file; the creation time tells a replaced file or directory apart instead.
///
/// `fs::info` 只拿得到 metadata，因此 Windows 上的 `dev`/`ino` 用创建时间近似；NTFS 的
/// tunneling 可能让新建文件继承旧文件的创建时间，所以 `watch.rs` 调用的 `path_identity`
/// 才会打开句柄取卷序列号 + 文件索引。
pub fn identity(metadata: &Metadata) -> (u64, u64) {
    use std::os::windows::fs::MetadataExt;
    (0, metadata.creation_time())
}

/// A NUL-terminated wide path; an embedded NUL fails like the standard library's path conversion (Node rejects such
/// paths before any system call, which the client reports with the same code).
///
/// 所有直接调用 Win32 的函数（`open`、`rename`、`path_identity`）都先把 `&str` 转成这里的
/// `Vec<u16>`；返回的缓冲区以 0 结尾，调用期间必须保持存活。含内嵌 NUL 的路径在发起系统
/// 调用前就失败，错误消息为 `path contains a NUL byte`。
fn wide(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains a NUL byte",
        ));
    }
    Ok(OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect())
}

/// libuv's `fs__mkdtemp`: `prefix` plus six characters from `[a-zA-Z0-9]`, retried while the name exists.
///
/// 六位字符由 `RandomState` 散列计数器得到，不是密码学随机；名字已存在就换一组重试，最多
/// 1000 次，用尽后返回 Win32 码 80（`ERROR_FILE_EXISTS`，`error_name` 翻译为 `EEXIST`）。
/// `prefix` 是完整路径前缀，父目录必须已存在——这与 POSIX `mkdtemp(3)` 的调用约定一致。
pub fn mkdtemp(prefix: &str) -> io::Result<String> {
    const CHARACTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let state = RandomState::new();
    for _ in 0..1000 {
        let mut hasher = state.build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        let mut random = hasher.finish();
        let mut path = prefix.to_string();
        for _ in 0..6 {
            path.push(CHARACTERS[(random % CHARACTERS.len() as u64) as usize] as char);
            random /= CHARACTERS.len() as u64;
        }
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from_raw_os_error(80))
}

/// Windows cannot open a directory as a file and has no `O_NOFOLLOW`: check the path first, as `NodeExecutionEnv` does
/// there (not race-free).
///
/// 顺序：`no_follow` 时先用 `symlink_metadata` 判断最终组件是否为链接，是则返回 `SYMLINK`；
/// 再用跟随链接的 `metadata` 判断目录，是则返回 `EISDIR`；最后 `File::open`。检查与打开
/// 之间路径可能被替换，所以这不是原子的拒绝，只能覆盖“检查时已是链接”的情况。
pub fn open_reader(path: &str, no_follow: bool) -> Result<File, Failure> {
    if no_follow
        && std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(Failure::new("SYMLINK", "Refusing to follow a symbolic link").path(path));
    }
    if std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(
            Failure::new("EISDIR", "EISDIR: illegal operation on a directory, read").path(path),
        );
    }
    File::open(path).map_err(|error| Failure::io(&error, "open", path))
}

/// libuv's `fs__open` for Node's write modes: `CreateFileW` with its access, sharing and disposition, always with
/// `FILE_FLAG_BACKUP_SEMANTICS`, so a directory opens and later calls on it fail as in Node; creating a file where a
/// directory exists reports `EISDIR`. (Rust's `File::create` opens with `OPEN_ALWAYS` and truncates afterwards.)
///
/// 映射关系：`CREATE_ALWAYS` 对应 `w`（截断或新建），`OPEN_ALWAYS` + `FILE_APPEND_DATA` 对应
/// `a`（不存在则建、写入总在末尾），`OPEN_EXISTING` 对应 `r`/`r+`（不创建）。始终共享读写与
/// 删除权限，打开后允许其他进程继续读写或删除；`FILE_FLAG_BACKUP_SEMANTICS` 让目录也能由
/// 本函数打开；`open(path, "r")` 操作会把目录信息原样上报，读取时才失败。`openBinaryReader`
/// 走 `sys::open_reader`/`fs::open_reader`，由后者自行检查目录并报 `EISDIR`。创建时遇到
/// `ERROR_FILE_EXISTS`（80）说明路径其实是目录，按 libuv 的行为改报 `EISDIR`。
pub fn open(path: &str, mode: OpenMode) -> io::Result<File> {
    let (access, disposition) = match mode {
        OpenMode::Read => (FILE_GENERIC_READ, OPEN_EXISTING),
        OpenMode::Write => (FILE_GENERIC_WRITE, CREATE_ALWAYS),
        OpenMode::Append => (
            (FILE_GENERIC_WRITE & !FILE_WRITE_DATA) | FILE_APPEND_DATA,
            OPEN_ALWAYS,
        ),
        OpenMode::ReadWrite => (FILE_GENERIC_READ | FILE_GENERIC_WRITE, OPEN_EXISTING),
    };
    let name = wide(path)?;
    // SAFETY: a NUL-terminated wide path; the returned handle is owned by the File on success.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            disposition,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        // ERROR_FILE_EXISTS while creating means the path is a directory.
        if error.raw_os_error() == Some(80) && matches!(mode, OpenMode::Write | OpenMode::Append) {
            return Err(synthetic("EISDIR"));
        }
        return Err(error);
    }
    // SAFETY: `handle` is a valid, owned file handle.
    Ok(unsafe { File::from_raw_handle(handle as _) })
}

/// libuv's `uv_fs_realpath`: the final path without the `\\?\` prefix.
///
/// `canonicalize` 返回的是 Win32 扩展路径 `\\?\C:\...` 或 `\\?\UNC\server\share`；Node 的
/// `realpath` 不带这个前缀，所以这里去掉它，并给 UNC 情况补回开头的 `\\`。
pub fn realpath(path: &str) -> io::Result<String> {
    let resolved = std::fs::canonicalize(path)?.to_string_lossy().into_owned();
    Ok(if let Some(unc) = resolved.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{unc}")
    } else {
        resolved
            .strip_prefix("\\\\?\\")
            .map(str::to_string)
            .unwrap_or(resolved)
    })
}

/// libuv's `fs__rename`: `MoveFileExW` replacing an existing destination.
///
/// `MOVEFILE_REPLACE_EXISTING` 让目标存在时被替换；跨卷时系统拒绝（`ERROR_NOT_SAME_DEVICE`，
/// 翻译为 `EXDEV`），这里不做复制回退。返回值 0 表示失败，错误码取 `last_os_error`。
pub fn rename(from: &str, to: &str) -> io::Result<()> {
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both arguments are NUL-terminated wide strings that outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Node's `rm` on Windows: a symbolic link or junction to a directory is removed as a directory entry (libuv's
/// `fs__unlink`), and a read-only file is retried after making it writable.
///
/// Windows 的 `remove_file` 不能删除目录符号链接/junction，而 Node 的 `rm` 期望删掉链接本身，
/// 所以先判 `symlink_dir` 再走 `remove_dir`；删除遇到 `PermissionDenied` 时先去掉只读属性
/// 再重试一次，其他错误原样返回给 `fs::rm` 翻译。
pub fn remove_file(path: &str) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink_dir()) {
        return std::fs::remove_dir(path);
    }
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let mut permissions = std::fs::metadata(path)?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            std::fs::set_permissions(path, permissions)?;
            std::fs::remove_file(path)
        }
        other => other,
    }
}

/// Windows listings keep the file system's order; nothing sorts by raw names.
///
/// 返回 `None` 表示目录条目不携带原始字节名：`fs::dir_entry` 因此不会加 `raw` 字段，
/// 条目按文件系统返回的顺序送给客户端；Unix 版才有 `raw`。
pub fn raw_name(_name: &OsStr) -> Option<Vec<u8>> {
    None
}

/// libuv's `scandir` and `opendir` report a file as `ENOTDIR` (elsewhere `ERROR_DIRECTORY` is `ENOENT`).
///
/// Win32 的 `ERROR_DIRECTORY`（267）在通用错误表里映射为 `ENOENT`，但目录枚举 API 对“路径
/// 是文件”应按 libuv 的 `scandir`/`opendir` 报 `ENOTDIR`；所以这里只在这一个调用点改写，
/// 其他错误原样交给 `main.rs` 包装。
pub fn read_dir(path: &str) -> io::Result<std::fs::ReadDir> {
    if std::fs::metadata(path).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err(synthetic("ENOTDIR"));
    }
    std::fs::read_dir(path).map_err(|error| {
        if error.raw_os_error() == Some(267) {
            synthetic("ENOTDIR")
        } else {
            error
        }
    })
}

/// Volume serial number and file index of `path`, as libuv's `stat` reports `dev` and `ino`: the creation time is not
/// enough, because NTFS gives a file created under a recently removed name the old one's creation time ("tunneling").
/// Opens a handle, like libuv; falls back to the metadata when the path cannot be opened.
///
/// 步骤：以 0 访问权限打开句柄（只查询元数据；`follow = false` 时加 `FILE_FLAG_OPEN_REPARSE_POINT`
/// 打开链接本身而不是目标），`GetFileInformationByHandle` 取卷序列号与 64 位文件索引，随后
/// 关闭句柄；打开或查询失败则退回 `identity(metadata)` 的 `(0, creation_time)`。文件索引
/// 必须打开句柄才能拿到，这正是 `path_identity` 比 `identity(metadata)` 多出 `path`/`follow`
/// 的原因（Unix 版接受同一签名但忽略它们）。
pub fn path_identity(path: &str, metadata: &Metadata, follow: bool) -> (u64, u64) {
    let Ok(name) = wide(path) else {
        return identity(metadata);
    };
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    // SAFETY: a NUL-terminated wide path; the handle is closed below.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return identity(metadata);
    }
    // SAFETY: the fields of BY_HANDLE_FILE_INFORMATION admit zero.
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open and information is writable for the call.
    let found = unsafe { GetFileInformationByHandle(handle, &mut information) } != 0;
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(handle) };
    if !found {
        return identity(metadata);
    }
    (
        u64::from(information.dwVolumeSerialNumber),
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow),
    )
}
