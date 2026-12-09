use std::collections::BTreeMap;
use std::fs;

use crate::entry::MemoryStatus;
use crate::error::MemoryResult;
use crate::extract::{DAY_MS, FileExtractionStore, check_daily_budget};
use crate::index::parse_index;
use crate::redact::redact;
use crate::service::MemoryService;
use crate::store::{MemoryStore, ScanError};

/// Physical index limits and any stale or dangling published references.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DoctorIndex {
    pub present: bool,
    pub bytes: u64,
    pub lines: usize,
    pub max_bytes: usize,
    pub max_lines: usize,
    pub truncated: bool,
    pub inactive_ids: Vec<String>,
    pub dangling_ids: Vec<String>,
}

/// Extraction budget, backoff and active-lease summary without local session IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DoctorExtraction {
    pub enabled: bool,
    pub runs_today: u32,
    pub bytes_today: u64,
    pub max_runs_per_day: u32,
    pub max_bytes_per_day: u64,
    pub daily_limit_exhausted: bool,
    pub consecutive_failures_today: u32,
    pub backed_off: bool,
    pub active_lease_until_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// Read-only health report for the current store and its bound worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryDoctorReport {
    pub used_bytes: u64,
    pub max_bytes: u64,
    pub statuses: BTreeMap<String, MemoryStatus>,
    pub issues: Vec<ScanError>,
    pub index: DoctorIndex,
    pub extraction: DoctorExtraction,
}

impl MemoryService {
    /// Report budget, damaged files, expired entries, anchor drift and extraction health.
    pub fn doctor(&self, now_ms: u64) -> MemoryResult<MemoryDoctorReport> {
        self.ensure_enabled()?;
        let store = self.store();
        let (entries, issues) = store.inspect_entries()?;
        let mut report = MemoryDoctorReport {
            used_bytes: entries
                .iter()
                .map(|entry| entry.to_file_bytes().len() as u64)
                .sum(),
            max_bytes: store.config().limits.max_total_bytes,
            statuses: entries
                .iter()
                .map(|entry| (entry.id.clone(), store.entry_status_at(entry, now_ms, None)))
                .collect(),
            issues,
            ..MemoryDoctorReport::default()
        };
        let manifest = store.scan_manifest()?;
        for error in manifest.errors {
            if !report
                .issues
                .iter()
                .any(|existing| existing.path == error.path)
            {
                report.issues.push(error);
            }
        }
        report.index = inspect_index(store, &report.statuses, &mut report.issues);
        report.extraction = inspect_extraction(store, now_ms, &mut report.issues);
        for issue in &mut report.issues {
            issue.message = redact(&issue.message);
        }
        Ok(report)
    }
}

pub(super) fn inspect_index(
    store: &MemoryStore,
    statuses: &BTreeMap<String, MemoryStatus>,
    issues: &mut Vec<ScanError>,
) -> DoctorIndex {
    let path = &store.paths().index_path;
    let limits = &store.config().limits;
    let mut index = DoctorIndex {
        max_bytes: limits.max_index_bytes,
        max_lines: limits.max_index_lines,
        ..DoctorIndex::default()
    };
    let result = (|| -> Result<(), String> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        index.present = true;
        index.bytes = metadata.len();
        if !metadata.is_file() {
            return Err("index is not a regular file".into());
        }
        if index.bytes > limits.max_index_bytes as u64 {
            return Err("index exceeds its byte limit".into());
        }
        let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
        index.lines = text.lines().count();
        if index.lines > limits.max_index_lines {
            return Err("index exceeds its line limit".into());
        }
        let parsed = parse_index(&text).map_err(|error| error.to_string())?;
        index.truncated = !parsed.warnings.is_empty();
        for entry in parsed.entries {
            match statuses.get(&entry.id) {
                Some(MemoryStatus::Fresh) => {}
                Some(_) => index.inactive_ids.push(entry.id),
                None => index.dangling_ids.push(entry.id),
            }
        }
        Ok(())
    })();
    if let Err(message) = result {
        issues.push(ScanError {
            path: path.clone(),
            message,
        });
    }
    index
}

fn inspect_extraction(
    store: &MemoryStore,
    now_ms: u64,
    issues: &mut Vec<ScanError>,
) -> DoctorExtraction {
    let config = store.config();
    let path = &store.paths().extraction_state_path;
    let mut summary = DoctorExtraction {
        enabled: config.auto_extraction_enabled(),
        max_runs_per_day: config.extraction.max_runs_per_day,
        max_bytes_per_day: config.extraction.max_bytes_per_day,
        ..DoctorExtraction::default()
    };
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return summary,
        other => {
            let message = match other {
                Ok(_) => "extraction state is not a regular file".into(),
                Err(error) => error.to_string(),
            };
            issues.push(ScanError {
                path: path.clone(),
                message,
            });
            return summary;
        }
    }
    match FileExtractionStore::for_scope(store.paths(), config.lock_timeout).inspect() {
        Ok(state) => {
            summary.daily_limit_exhausted =
                check_daily_budget(&state, &config.extraction, now_ms).is_err();
            summary.active_lease_until_ms = state
                .lease
                .filter(|lease| lease.expires_at_ms > now_ms)
                .map(|lease| lease.expires_at_ms);
            if state.daily.day == now_ms / DAY_MS {
                summary.runs_today = state.daily.runs;
                summary.bytes_today = state.daily.bytes;
                summary.consecutive_failures_today = state.consecutive_failures;
                summary.backed_off =
                    state.consecutive_failures >= config.extraction.max_consecutive_failures;
            }
            summary.last_error = state.last_error.map(|error| redact(&error));
        }
        Err(error) => issues.push(ScanError {
            path: path.clone(),
            message: error.to_string(),
        }),
    }
    summary
}
