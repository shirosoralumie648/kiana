//! 带大小上限、独占锁和保留期清理的完整命令输出文件。

use std::collections::VecDeque;
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{join_output_path, open_new};

/// 完整命令输出文件的默认上限：64 MiB。
///
/// 超过上限时保留头部、省略说明和尾部，文件总大小不超过该值。
pub const DEFAULT_FULL_OUTPUT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// 完整输出文件默认保留天数（与 `sessionRetention.cleanupPeriodDays` 的默认值一致）。
pub const DEFAULT_OUTPUT_RETENTION_DAYS: u32 = 30;

/// 完整命令输出目录：`<agentDir>/outputs`。
pub fn output_files_dir() -> PathBuf {
    crate::config::get_outputs_dir()
}

/// 在指定目录下生成新的输出文件路径（`<dir>/<prefix>-<16 位 hex><extension>`）。
fn create_output_file_path_in(dir: &Path, prefix: &str, extension: &str) -> io::Result<PathBuf> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;

    let mut hex = String::with_capacity(16);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }

    let file_name = format!("{prefix}-{hex}{extension}");
    Ok(join_output_path(dir, &file_name))
}

/// 对已打开的文件尝试取得独占锁；遇到竞争返回 `Ok(false)`。
fn try_lock_file(file: &std::fs::File) -> io::Result<bool> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(error))
                if error.kind() == io::ErrorKind::Interrupted => {}
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

/// 带大小上限的完整输出文件。
///
/// 打开后一直持有独占文件锁，直到值被丢弃；[`cleanup_old_output_files`] 遇到被锁的文件会
/// 跳过，因此另一个 Kiana 正在写的输出不会被删。
///
/// 写入策略：前 `max_bytes / 2` 字节直接写文件；其余字节先进入内存尾缓冲，只保留最后
/// `max_bytes - max_bytes / 2` 字节。`finish()` 时：
///
/// - 总写入量不超过 `max_bytes`：把尾缓冲原样追加，文件内容与输入逐字一致；
/// - 总写入量超过 `max_bytes`：写入 `\n\n[... N bytes omitted ...]\n\n` 和尾缓冲，丢弃
///   与省略标记等长的尾部开头，最终文件大小不超过 `max_bytes`。
#[derive(Debug)]
pub struct BoundedOutputFile {
    path: PathBuf,
    writer: BufWriter<std::fs::File>,
    max_bytes: usize,
    head_limit: usize,
    tail_limit: usize,
    written_head: usize,
    total_bytes: usize,
    tail: VecDeque<u8>,
    finalized: bool,
}

impl BoundedOutputFile {
    /// 输出文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 底层文件句柄（用于存档时克隆描述符）。
    pub fn get_ref(&self) -> &std::fs::File {
        self.writer.get_ref()
    }

    /// 已收到的原始字节总数（不是最终文件大小）。
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// 配置的文件大小上限。
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// 追加一块原始字节。`finish()` 之后继续写入会返回错误。
    pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        if self.finalized {
            return Err(io::Error::other("bounded output file already finalized"));
        }
        if data.is_empty() {
            return Ok(());
        }

