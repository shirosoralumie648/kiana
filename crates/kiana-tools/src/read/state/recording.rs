use super::*;

/// `store_digest_with_baseline` 的附加信息：读选项与读取时的规范化文本基线。
pub(super) struct DigestMeta {
    pub(super) selection: Option<ReadSelection>,
    pub(super) baseline: Option<String>,
    pub(super) encoding: Option<DetectedEncoding>,
    pub(super) excerpt_safe: bool,
}

impl ReadScope {
    /// Paths recorded in this scope, without excerpts or historical content.
    pub(crate) fn observed_paths(&self) -> Vec<PathBuf> {
        if self.remote {
            return Vec::new();
        }
        let state = self.lock_state();
        state
            .recency
            .iter()
            .rev()
            .filter(|path| state.by_path.contains_key(*path))
            .cloned()
            .collect()
    }

    pub(crate) fn claim_comparison_warning(&self) -> bool {
        let mut state = self.lock_state();
        if state.comparison_warned {
            return false;
        }
        state.comparison_warned = true;
        true
    }

    pub(crate) fn check_remote_read(&self, path: &Path, contents: &[u8]) -> PriorReadStatus {
        let state = self.lock_state();
        let Some(entry) = state.remote.get(path) else {
            return PriorReadStatus::Missing;
        };
        if entry.record.content_hash != fingerprint_bytes(contents) {
            PriorReadStatus::Changed("content hash changed".to_owned())
        } else if !entry.record.text {
            PriorReadStatus::NotText
        } else {
            PriorReadStatus::Fresh(entry.record.clone())
        }
    }

    pub(super) fn store_remote(
        &self,
        mut record: ReadRecord,
        selection: Option<ReadSelection>,
        baseline: Option<String>,
        encoding: Option<DetectedEncoding>,
    ) -> (ReadRecord, bool) {
        let mut state = self.lock_state();
        let (mut kept_baseline, mut kept_encoding) = (baseline, encoding);
        let unchanged = state.remote.get(&record.real_path).is_some_and(|entry| {
            if entry.record.content_hash != record.content_hash {
                return false;
            }
            for range in &entry.record.ranges {
                merge_range(&mut record.ranges, *range);
            }
            record.text |= entry.record.text;
            keep_existing_meta(entry, &mut kept_baseline, &mut kept_encoding);
            selection.is_some() && entry.selection == selection
        });
        if state.remote.len() >= MAX_READ_RECORDS
            && !state.remote.contains_key(&record.real_path)
            && let Some(oldest) = state.remote.keys().next().cloned()
        {
            state.remote.remove(&oldest);
        }
        state.remote.insert(
            record.real_path.clone(),
            ReadStateEntry {
                record: record.clone(),
                selection,
                excerpt_range: None,
                baseline: kept_baseline,
                encoding: kept_encoding,
            },
        );
        (record, unchanged)
    }

    /// 与 [`Self::store`] 相同，但使用调用方预先算好的内容指纹与行数。
    ///
    /// 压缩恢复只需要校验指纹，不应为了重新计算哈希把大文件整体读进内存；调用方用
    /// [`fingerprint_file`] 流式计算后再走这里。
    pub(in crate::read) fn store_digest(
        &self,
        absolute_path: &Path,
        content_hash: u64,
        line_count: u64,
        ranges: Vec<LineRange>,
        text: bool,
        selection: Option<ReadSelection>,
    ) -> Option<(ReadRecord, bool)> {
        self.store_digest_with_baseline(
            absolute_path,
            content_hash,
            line_count,
            ranges,
            text,
            DigestMeta {
                selection,
                baseline: None,
                encoding: None,
                excerpt_safe: false,
            },
        )
    }

    /// 与 [`Self::record_read`] 相同，但使用调用方预先算好的内容指纹与行数。
    pub fn record_read_digest(
        &self,
        absolute_path: &Path,
        content_hash: u64,
        line_count: u64,
        ranges: Vec<LineRange>,
    ) -> Option<ReadRecord> {
        self.store_digest(absolute_path, content_hash, line_count, ranges, true, None)
            .map(|(record, _)| record)
    }

    /// 流式读取使用：预先算好的指纹、行数，以及检测出的编码与规范化基线。
    pub(in crate::read) fn store_digest_encoded(
        &self,
        absolute_path: &Path,
        content_hash: u64,
        line_count: u64,
        ranges: Vec<LineRange>,
        text: bool,
        selection: Option<ReadSelection>,
        encoding: Option<DetectedEncoding>,
        baseline: Option<String>,
    ) -> Option<(ReadRecord, bool)> {
        self.store_digest_with_baseline(
            absolute_path,
            content_hash,
            line_count,
            ranges,
            text,
            DigestMeta {
                selection,
                baseline,
                encoding,
                excerpt_safe: false,
            },
        )
    }

