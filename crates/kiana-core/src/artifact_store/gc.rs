use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::storage_paths::{STORE_MARKER, base_lock, ensure_within, is_link, path_metadata};
use super::{ARTIFACT_EXTENSION, ArtifactError, ArtifactStore, io_error, validate_component};

/// Retention policy for the artifact session directories under one base directory.
#[derive(Clone, Debug)]
pub struct ArtifactGcPolicy {
    /// Evict directories whose newest artifact has reached this age.
    pub ttl: Option<Duration>,
    /// Target total bytes of managed files after evicting the oldest directories first.
    pub max_bytes: Option<u64>,
    /// Minimum age of a temporary file before it can be collected.
    pub temp_ttl: Duration,
    /// Sessions to keep, including active sessions and those with retained handles.
    pub protected_session_ids: Vec<String>,
}

impl Default for ArtifactGcPolicy {
    fn default() -> Self {
        Self {
            ttl: None,
            max_bytes: None,
            temp_ttl: Duration::from_hours(24),
            protected_session_ids: Vec::new(),
        }
    }
}

/// The managed directories and bytes affected by one garbage collection pass.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ArtifactGcReport {
    pub removed_directories: usize,
    pub removed_temporary_files: usize,
    pub bytes_removed: u64,
    pub bytes_retained: u64,
}

struct SessionDirectory {
    path: PathBuf,
    newest: SystemTime,
    bytes: u64,
    files: Vec<PathBuf>,
    protected: bool,
}

impl ArtifactStore {
    /// Apply retention to committed artifact directories and clean up stale `.tmp-*` files.
    ///
    /// The base may also hold session JSONL and other application data. The sweep takes the same
    /// filesystem lock as artifact writers. It visits direct session directories only and never
    /// follows symbolic links or removes unknown entries. Protected directories and those with
    /// recent temporary files or unknown entries can leave retained bytes above the target.
    pub fn garbage_collect(
        base_dir: impl AsRef<Path>,
        policy: &ArtifactGcPolicy,
    ) -> Result<ArtifactGcReport, ArtifactError> {
        let mut report = ArtifactGcReport::default();
        let Some((base, _guard)) = base_lock(base_dir.as_ref(), false)? else {
            return Ok(report);
        };
        let now = SystemTime::now();
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&base).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let path = entry.path();
            let Some(metadata) = path_metadata(&path)? else {
                continue;
            };
            if is_link(&metadata) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if metadata.is_dir() {
                let directory = ensure_within(&base, &path)?;
                if let Some(session) = inspect_session(&directory, name, policy, now, &mut report)?
                {
                    report.bytes_retained = report.bytes_retained.saturating_add(session.bytes);
                    sessions.push(session);
                }
            } else if metadata.is_file() && name.starts_with(".tmp-") {
                let path = ensure_within(&base, &path)?;
                if !remove_stale_temp(&path, &metadata, policy.temp_ttl, now, &mut report)? {
                    report.bytes_retained = report.bytes_retained.saturating_add(metadata.len());
                }
            }
        }
        sessions.sort_unstable_by(|left, right| {
            (left.newest, &left.path).cmp(&(right.newest, &right.path))
        });
        for session in sessions.into_iter().filter(|session| !session.protected) {
            let expired = policy
                .ttl
                .is_some_and(|ttl| older_than(now, session.newest, ttl));
            let over_budget = policy
                .max_bytes
                .is_some_and(|max| report.bytes_retained > max);
            if expired || over_budget {
                remove_session(&base, session, &mut report)?;
            }
        }
        Ok(report)
    }
}

