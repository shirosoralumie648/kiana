use super::Outcome;
use crate::errors::Failure;
use crate::sys;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::path::Path;

/// `{ name, kind, size, mtimeSec, mtimeNsec, dev, ino }` of lstat or fstat metadata.
///
/// 把 `metadata`（可能来自 `lstat` 或 `fstat`）转成客户端解析的 `info` 对象：
/// - `name` 取路径的最后一段；根路径（如 `/`）没有最后一段，得到空字符串而不是报错。
/// - `kind` 是四分类：`file`、`directory`、`symlink`、`other`（命名管道 FIFO、socket、设备等）。这里只看
///   `file_type()`，不访问文件系统，所以传入 `lstat` 的元数据时 `kind` 可能是 `symlink`。
/// - `mtimeSec`/`mtimeNsec` 与 `dev`/`ino` 由平台层 `sys::mtime` / `sys::identity` 提供；Windows 上
///   “inode” 实际用创建时间代替（见 sys/windows.rs），字段名仍保持 Node 的形状。
/// - `size` 是元数据里的字节数；对目录、设备等没有统一的“内容大小”含义。
pub fn info(path: &str, metadata: &Metadata) -> Value {
    let file_type = metadata.file_type();
    let kind = if file_type.is_file() {
        "file"
    } else if file_type.is_dir() {
        "directory"
    } else if file_type.is_symlink() {
        "symlink"
    } else {
        "other"
    };
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mtime_sec, mtime_nsec) = sys::mtime(metadata);
    let (dev, ino) = sys::identity(metadata);
    json!({
        "name": name,
        "kind": kind,
        "size": metadata.len(),
        "mtimeSec": mtime_sec,
        "mtimeNsec": mtime_nsec,
        "dev": dev,
        "ino": ino,
    })
}

/// 对路径做 `lstat`：不跟随最后一段符号链接，返回 `info(...)`。
///
/// 失败时 syscall 名为 `lstat`（Node 的 `fs.lstat` 文案），例如 `ENOENT: no such file or directory,
/// lstat '/x'`。这里只读元数据、不打开文件，因此不会像 `open` 那样被 FIFO 阻塞。
pub fn lstat(path: &str) -> Outcome<Value> {
    fs::symlink_metadata(path)
        .map(|metadata| info(path, &metadata))
        .map_err(|error| Failure::io(&error, "lstat", path))
}

/// Preserve order and report each path's result independently. Bound the input so the reply
/// fits a frame even if each path occurs three times and requires JSON escaping.
pub fn lstat_batch(request: &Value) -> Outcome<Value> {
    const MAX_PATHS: usize = 256;
    const MAX_PATH_BYTES: usize = 512 * 1024;

    let paths = request["paths"]
        .as_array()
        .ok_or_else(|| Failure::new("EINVAL", "lstatBatch needs a paths array"))?;
    if paths.len() > MAX_PATHS {
        return Err(Failure::new("E2BIG", "lstatBatch accepts up to 256 paths"));
    }
    let paths = paths
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| Failure::new("EINVAL", "lstatBatch paths must all be strings"))?;
    if paths.iter().map(|path| path.len()).sum::<usize>() > MAX_PATH_BYTES {
        return Err(Failure::new(
            "E2BIG",
            "lstatBatch accepts up to 512 KiB of path bytes",
        ));
    }
    let entries: Vec<_> = paths
        .into_iter()
        .map(|path| match lstat(path) {
            Ok(info) => json!({ "path": path, "info": info }),
            Err(error) => json!({ "path": path, "error": error.to_json() }),
        })
        .collect();
    Ok(json!({ "entries": entries }))
}

/// 解析符号链接与 `.`/`..`，返回 `{ "path": <解析后的绝对路径> }`。
///
/// 实现是平台层的 `sys::realpath`（Unix 系平台上调用 `std::fs::canonicalize`；Windows 额外去掉 `\\?\`
/// 前缀）。路径不存在、链接成环等失败按 syscall `realpath` 报错。
pub fn realpath(path: &str) -> Outcome<Value> {
    sys::realpath(path)
        .map(|resolved| json!({ "path": resolved }))
        .map_err(|error| Failure::io(&error, "realpath", path))
}

/// One directory entry as Node lists it: the name decoded as UTF-8 (invalid bytes replaced), and lstat of the
/// directory joined with that decoded name, so a name that is not valid UTF-8 reports `ENOENT` as in Node. `raw`
/// carries the original bytes of such a name, which libuv sorts by.
///
/// 返回 `readdir` 的一项：`{ name, raw?, info }`，或 lstat 失败时的 `{ name, raw?, error }`。
///
/// - `name` 用 `to_string_lossy` 解码，非法 UTF-8 字节变成 U+FFFD，与 Node 把名字交给 JS 的方式一致。
/// - 随后的 lstat 使用**解码后的名字**拼路径：磁盘上不存在的解码路径会得到 `ENOENT`，这正是 Node 的行为
///   （测试 `dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8` 锁定）。
/// - 仅当原始字节与解码结果不同时附带 `raw`（Unix 由 `sys::raw_name` 提供字节；Windows 返回 `None`），
///   客户端用它按原始字节排序。
/// - 本函数不返回 `Result`：单个条目的失败是数据的一部分，不应中断整个 `readdir`。
pub fn dir_entry(dir: &str, file_name: &OsStr) -> Value {
    let name = file_name.to_string_lossy().into_owned();
    // 拼路径时用的是解码后的名字；非 UTF-8 名字因此指向一个通常不存在的路径，得到 ENOENT。
    let entry_path = Path::new(dir).join(&name).to_string_lossy().into_owned();
    let mut entry = match fs::symlink_metadata(&entry_path) {
        Ok(metadata) => json!({ "name": name, "info": info(&entry_path, &metadata) }),
        Err(error) => {
            json!({ "name": name, "error": Failure::io(&error, "lstat", &entry_path).to_json() })
        }
    };
    // 只有“解码会丢信息”的名字才带 raw：字节相同说明名字本来就是合法 UTF-8，客户端无需原始字节。
    if let Some(raw) = sys::raw_name(file_name).filter(|raw| *raw != name.as_bytes()) {
        entry["raw"] = json!(raw);
    }
    entry
}