    /// [`Self::store_digest`] 的完整版本，同时携带读取时的规范化文本基线。
    pub(super) fn store_digest_with_baseline(
        &self,
        absolute_path: &Path,
        content_hash: u64,
        line_count: u64,
        ranges: Vec<LineRange>,
        text: bool,
        meta: DigestMeta,
    ) -> Option<(ReadRecord, bool)> {
        let DigestMeta {
            selection,
            baseline,
            encoding,
            excerpt_safe,
        } = meta;
        if self.remote {
            let record = ReadRecord {
                dev: 0,
                ino: 0,
                real_path: absolute_path.to_owned(),
                mtime: None,
                size: 0,
                content_hash,
                line_count,
                ranges: normalize_ranges(ranges, line_count),
                text,
                captured_at_ms: now_epoch_millis(),
            };
            return Some(self.store_remote(record, selection, baseline, encoding));
        }
        let real_path = kiana_sandbox::resolve_real_path(absolute_path).ok()?;
        let (metadata, (dev, ino)) = metadata_with_identity(&real_path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        if ino == 0 {
            // FAT/exFAT/SMB 等文件系统不提供可靠 inode；宁可让写入门禁拒绝，也不猜。
            return None;
        }
        let identity = FileIdentity { dev, ino };
        let mtime = metadata.modified().ok();
        let size = metadata.len();
        let ranges = normalize_ranges(ranges, line_count);
        let excerpt_range = excerpt_range(excerpt_safe, selection, &baseline, &ranges);

        let mut map = self.lock_state();
        // 同一路径现在指向不同 inode：旧快照已经失效（文件被替换）。
        if let Some(previous) = map.by_path.get(&real_path).copied()
            && previous != identity
        {
            map.by_identity.remove(&previous);
        }

        let mut unchanged = false;
        let mut kept_baseline = baseline;
        let mut kept_encoding = encoding;
        let record = match map.by_identity.get(&identity) {
            Some(entry)
                if entry.record.size == size
                    && entry.record.mtime == mtime
                    && entry.record.content_hash == content_hash =>
            {
                let existing = &entry.record;
                unchanged = selection.is_some()
                    && entry.selection == selection
                    && existing.real_path == real_path;
                // 同一份字节的再次读取：保留既有范围（sticky 语义），仅并集新范围。
                let mut merged = existing.ranges.clone();
                if text {
                    for range in ranges {
                        merge_range(&mut merged, range);
                    }
                }
                keep_existing_meta(entry, &mut kept_baseline, &mut kept_encoding);
                ReadRecord {
                    dev,
                    ino,
                    real_path: real_path.clone(),
                    mtime,
                    size,
                    content_hash,
                    line_count,
                    ranges: merged,
                    text: existing.text || text,
                    captured_at_ms: now_epoch_millis(),
                }
            }
            _ => ReadRecord {
                dev,
                ino,
                real_path: real_path.clone(),
                mtime,
                size,
                content_hash,
                line_count,
                ranges,
                text,
                captured_at_ms: now_epoch_millis(),
            },
        };

        evict_oldest_if_full(&mut map, identity);
        map.recency.retain(|path| path != &real_path);
        map.recency.push(real_path.clone());
        map.by_path.insert(real_path, identity);
        map.by_identity.insert(
            identity,
            ReadStateEntry {
                record: record.clone(),
                selection,
                excerpt_range,
                baseline: kept_baseline,
                encoding: kept_encoding,
            },
        );
        Some((record, unchanged))
    }
}

/// 再次读取同一份字节时保留已有的基线/编码（本次没有提供时）。
fn keep_existing_meta(
    entry: &ReadStateEntry,
    baseline: &mut Option<String>,
    encoding: &mut Option<DetectedEncoding>,
) {
    if baseline.is_none() {
        *baseline = entry.baseline.clone();
    }
    if encoding.is_none() {
        *encoding = entry.encoding;
    }
}

fn excerpt_range(
    safe: bool,
    selection: Option<ReadSelection>,
    baseline: &Option<String>,
    ranges: &[LineRange],
) -> Option<LineRange> {
    (safe && selection.is_some() && baseline.is_some() && ranges.len() == 1).then(|| ranges[0])
}

fn evict_oldest_if_full(map: &mut ReadStateMap, identity: FileIdentity) {
    if map.by_identity.len() >= MAX_READ_RECORDS
        && !map.by_identity.contains_key(&identity)
        && let Some(oldest) = map.recency.iter().find_map(|path| {
            let identity = map.by_path.get(path)?;
            let entry = map.by_identity.get(identity)?;
            (entry.record.real_path == *path).then_some(*identity)
        })
    {
        map.by_identity.remove(&oldest);
        map.by_path.retain(|_, identity| *identity != oldest);
        let paths = &map.by_path;
        map.recency.retain(|path| paths.contains_key(path));
    }
}