        let mut remaining = data;
        if self.written_head < self.head_limit {
            let take = remaining.len().min(self.head_limit - self.written_head);
            self.writer.write_all(&remaining[..take])?;
            self.written_head += take;
            remaining = &remaining[take..];
        }
        if !remaining.is_empty() {
            self.tail.extend(remaining);
            let excess = self.tail.len().saturating_sub(self.tail_limit);
            if excess > 0 {
                self.tail.drain(..excess);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(data.len());
        Ok(())
    }

    /// 结束写入：写出尾部与省略标记并 flush。可重复调用。
    pub fn finish(&mut self) -> io::Result<()> {
        if self.finalized {
            return Ok(());
        }

        if self.total_bytes > self.max_bytes {
            let mut kept_tail = self.tail.len();
            let mut marker = String::new();
            for _ in 0..8 {
                let omitted = self.total_bytes - self.written_head - kept_tail;
                marker = omitted_marker(omitted);
                let next = self
                    .tail_limit
                    .saturating_sub(marker.len())
                    .min(self.tail.len());
                if next == kept_tail {
                    break;
                }
                kept_tail = next;
            }
            let omitted = self.total_bytes - self.written_head - kept_tail;
            marker = omitted_marker(omitted);
            let allowed_tail = self.tail_limit.saturating_sub(marker.len());
            if kept_tail > allowed_tail {
                kept_tail = allowed_tail;
                let omitted = self.total_bytes - self.written_head - kept_tail;
                marker = omitted_marker(omitted);
            }
            let drop_count = self.tail.len().saturating_sub(kept_tail);
            if drop_count > 0 {
                self.tail.drain(..drop_count);
            }
            self.writer.write_all(marker.as_bytes())?;
        }

        let (front, back) = self.tail.as_slices();
        self.writer.write_all(front)?;
        self.writer.write_all(back)?;
        self.tail.clear();
        self.writer.flush()?;
        self.finalized = true;
        Ok(())
    }
}

fn omitted_marker(omitted: usize) -> String {
    format!("\n\n[... {omitted} bytes omitted ...]\n\n")
}

/// 在 `<agentDir>/outputs` 创建带大小上限的完整输出文件。
///
/// 目录不存在时自动创建；文件仍以 `create_new` + `0o600` 创建并持有独占锁。
pub fn create_bounded_output_file(
    prefix: &str,
    extension: &str,
    max_bytes: usize,
) -> io::Result<BoundedOutputFile> {
    create_bounded_output_file_in(&output_files_dir(), prefix, extension, max_bytes)
}

/// 在指定目录创建带大小上限的完整输出文件（便于测试与复用）。
pub fn create_bounded_output_file_in(
    dir: &Path,
    prefix: &str,
    extension: &str,
    max_bytes: usize,
) -> io::Result<BoundedOutputFile> {
    std::fs::create_dir_all(dir)?;
    let path = create_output_file_path_in(dir, prefix, extension)?;
    let file = open_new(&path)?;
    match try_lock_file(&file) {
        Ok(true) => {}
        Ok(false) => {
            let _ = std::fs::remove_file(&path);
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("output file is already locked: {}", path.display()),
            ));
        }
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
    }
    let head_limit = max_bytes / 2;
    let tail_limit = max_bytes - head_limit;
    Ok(BoundedOutputFile {
        path,
        writer: BufWriter::new(file),
        max_bytes,
        head_limit,
        tail_limit,
        written_head: 0,
        total_bytes: 0,
        tail: VecDeque::new(),
        finalized: false,
    })
}

/// 清理一次输出目录后的计数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputCleanupSummary {
    /// 已删除的过期文件数。
    pub removed: usize,
    /// 仍持有锁（正在被使用）而跳过的文件数。
    pub skipped_locked: usize,
    /// 尚未超过保留期而跳过的文件数。
    pub skipped_recent: usize,
    /// 打开或删除失败的文件数。
    pub failed: usize,
}

/// 清理 `dir` 中最后修改时间早于 `max_age` 的完整输出文件。
///
/// 只处理普通文件（不跟随符号链接）；目录不存在时返回空计数。正在被其他进程或任务持有
/// 独占锁的文件会跳过并计入 `skipped_locked`，不会被删除。
pub fn cleanup_old_output_files(dir: &Path, max_age: Duration) -> io::Result<OutputCleanupSummary> {
    cleanup_old_output_files_at(dir, max_age, SystemTime::now())
}

