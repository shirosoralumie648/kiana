use crate::remote::env::path::PathFlavor;
use crate::remote::env::{FileError, FileErrorCode, FileInfo, FileKind};
use serde::Deserialize;
use serde_json::Value;

use super::paths::path_basename;

/// daemon 发来的 info 记录。
///
/// daemon 的 info 记录是 `{ name, kind, size, mtimeSec, mtimeNsec, dev, ino }`；这里只反序列化
/// `kind`/`size`/`mtimeSec`/`mtimeNsec`，`name`（由 `to_info` 用 path 的 basename 计算）与
/// `dev`/`ino` 都被忽略。数值用 `f64` 承载 JSON number；`size`/`mtime` 缺失时由 serde 填 0；
/// `kind` 没有默认值，缺失会让整个解析失败。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFileInfo {
    kind: String,
    #[serde(default)]
    size: f64,
    #[serde(default)]
    mtime_sec: f64,
    #[serde(default)]
    mtime_nsec: f64,
}

/// 把 daemon 的 info JSON 转成 [`FileInfo`]；`name` 取 `path` 的 basename。
///
/// - `kind` 只接受 `file`/`directory`/`symlink`，其余（包括 daemon 对 FIFO、socket、设备
///   报的 `other`）一律返回 `invalid` + `"Unsupported file type"`，并带上 `path`；
/// - `size` 缺失、非有限或为负时按 0 处理；
/// - `mtime_ms = mtime_sec * 1000 + mtime_nsec / 1e6`，可以是小数。
///
/// 反序列化失败（缺 `kind`、字段类型不对）与不支持的 kind 走同一条 `invalid` 路径。
pub(super) fn to_info(
    path: &str,
    remote: &Value,
    flavor: PathFlavor,
) -> Result<FileInfo, FileError> {
    let Ok(remote) = serde_json::from_value::<RemoteFileInfo>(remote.clone()) else {
        return Err(
            FileError::new(FileErrorCode::Invalid, "Unsupported file type").with_path(path),
        );
    };
    let kind = match remote.kind.as_str() {
        "file" => FileKind::File,
        "directory" => FileKind::Directory,
        "symlink" => FileKind::Symlink,
        // `"other"` (and anything an older daemon might send) is not part of the contract.
        _ => {
            return Err(
                FileError::new(FileErrorCode::Invalid, "Unsupported file type").with_path(path),
            );
        }
    };
    let size = if remote.size.is_finite() && remote.size >= 0.0 {
        remote.size as u64
    } else {
        0
    };
    Ok(FileInfo {
        name: path_basename(flavor, path),
        path: path.to_owned(),
        kind,
        size,
        mtime_ms: remote.mtime_sec * 1000.0 + remote.mtime_nsec / 1e6,
    })
}