fn inspect_session(
    path: &Path,
    id: &str,
    policy: &ArtifactGcPolicy,
    now: SystemTime,
    report: &mut ArtifactGcReport,
) -> Result<Option<SessionDirectory>, ArtifactError> {
    if validate_component(id, "session id").is_err() {
        return Ok(None);
    }
    let mut files = Vec::new();
    let mut temps = Vec::new();
    let mut recognized_store = false;
    let mut has_unknown_entries = false;
    let mut newest = None;
    let mut bytes = 0u64;
    for entry in fs::read_dir(path).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let file = entry.path();
        let Some(metadata) = path_metadata(&file)? else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .filter(|_| metadata.is_file() && !is_link(&metadata))
        else {
            has_unknown_entries = true;
            continue;
        };
        if name.starts_with(".tmp-") {
            recognized_store |= is_store_temp(name);
            temps.push((file, metadata));
        } else if name == STORE_MARKER {
            recognized_store = true;
            files.push(file);
        } else if let Some(artifact_id) = artifact_id(name) {
            recognized_store |= artifact_id.parse::<u64>().is_ok();
            let modified = metadata.modified().map_err(io_error)?;
            newest = Some(newest.map_or(modified, |last: SystemTime| last.max(modified)));
            bytes = bytes.saturating_add(metadata.len());
            files.push(file);
        } else {
            has_unknown_entries = true;
        }
    }
    // Existing stores predate the marker. Require a generated numeric artifact name or a
    // recognized write from an interrupted save before treating an unmarked directory as ours.
    if !recognized_store {
        return Ok(None);
    }
    let newest = match newest {
        Some(newest) => newest,
        None => fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .map_err(io_error)?,
    };
    let mut protected =
        has_unknown_entries || policy.protected_session_ids.iter().any(|name| name == id);
    for (file, metadata) in temps {
        let file = ensure_within(path, &file)?;
        if !remove_stale_temp(&file, &metadata, policy.temp_ttl, now, report)? {
            protected = true;
            bytes = bytes.saturating_add(metadata.len());
        }
    }
    Ok(Some(SessionDirectory {
        path: path.to_path_buf(),
        newest,
        bytes,
        files,
        protected,
    }))
}

fn artifact_id(name: &str) -> Option<&str> {
    let stem = name
        .strip_suffix(ARTIFACT_EXTENSION)
        .and_then(|stem| stem.strip_suffix('.'))?;
    // Legacy `<number>.log` plus `<id>.<sanitized tool>.log` emitted by ArtifactStore.
    match stem.rsplit_once('.') {
        Some((id, tool))
            if validate_component(id, "artifact id").is_ok()
                && !tool.is_empty()
                && tool.len() <= 64
                && tool
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) =>
        {
            Some(id)
        }
        None if stem.parse::<u64>().is_ok() => Some(stem),
        _ => None,
    }
}

fn is_store_temp(name: &str) -> bool {
    name.strip_prefix(".tmp-")
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(pid, nonce)| {
            pid.parse::<u32>().is_ok()
                && (nonce.parse::<u128>().is_ok() || uuid::Uuid::parse_str(nonce).is_ok())
        })
}

fn older_than(now: SystemTime, modified: SystemTime, age: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|elapsed| elapsed >= age)
}

fn remove_stale_temp(
    path: &Path,
    metadata: &Metadata,
    ttl: Duration,
    now: SystemTime,
    report: &mut ArtifactGcReport,
) -> Result<bool, ArtifactError> {
    if !older_than(now, metadata.modified().map_err(io_error)?, ttl) {
        return Ok(false);
    }
    if remove_file_if_present(path)? {
        report.removed_temporary_files += 1;
        report.bytes_removed = report.bytes_removed.saturating_add(metadata.len());
    }
    Ok(true)
}

fn remove_session(
    base: &Path,
    session: SessionDirectory,
    report: &mut ArtifactGcReport,
) -> Result<(), ArtifactError> {
    let path = ensure_within(base, &session.path)?;
    for file in session.files {
        let file = ensure_within(&path, &file)?;
        remove_file_if_present(&file)?;
    }
    match fs::remove_dir(&path) {
        Ok(()) => report.removed_directories += 1,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    report.bytes_retained = report.bytes_retained.saturating_sub(session.bytes);
    report.bytes_removed = report.bytes_removed.saturating_add(session.bytes);
    Ok(())
}

fn remove_file_if_present(path: &Path) -> Result<bool, ArtifactError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}
