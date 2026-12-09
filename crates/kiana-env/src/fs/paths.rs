use super::Outcome;
use crate::errors::Failure;
use crate::sys;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::Path;

/// Node's recursive `mkdir`: an existing directory is fine, an existing file is `EEXIST`, a file in the way of a
/// parent is `ENOTDIR`.
///
/// 这是 Node 递归 `mkdir` 的逐分支复刻：目标已是目录视为成功；目标已是文件得到 `EEXIST`；父路径被文件挡住
/// 得到 `ENOTDIR`。
///
/// 为什么不用 `std::fs::create_dir_all`：这里需要逐分支复刻 Node/libuv 的语义——目标已是目录视为成功、目标已是
/// 文件得到 `EEXIST`、父路径被文件挡住得到 `ENOTDIR`——因此显式区分这三种情况，而不是把整个递归交给标准库。
///
/// `ENOTDIR` 的合成是有条件的：只有递归创建父路径返回 `AlreadyExists`（即父路径本身是文件）时才走到
/// `sys::synthetic("ENOTDIR")`。某些平台的 `create_dir` 对“父级是文件”报 `NotFound`，递归到父级后才得到
/// `AlreadyExists`，这时才需要合成；在 Unix 上 `create_dir` 对这种路径通常直接返回 `ENOTDIR`，不会进入该分支。
/// 各平台的具体 errno 需以实测为准（待核实）。
///
/// 返回 `io::Result<()>`，只区分成功与失败；错误的具体 code 由上层 `mkdir` 经 `Failure::io` 转换。
pub fn mkdir_recursive(path: &Path) -> io::Result<()> {
    let is_dir = |path: &Path| {
        fs::metadata(path)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
    };
    // 先直接尝试创建：目标不存在、父目录已存在时在这里就成功。
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        // 目标已存在：只有它确实是目录才算成功（Node 对已存在的目录不报错），否则保留 EEXIST。
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if is_dir(path) {
                Ok(())
            } else {
                Err(error)
            }
        }
        // 父目录缺失；某些平台在“父级是文件”时也报 NotFound，所以这一支并不只表示“父目录不存在”。
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            else {
                // 没有父路径（如空路径）：无法继续向上创建，原样返回 NotFound。
                return Err(error);
            };
            // 先保证父目录存在；父级本身是文件时，递归调用会得到 AlreadyExists。
            match mkdir_recursive(parent) {
                Err(parent_error) if parent_error.kind() == io::ErrorKind::AlreadyExists => {
                    // libuv 对“父级是文件”报 ENOTDIR；系统调用在这里给的是 EEXIST，因此合成错误。
                    return Err(sys::synthetic("ENOTDIR"));
                }
                other => other?,
            }
            // 父目录建好后重试。期间可能有其他进程抢先创建目标，所以重复 AlreadyExists 的判断。
            match fs::create_dir(path) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && is_dir(path) => {
                    Ok(())
                }
                other => other,
            }
        }
        Err(error) => Err(error),
    }
}

/// `mkdir { path, recursive }`：`recursive` 为 true 时走 `mkdir_recursive`（逐级创建、已存在目录可接受），
/// 否则只创建最后一级，父目录缺失就报 `ENOENT`。
///
/// 两种模式都按 syscall `mkdir` 包装错误；成功返回 `{}`（协议里的空结果对象）。
pub fn mkdir(path: &str, recursive: bool) -> Outcome<Value> {
    let result = if recursive {
        mkdir_recursive(Path::new(path))
    } else {
        fs::create_dir(path)
    };
    result
        .map(|()| json!({}))
        .map_err(|error| Failure::io(&error, "mkdir", path))
}

/// `rename`：在文件系统内重命名或移动 `from` 到 `to`；目标已存在时覆盖（Windows 平台层用
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` 达到与 Unix 相同的覆盖语义）。
///
/// 失败时消息为 `CODE: ..., rename 'from' -> 'to'`，错误对象的 `path` 是源路径；成功返回 `{}`。
pub fn rename(from: &str, to: &str) -> Outcome<Value> {
    sys::rename(from, to)
        .map(|()| json!({}))
        .map_err(|error| Failure::io_between(&error, "rename", from, Some(to)))
}

/// Node's `fs.rm`: missing paths fail unless `force`; a directory without `recursive` fails with `ERR_FS_EISDIR`.
///
/// 具体规则：
/// - 用 `symlink_metadata`（lstat 语义）先看路径本身，因此“指向目录的符号链接”被当作非目录，删除的是链接；
/// - `force` 为 false 且路径不存在：报 `ENOENT`（syscall `lstat`）；`force` 为 true：直接成功，操作可重试；
/// - 目标是目录且 `recursive` 为 false：返回 Node 特有的 `ERR_FS_EISDIR`（不带 syscall）；
/// - 目录且 `recursive`：`remove_dir_all`；其他类型：`sys::remove_file`（Windows 上还会处理目录联接与只读属性，
///   见 sys/windows.rs）。
pub fn rm(path: &str, recursive: bool, force: bool) -> Outcome<Value> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        // `force` 让“删除不存在的路径”成为成功的空操作，客户端可以安全重试。
        Err(error) if force && error.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        Err(error) => return Err(Failure::io(&error, "lstat", path)),
    };
    let result = if metadata.is_dir() {
        if !recursive {
            return Err(Failure::new(
                "ERR_FS_EISDIR",
                format!("Path is a directory: rm returned EISDIR (is a directory) {path}"),
            )
            .path(path));
        }
        fs::remove_dir_all(path)
    } else {
        // 包括符号链接本身：lstat 的 file_type 不跟随链接，所以不会递归进链接指向的目录。
        sys::remove_file(path)
    };
    result
        .map(|()| json!({}))
        .map_err(|error| Failure::io(&error, "rm", path))
}

/// A new directory named `prefix` plus six random characters, as libuv's `mkdtemp` creates it.
///
/// 语义等同 `mkdtemp(3)`：`prefix` 是完整路径前缀（客户端用 `path.join` 拼好，允许 `../x` 这类形式），
/// 返回新建目录的路径。Unix 平台层直接调用 `libc::mkdtemp`（追加 `XXXXXX`，由系统填入六个随机字符）；
/// Windows 平台层自己生成六个 `[A-Za-z0-9]` 字符并在 `EEXIST` 时重试（见 sys/windows.rs）。
///
/// 失败消息里的路径写成模板 `<prefix>XXXXXX`，与 Node 的 `fs.mkdtemp` 报错一致（测试锁定），因为失败时
/// 并没有得到可用的随机名。
pub fn mkdtemp(prefix: &str) -> Outcome<Value> {
    sys::mkdtemp(prefix)
        .map(|path| json!({ "path": path }))
        .map_err(|error| Failure::io(&error, "mkdtemp", &format!("{prefix}XXXXXX")))
}
