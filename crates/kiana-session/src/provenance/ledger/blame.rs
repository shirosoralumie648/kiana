//! Answer blame queries using only proven file revisions and covered line ranges.

use super::*;

impl FileProvenanceLedger {
    /// Queries host-recorded provenance for a path and optional line range (in-memory records only).
    ///
    /// Never fabricates or guesses attribution from timestamp proximity; unproven ranges
    /// return an explicit [`BlameStatus::Unknown`] entry.
    pub fn blame(&self, query: &KianaBlameQuery) -> Vec<KianaBlameEntry> {
        self.blame_inner(query, false)
    }

    /// Queries host-recorded provenance and cross-checks current disk content SHA-256 against
    /// the latest recorded `after_sha256` to flag stale entries and unrecorded disk edits.
    pub fn blame_against_workdir(&self, query: &KianaBlameQuery) -> Vec<KianaBlameEntry> {
        self.blame_inner(query, true)
    }

    fn blame_inner(&self, query: &KianaBlameQuery, check_disk: bool) -> Vec<KianaBlameEntry> {
        let Ok(relative) = normalize_workspace_relative(&self.workdir, Path::new(&query.path))
        else {
            return vec![unknown_blame_entry(
                query.path.clone(),
                query.line_start,
                query.line_end,
                false,
                "path is outside workspace bounds",
            )];
        };

        let line_filter = match (query.line_start, query.line_end) {
            (Some(start), Some(end)) => Some((start.min(end).max(1), start.max(end).max(1))),
            (Some(start), None) => Some((start.max(1), start.max(1))),
            (None, Some(end)) => Some((1, end.max(1))),
            (None, None) => None,
        };

        let disk_state = check_disk.then(|| hash_regular_file_if_present(&self.workdir, &relative));
        let latest_mutation = self.latest_mutation_for_path(&relative);
        let disk_diverged = match (&disk_state, latest_mutation) {
            (Some(DiskFileState::Present(disk_hash)), Some(latest)) => {
                latest.kind == FileChangeKind::Delete
                    || latest.after_sha256.as_deref() != Some(disk_hash.as_str())
            }
            (Some(DiskFileState::Missing), Some(latest)) => {
                latest.kind != FileChangeKind::Delete && latest.after_sha256.is_some()
            }
            _ => false,
        };

        let mut entries = Vec::new();
        for record in self.records.iter().rev() {
            if record.path != relative {
                continue;
            }
            if !query.include_reads && !record.kind.is_mutation() {
                continue;
            }
            let record_stale = match &disk_state {
                Some(DiskFileState::Present(disk_hash)) => {
                    record.kind == FileChangeKind::Delete
                        || record
                            .after_sha256
                            .as_deref()
                            .is_some_and(|recorded| recorded != disk_hash.as_str())
                }
                Some(DiskFileState::Missing) => {
                    record.kind != FileChangeKind::Delete && record.after_sha256.is_some()
                }
                _ => false,
            };

            if let Some(entry) = blame_for_record(record, line_filter, record_stale) {
                entries.push(entry);
            }
        }

        if disk_diverged {
            entries.insert(
                0,
                unknown_blame_entry(
                    relative.clone(),
                    line_filter.map(|(lo, _)| lo),
                    line_filter.map(|(_, hi)| hi),
                    true,
                    "current file bytes on disk diverge from latest recorded provenance hash",
                ),
            );
        }

        if entries.is_empty() {
            entries.push(unknown_blame_entry(
                relative,
                line_filter.map(|(lo, _)| lo),
                line_filter.map(|(_, hi)| hi),
                false,
                "no host-recorded provenance covers this path and line range",
            ));
        }

        if let Some(limit) = query.limit {
            entries.truncate(limit.max(1));
        }
        entries
    }
}
enum DiskFileState {
    Present(String),
    Missing,
    Unverifiable,
}

fn hash_regular_file_if_present(workdir: &Path, relative: &str) -> DiskFileState {
    let absolute = workdir.join(relative);
    let metadata = match fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return DiskFileState::Missing;
        }
        Err(_) => return DiskFileState::Unverifiable,
    };
    if !metadata.is_file() || metadata.len() > MAX_HASH_FILE_BYTES {
        return DiskFileState::Unverifiable;
    }
    match fs::read(&absolute) {
        Ok(bytes) => DiskFileState::Present(sha256_hex(&bytes)),
        Err(_) => DiskFileState::Unverifiable,
    }
}

fn unknown_blame_entry(
    path: String,
    line_start: Option<u32>,
    line_end: Option<u32>,
    stale: bool,
    reason: &str,
) -> KianaBlameEntry {
    KianaBlameEntry {
        path,
        line_start,
        line_end,
        status: BlameStatus::Unknown,
        relation_source: ProvenanceRelationSource::Unknown,
        attribution_source: None,
        record: None,
        matched_hunks: Vec::new(),
        stale,
        reason: Some(reason.to_owned()),
    }
}

fn blame_for_record(
    record: &FileProvenanceRecord,
    lines: Option<(u32, u32)>,
    stale: bool,
) -> Option<KianaBlameEntry> {
    let matched_hunks: Vec<_> = record
        .hunks
        .iter()
        .filter(|h| lines.is_none_or(|(lo, hi)| h.overlaps_lines(lo, hi)))
        .cloned()
        .collect();
    if !record.hunks.is_empty() && matched_hunks.is_empty() {
        return None;
    }
    let lifecycle = matches!(
        record.kind,
        FileChangeKind::Create | FileChangeKind::Delete | FileChangeKind::Rename
    );
    let concurrent = record.source == AttributionSource::UnknownConcurrent;
    let mut reason = record.reason_summary.clone();
    let status = if concurrent {
        reason.get_or_insert_with(|| {
            "concurrent shared-workspace mutation, actor identity unknown".to_owned()
        });
        BlameStatus::Unknown
    } else if !matched_hunks.is_empty() || (lines.is_none() && lifecycle) {
        BlameStatus::Exact
    } else if lines.is_some() && !lifecycle {
        reason = Some(
            "file-level mutation recorded without line-level hunk proof for requested line range"
                .to_owned(),
        );
        BlameStatus::Unknown
    } else {
        if lines.is_some() {
            reason.get_or_insert_with(|| {
                "whole-file lifecycle change without line-level hunks".to_owned()
            });
        }
        BlameStatus::FileLevelOnly
    };
    Some(KianaBlameEntry {
        path: record.path.clone(),
        line_start: lines.map(|(lo, _)| lo),
        line_end: lines.map(|(_, hi)| hi),
        status,
        relation_source: if concurrent {
            ProvenanceRelationSource::Unknown
        } else {
            record.relation_source()
        },
        attribution_source: Some(record.source),
        record: Some(record.clone()),
        matched_hunks,
        stale,
        reason,
    })
}
