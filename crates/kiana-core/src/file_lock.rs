//! 跨进程互斥文件锁。
//!
//! 语义与 `flock(2)` 一致：锁绑定在 **open file description** 上，因此同一进程里对同一
//! 路径再次 `open` + `flock` 也会冲突；每次 `Drop` 关闭 fd 时内核自动释放锁，进程崩溃
//! 不会留下死锁。锁文件本身不会被删除：删除会引入 inode 替换竞态，后续进程可能锁住
//! 一个已被替换的旧 inode。
//!
//! 本模块只提供最小原语，不负责重试、超时或进程内共享；需要“同一进程多个持有者共享一把
//! 锁”的调用方（例如 `kiana-session-core` 的会话 writer lease）应在自己的注册表里用
//! `Arc` 维护引用计数。
//!
//! 非 Unix 平台退化为 `create_new` 独占文件。该实现没有内核自动回收：持有者崩溃后会留下
//! `.exclusive` 文件，需要上层按 pid/时间戳清理；Kiana 的会话写入路径以 Unix 为主，
//! 非 Unix 仅保证语义可编译、可测试。
//!
//! TS 源：`reference_project/oh-my-pi/packages/coding-agent/src/session/session-storage.ts`
//! 的 session lease（`flock` + 不删除锁文件）。

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// 已持有的独占文件锁；`Drop` 时关闭 fd 并释放锁。
#[derive(Debug)]
pub struct FileLock {
    path: PathBuf,
    /// 持有 fd 以维持 `flock`；字段本身不需要读取。
    #[cfg(unix)]
    _file: File,
    #[cfg(not(unix))]
    exclusive_path: PathBuf,
}

impl FileLock {
    /// 尝试获取独占锁，不等待。
    ///
    /// 返回 `Ok(None)` 表示锁被其他持有者占用（`EWOULDBLOCK`/`EAGAIN`）；
    /// `Err` 表示打开锁文件或 `flock` 本身失败。
    pub fn try_acquire_exclusive(path: impl AsRef<Path>) -> io::Result<Option<Self>> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)?;
            loop {
                // SAFETY: `fd` 来自仍然存活的 `file`；`flock` 只操作该 fd。
                let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                if result == 0 {
                    return Ok(Some(Self {
                        path,
                        _file: file,
                    }));
                }
                let error = io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(code) if code == libc::EWOULDBLOCK || code == libc::EAGAIN => {
                        return Ok(None);
                    }
                    Some(code) if code == libc::EINTR => continue,
                    _ => return Err(error),
                }
            }
        }
        #[cfg(not(unix))]
        {
            let exclusive_path = path.with_extension("exclusive");
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&exclusive_path)
            {
                Ok(_) => Ok(Some(Self {
                    path,
                    exclusive_path,
                })),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
                Err(error) => Err(error),
            }
        }
    }

    /// 锁文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(not(unix))]
impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.exclusive_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_open_description_conflicts_and_release_unblocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lock");
        let first = FileLock::try_acquire_exclusive(&path).unwrap().expect("first lock");
        // `flock` 绑定 open file description：同一进程的第二次 open 也会冲突。
        assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_none());
        drop(first);
        assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_some());
    }

    #[test]
    fn lock_file_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lock");
        {
            let _lock = FileLock::try_acquire_exclusive(&path).unwrap().unwrap();
        }
        assert!(path.exists());
    }
}
