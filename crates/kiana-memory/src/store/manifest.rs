use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::entry::{MemoryHeader, expiration_at};
use crate::error::{MemoryResult, io_error};

use super::{
    INDEX_FILE_NAME, Manifest, ManifestEntry, MemoryStore, RecallScan, SUMMARY_FILE_NAME, ScanError,
};

/// 扫描读取文件数的预算倍数：停用项和坏文件不占可用候选名额，但仍受读取硬上限约束。
const MANIFEST_READ_BUDGET_FACTOR: usize = 2;

impl MemoryStore {
    /// 扫描召回 manifest：最多 `scan_max_files` 个可用条目，实际读取至多
    /// `MANIFEST_READ_BUDGET_FACTOR × scan_max_files` 个文件，每个只读前 `scan_max_lines` 行。
    pub fn scan_manifest(&self) -> MemoryResult<Manifest> {
        self.scan_manifest_at(SystemTime::now())
    }

    /// 用给定时间扫描（测试可注入）。
    pub fn scan_manifest_at(&self, now: SystemTime) -> MemoryResult<Manifest> {
        self.with_read_lock(|_| {
            self.scan_manifest_locked(now, false)
                .map(|scan| scan.manifest)
        })
    }

    /// Scan for ordinary recall, keeping inactive headers for context while filling candidate slots.
    pub fn scan_recall_at(&self, now: SystemTime) -> MemoryResult<RecallScan> {
        self.with_read_lock(|_| self.scan_manifest_locked(now, true))
    }

    /// Bind the header scan to the index revision before any provider call.
    /// No read lock is held across inference.
    pub(crate) fn scan_for_extraction(&self) -> MemoryResult<(u64, Manifest, Vec<String>)> {
        self.with_read_lock(|_| {
            let revision = self
                .read_index_optional(false)?
                .map_or(0, |index| index.revision);
            // Match the id exclusions used by the write lock. Never expose
            // tombstones or topic bodies to either model call.
            let retired = super::read_tombstones(&self.paths.tombstone_path)?
                .into_iter()
                .map(|t| t.entry_id)
                .collect();
            Ok((
                revision,
                self.scan_manifest_locked(SystemTime::now(), false)?
                    .manifest,
                retired,
            ))
        })
    }

    fn scan_manifest_locked(&self, now: SystemTime, recall: bool) -> MemoryResult<RecallScan> {
        let mut files = Vec::new();
        collect_markdown_files(&self.paths.root, &mut files)?;
        files.sort();
        let scanned_files = files.len();
        let mut stamped = Vec::with_capacity(files.len());
        for path in files {
            match fs::metadata(&path) {
                Ok(metadata) => match metadata.modified() {
                    Ok(mtime) => stamped.push((path, mtime)),
                    Err(_) => continue,
                },
                Err(_) => continue,
            }
        }
        // 最新优先；同一 mtime 按路径稳定排序。
        stamped.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        let sorted_total = stamped.len();
        let scan_max_files = self.config.limits.scan_max_files;
        let read_limit = scan_max_files.saturating_mul(MANIFEST_READ_BUDGET_FACTOR);

        let mut entries = Vec::new();
        let mut errors = Vec::new();
        let mut read_files = 0usize;
        let mut usable = 0usize;
        let mut inactive_paths = Vec::new();
        for (path, mtime) in stamped {
            if (if recall { usable } else { entries.len() }) >= scan_max_files
                || read_files >= read_limit
            {
                break;
            }
            read_files += 1;
            let fallback_id = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_string();
            match read_prefix_lines(&path, self.config.limits.scan_max_lines) {
                Ok(prefix) => match MemoryHeader::from_prefix(&prefix, &fallback_id) {
                    Ok(header) => {
                        // Exclude names and descriptions too, before either selector sees them.
                        if header
                            .withheld_until_ms
                            .is_some_and(|end| end == 0 || system_time_millis(now) < end)
                        {
                            continue;
                        }
                        let inactive = recall
                            && header.valid_interval.is_some_and(|(start, end)| {
                                let now_ms = system_time_millis(now);
                                start.is_some_and(|start| now_ms < start)
                                    || end.is_some_and(|end| now_ms >= end)
                            });
                        let superseded = recall && header.superseded_by.is_some();
                        if inactive {
                            inactive_paths.push(path.clone());
                        }
                        if !inactive && !superseded {
                            usable += 1;
                        }
                        let relative_path = path
                            .strip_prefix(&self.paths.root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .replace('\\', "/");
                        entries.push(ManifestEntry {
                            layer: self.layer(),
                            id: header.id,
                            name: header.name,
                            description: header.description,
                            mtype: header.mtype,
                            preference_scope: header.preference_scope,
                            aliases: header.aliases,
                            superseded_by: header.superseded_by,
                            revision: header.revision,
                            derived_from: header.derived_from,
                            source_key: header.source_key,
                            path: path.clone(),
                            relative_path,
                            mtime,
                            mtime_ms: system_time_millis(mtime),
                            age_days: age_days(now, mtime),
                            expires_at_ms: expiration_at(
                                header.last_verified_at_ms,
                                header.ttl_started_at_ms,
                                system_time_millis(mtime),
                            ),
                        });
                    }
                    Err(message) => errors.push(ScanError { path, message }),
                },
                Err(error) => errors.push(ScanError {
                    path,
                    message: error.to_string(),
                }),
            }
        }
        let truncated = read_files < sorted_total;
        let base_count = entries.len().min(scan_max_files);
        Ok(RecallScan {
            manifest: Manifest {
                entries,
                scanned_files,
                read_files,
                truncated,
                errors,
            },
            base_count,
            inactive_paths,
        })
    }
}

/// 收集所有主题 markdown 文件（跳过索引/摘要/状态/备份/隐藏文件）。
fn collect_markdown_files(root: &Path, out: &mut Vec<PathBuf>) -> MemoryResult<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(root, error)),
    };
    for item in entries {
        let item = item.map_err(|error| io_error(root, error))?;
        let path = item.path();
        let file_type = item.file_type().map_err(|error| io_error(&path, error))?;
        // 不跟随 symlink：避免目录环和把 scope 外的文件当作记忆注入。
        if file_type.is_symlink() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name == "state" || name == "node_modules" {
            continue;
        }
        if file_type.is_dir() {
            collect_markdown_files(&path, out)?;
            continue;
        }
        if !file_type.is_file() || !name.ends_with(".md") || name.ends_with(".bak") {
            continue;
        }
        if name == INDEX_FILE_NAME || name == SUMMARY_FILE_NAME {
            continue;
        }
        out.push(path);
    }
    Ok(())
}

/// 读取文件前 `max_lines` 行（只读 frontmatter，不把正文读进内存）。
fn read_prefix_lines(path: &Path, max_lines: usize) -> std::io::Result<String> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut out = String::new();
    for line in reader.lines().take(max_lines) {
        let line = line?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

pub(super) fn system_time_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn age_days(now: SystemTime, then: SystemTime) -> u64 {
    now.duration_since(then)
        .map(|duration| duration.as_secs() / 86_400)
        .unwrap_or(0)
}