/// 与 [`cleanup_old_output_files`] 相同，但使用调用方提供的时间（便于测试）。
pub fn cleanup_old_output_files_at(
    dir: &Path,
    max_age: Duration,
    now: SystemTime,
) -> io::Result<OutputCleanupSummary> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(OutputCleanupSummary::default());
        }
        Err(error) => return Err(error),
    };

    let mut summary = OutputCleanupSummary::default();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let modified = match entry.metadata().and_then(|metadata| metadata.modified()) {
            Ok(modified) => modified,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        let age = match now.duration_since(modified) {
            Ok(age) => age,
            Err(_) => {
                summary.skipped_recent += 1;
                continue;
            }
        };
        if age < max_age {
            summary.skipped_recent += 1;
            continue;
        }

        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        match try_lock_file(&file) {
            Ok(true) => {}
            Ok(false) => {
                summary.skipped_locked += 1;
                continue;
            }
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        }

        // Unix 上可以在持锁时直接 unlink；其他平台先释放句柄再删除。
        #[cfg(unix)]
        let removed = std::fs::remove_file(&path);
        #[cfg(not(unix))]
        let removed = {
            drop(file);
            std::fs::remove_file(&path)
        };
        match removed {
            Ok(()) => summary.removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => summary.failed += 1,
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_files_dir_is_under_the_agent_dir() {
        let dir = output_files_dir();
        assert_eq!(
            dir.file_name().and_then(|name| name.to_str()),
            Some("outputs")
        );
    }

    #[test]
    fn bounded_output_preserves_small_payload_exactly_and_holds_a_lock() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut output =
            create_bounded_output_file_in(temp.path(), "kiana-bash", ".log", 1024).expect("create");
        assert_eq!(output.path().parent(), Some(temp.path()));
        output.write_all(b"hello ").expect("write");
        output.write_all(b"world\n").expect("write");
        output.finish().expect("finish");
        assert!(output.write_all(b"late").is_err());

        let content = std::fs::read(output.path()).expect("read");
        assert_eq!(content, b"hello world\n");
        assert_eq!(output.total_bytes(), 12);

        // 写入期间文件持有独占锁，清理逻辑拿不到锁就不能删。
        let second = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(output.path())
            .expect("open");
        assert!(!try_lock_file(&second).expect("lock check"));
        drop(output);
        assert!(try_lock_file(&second).expect("lock check"));
    }

    #[test]
    fn bounded_output_keeps_head_tail_and_marker_within_limit() {
        let temp = tempfile::tempdir().expect("tempdir");
        let limit = 1024;
        let mut output = create_bounded_output_file_in(temp.path(), "kiana-bash", ".log", limit)
            .expect("create");
        let payload: String = (0..2000)
            .map(|index| format!("line-{index:04}\n"))
            .collect();
        for chunk in payload.as_bytes().chunks(137) {
            output.write_all(chunk).expect("write");
        }
        output.finish().expect("finish");

        let bytes = std::fs::read(output.path()).expect("read");
        assert!(
            bytes.len() <= limit,
            "file size {} exceeds {limit}",
            bytes.len()
        );
        assert_eq!(output.total_bytes(), payload.len());
        let text = String::from_utf8(bytes).expect("utf8");
        assert!(text.starts_with(&payload[..256]));
        assert!(text.contains("bytes omitted"));
        assert!(text.ends_with("line-1999\n"));
        assert!(text.ends_with(&payload[payload.len() - 256..]));
    }

    #[test]
    fn cleanup_skips_locked_and_recent_output_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut old_unlocked =
            create_bounded_output_file_in(temp.path(), "kiana-old", ".log", 1024).expect("create");
        old_unlocked.write_all(b"old").expect("write");
        old_unlocked.finish().expect("finish");
        let old_unlocked_path = old_unlocked.path().to_path_buf();
        drop(old_unlocked);

        let mut old_locked =
            create_bounded_output_file_in(temp.path(), "kiana-live", ".log", 1024).expect("create");
        old_locked.write_all(b"live").expect("write");
        old_locked.finish().expect("finish");
        let old_locked_path = old_locked.path().to_path_buf();

        let recent = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temp.path().join("recent.log"))
            .expect("create recent");
        drop(recent);

        let max_age = Duration::from_secs(30 * 24 * 60 * 60);
        let now = SystemTime::now();
        let recent_summary =
            cleanup_old_output_files_at(temp.path(), max_age, now).expect("cleanup");
        assert_eq!(recent_summary.removed, 0);
        assert_eq!(recent_summary.skipped_recent, 3);

        let later = now + Duration::from_secs(31 * 24 * 60 * 60);
        let summary = cleanup_old_output_files_at(temp.path(), max_age, later).expect("cleanup");
        assert_eq!(summary.removed, 2);
        assert_eq!(summary.skipped_locked, 1);
        assert_eq!(summary.failed, 0);
        assert!(!old_unlocked_path.exists());
        assert!(old_locked_path.exists());
        assert!(!temp.path().join("recent.log").exists());

        drop(old_locked);
        let summary = cleanup_old_output_files_at(temp.path(), max_age, later).expect("cleanup");
        assert_eq!(summary.removed, 1);
        assert!(!old_locked_path.exists());
    }

    #[test]
    fn cleanup_missing_output_dir_is_a_no_op() {
        let temp = tempfile::tempdir().expect("tempdir");
        let missing = temp.path().join("does-not-exist");
        let summary = cleanup_old_output_files(&missing, Duration::from_secs(1)).expect("cleanup");
        assert_eq!(summary, OutputCleanupSummary::default());
    }
}
