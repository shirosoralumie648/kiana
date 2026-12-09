//! Resolve the current user home directory with Node-compatible environment precedence.

use std::path::PathBuf;

/// `homedir()`（`node:os`）。
///
/// POSIX 上 Node 的 `os.homedir()` **只要 `$HOME` 存在就直接返回**（空串也返回空串，
/// 不会回退到 `getpwuid_r`）；`$HOME` 完全未设置时才查 passwd。Windows 上依次是
/// `USERPROFILE`、`HOMEDRIVE` + `HOMEPATH`。`dirs::home_dir` 会忽略空 `$HOME`，所以这里先自己读。
pub fn home_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(profile));
        }
        if let (Some(drive), Some(path)) = (
            std::env::var_os("HOMEDRIVE").filter(|v| !v.is_empty()),
            std::env::var_os("HOMEPATH").filter(|v| !v.is_empty()),
        ) {
            let mut home = drive;
            home.push(path);
            return Some(PathBuf::from(home));
        }
    } else if let Some(home) = std::env::var_os("HOME") {
        return Some(PathBuf::from(home));
    }
    dirs::home_dir()
}
