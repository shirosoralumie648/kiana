//! 限制每个日志文件的读取量与保留行数，诊断导出只读取符合条件的普通文件。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use kiana_config::logging::{DEFAULT_MAX_LOG_FILES, log_dir, log_path, rotated_path};

const MAX_LINES: usize = 200;
const MAX_BYTES_PER_FILE: usize = 256 * 1024;

#[derive(Default)]
pub(super) struct RecentLogs {
    pub(super) text: String,
    pub(super) lines: usize,
    pub(super) sources_read: usize,
    pub(super) sources_unreadable: usize,
}

impl RecentLogs {
    pub(super) fn collect(agent_dir: &Path) -> Self {
        let base = log_path(agent_dir);
        let mut recent = Self::default();
        match fs::symlink_metadata(log_dir(agent_dir)) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return recent,
            _ => {
                recent.sources_unreadable = 1;
                return recent;
            }
        }
        let mut lines = Vec::with_capacity(MAX_LINES);
        for index in 0..DEFAULT_MAX_LOG_FILES {
            let path = if index == 0 {
                base.clone()
            } else {
                rotated_path(&base, index)
            };
            let tail = match read_complete_tail(&path) {
                Ok(tail) => tail,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    recent.sources_unreadable += 1;
                    continue;
                }
            };
            recent.sources_read += 1;
            lines.extend(
                tail.lines()
                    .rev()
                    .take(MAX_LINES - lines.len())
                    .map(str::to_owned),
            );
            if lines.len() == MAX_LINES {
                break;
            }
        }
        recent.lines = lines.len();
        for line in lines.into_iter().rev() {
            recent.text.push_str(&line);
            recent.text.push('\n');
        }
        recent
    }
}

pub(super) fn open_regular(path: &Path) -> io::Result<File> {
    fn ensure_regular(metadata: fs::Metadata) -> io::Result<()> {
        if metadata.is_file() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "diagnostics source must be a regular file",
            ))
        }
    }
    ensure_regular(fs::symlink_metadata(path)?)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    ensure_regular(file.metadata()?)?;
    Ok(file)
}

fn read_complete_tail(path: &Path) -> io::Result<String> {
    let mut file = open_regular(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(MAX_BYTES_PER_FILE as u64);
    let mut bytes = Vec::new();
    let mut partial_first_line = false;
    if start > 0 {
        file.seek(SeekFrom::Start(start - 1))?;
        let mut previous = [0];
        file.read_exact(&mut previous)?;
        partial_first_line = previous[0] != b'\n';
    }
    file.take(len - start).read_to_end(&mut bytes)?;
    // Partial records may contain the suffix of a credential whose identifying prefix was cut.
    let first = if partial_first_line {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |position| position + 1)
    } else {
        0
    };
    let window = &bytes[first..];
    let complete = window
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(&[][..], |last| &window[..=last]);
    Ok(String::from_utf8_lossy(complete).into_owned())
}
