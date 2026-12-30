//! WP14-S7 会话留存。只读扫描生成计划，清理时检查写入租约，可移入 `.trash` 后清除。

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_core::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::session_manager::{FileEntry, SessionEntry, js_trim, parse_session_entries};
use crate::session_retention::SessionRetentionSettings;
use crate::session_writer_lease::{
    SessionFileLock, coordination_path_for, lease_key, lock_path_for,
};

pub(crate) const DAY_MS: i64 = 86_400_000;
const MANIFEST: &str = "manifest.json";

// The JSON parser is iterative, but its typed session conversions clone nested
// values recursively. Bound that recursion for session files read from disk.
pub(crate) fn session_json_depth_supported(content: &str) -> bool {
    let mut depth = 0_u16;
    let mut quoted = false;
    let mut escaped = false;
    for byte in content.bytes() {
        if byte == b'\n' {
            depth = 0;
            quoted = false;
            escaped = false;
        } else if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > 512 {
                        return false;
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    true
}
/// Session discovery, planning, or retention errors.
#[derive(Debug, thiserror::Error)]
pub enum MaintenanceError {
    #[error("session maintenance is busy: {0}")]
    Busy(PathBuf),
    #[error("unsafe session maintenance path: {0}")]
    UnsafePath(PathBuf),
    #[error("session maintenance cancelled")]
    Cancelled,
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: {source}")]
    Manifest {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("retention failed ({apply}); rollback failed ({rollback})")]
    Rollback {
        apply: Box<MaintenanceError>,
        rollback: Box<MaintenanceError>,
    },
}
/// Session file selected as a possible target of retention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionCandidate {
    /// Path relative to the sessions directory, including the project directory when present.
    pub path: PathBuf,
    pub session_id: String,
    stamp: FileStamp,
}
/// Session retention actions calculated from policy and observed file metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionPlan {
    pub disabled: bool,
    pub candidates: Vec<RetentionCandidate>,
}
/// Retention outcome with planned, removed, and skipped counts, and the trash directory if used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionSummary {
    pub planned: usize,
    pub removed: usize,
    pub skipped_busy: usize,
    pub skipped_changed: usize,
    pub cancelled: bool,
    pub trash_run_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl FileStamp {
    fn read(metadata: &Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            modified: metadata.modified()?,
            size: metadata.len(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        })
    }

    fn archive_key(&self) -> String {
        let (sign, elapsed) = match self.modified.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => ('+', elapsed),
            Err(error) => ('-', error.duration()),
        };
        let key = format!(
            "{sign}{}.{:09}:{}",
            elapsed.as_secs(),
            elapsed.subsec_nanos(),
            self.size
        );
        #[cfg(unix)]
        let key = format!("{key}:{}:{}", self.identity.0, self.identity.1);
        key
    }
}

#[derive(Serialize, Deserialize)]
struct TrashManifest {
    files: Vec<TrashFile>,
}

#[derive(Serialize, Deserialize)]
struct TrashFile {
    path: PathBuf,
    // A prepared manifest can outlive an interrupted move or a collision.
    // Restore only the original file recorded before the move.
    stamp: String,
}

fn at<T>(path: &Path, result: io::Result<T>) -> Result<T, MaintenanceError> {
    result.map_err(|source| MaintenanceError::Io {
        path: path.to_owned(),
        source,
    })
}

pub(crate) fn system_time_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
        Err(error) => -i64::try_from(error.duration().as_millis()).unwrap_or(i64::MAX),
    }
}
/// Enumerate the flat and one-level project layouts used by SessionManager.
/// Hidden maintenance directories and links are excluded.
pub(crate) fn session_files(
    root: &Path,
    cancel: &impl Fn() -> bool,
) -> Result<Vec<PathBuf>, MaintenanceError> {
    if !is_directory(root)? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    let mut dirs = vec![PathBuf::new()];
    while let Some(relative_dir) = dirs.pop() {
        let dir = root.join(&relative_dir);
        if !is_directory(&dir)? {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => at(&dir, result)?,
        };
        for entry in entries {
            if cancel() {
                return Err(MaintenanceError::Cancelled);
            }
            let entry = at(&dir, entry)?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = at(&entry.path(), entry.file_type())?;
            let relative = relative_dir.join(name);
            if kind.is_file() && relative.extension() == Some(OsStr::new("jsonl")) {
                files.push(relative);
            } else if kind.is_dir() && relative_dir.as_os_str().is_empty() {
                dirs.push(relative);
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}
/// Computes session retention actions for the supplied policy and time.
pub fn plan_session_retention(
    sessions_dir: impl AsRef<Path>,
    settings: &SessionRetentionSettings,
    now_ms: i64,
    active_session_ids: &HashSet<String>,
) -> Result<RetentionPlan, MaintenanceError> {
    plan_session_retention_with_cancel(sessions_dir, settings, now_ms, active_session_ids, || false)
}
/// Computes a retention plan while checking for cancellation.
pub fn plan_session_retention_with_cancel(
    sessions_dir: impl AsRef<Path>,
    settings: &SessionRetentionSettings,
    now_ms: i64,
    active_session_ids: &HashSet<String>,
    cancel: impl Fn() -> bool,
) -> Result<RetentionPlan, MaintenanceError> {
    let mut plan = RetentionPlan {
        disabled: settings.cleanup_period_days == 0,
        ..RetentionPlan::default()
    };
    if plan.disabled {
        return Ok(plan);
    }
    if cancel() {
        return Err(MaintenanceError::Cancelled);
    }
    let root = sessions_dir.as_ref();
    let mut projects = BTreeMap::<_, Vec<(RetentionCandidate, bool)>>::new();
    for relative in session_files(root, &cancel)? {
        if cancel() {
            return Err(MaintenanceError::Cancelled);
        }
        let path = root.join(&relative);
        let Some(metadata) = regular_session_file(root, &relative)? else {
            continue;
        };
        let stamp = at(&path, FileStamp::read(&metadata))?;
        let entries = match fs::read_to_string(&path) {
            Ok(content) if session_json_depth_supported(&content) => {
                parse_session_entries(&content)
            }
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => continue,
            Err(error) => return at(&path, Err(error)),
        };
        let Some(header) = entries.first().and_then(FileEntry::as_header) else {
            continue;
        };
        let keep = active_session_ids.contains(&header.id)
            || settings.keep_named.contains(&header.id)
            || has_protected_name(&entries, &settings.keep_named);
        let project = match header.cwd.as_deref().filter(|cwd| !cwd.is_empty()) {
            Some(cwd) => (true, PathBuf::from(cwd)),
            None => (
                false,
                relative
                    .parent()
                    .unwrap_or_else(|| Path::new(""))
                    .to_owned(),
            ),
        };
        projects.entry(project).or_default().push((
            RetentionCandidate {
                path: relative,
                session_id: header.id.clone(),
                stamp,
            },
            keep,
        ));
    }

    let cutoff = now_ms.saturating_sub(i64::from(settings.cleanup_period_days) * DAY_MS);
    for sessions in projects.values_mut() {
        sessions.sort_by(|(a, _), (b, _)| {
            b.stamp
                .modified
                .cmp(&a.stamp.modified)
                .then_with(|| a.path.cmp(&b.path))
        });
        for (index, (candidate, keep)) in sessions.drain(..).enumerate() {
            if !keep
                && (index >= settings.max_sessions_per_project as usize
                    || system_time_ms(candidate.stamp.modified) < cutoff)
            {
                plan.candidates.push(candidate);
            }
        }
    }
    plan.candidates.sort_by(|a, b| {
        a.stamp
            .modified
            .cmp(&b.stamp.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(plan)
}

fn has_protected_name(entries: &[FileEntry], keep_named: &[String]) -> bool {
    if keep_named.is_empty() {
        return false;
    }
    let mut seen_title = false;
    let mut seen_labels = HashSet::new();
    for entry in entries.iter().rev().filter_map(FileEntry::as_entry) {
        let name = match entry {
            SessionEntry::SessionInfo(info) if !seen_title => {
                seen_title = true;
                info.name.as_deref().map(js_trim)
            }
            SessionEntry::Unknown(info) if entry.kind() == "session_info" && !seen_title => {
                seen_title = true;
                info.get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(js_trim)
            }
            SessionEntry::Label(label) if seen_labels.insert(&label.target_id) => {
                label.label.as_deref()
            }
            _ => None,
        };
        if name.is_some_and(|name| {
            !name.is_empty() && keep_named.iter().any(|prefix| name.starts_with(prefix))
        }) {
            return true;
        }
    }
    false
}

/// Applies the planned retention actions to eligible session files.
pub fn apply_session_retention(
    sessions_dir: impl AsRef<Path>,
    plan: &RetentionPlan,
    settings: &SessionRetentionSettings,
) -> Result<RetentionSummary, MaintenanceError> {
    apply_session_retention_with_cancel(sessions_dir, plan, settings, || false)
}

/// Cancellation stops before the next move. A cancelled run retains all moves
/// it completed and can be restored using its manifest.
pub fn apply_session_retention_with_cancel(
    sessions_dir: impl AsRef<Path>,
    plan: &RetentionPlan,
    settings: &SessionRetentionSettings,
    cancel: impl Fn() -> bool,
) -> Result<RetentionSummary, MaintenanceError> {
    let mut summary = RetentionSummary {
        planned: plan.candidates.len(),
        ..RetentionSummary::default()
    };
    if settings.dry_run || plan.disabled || settings.cleanup_period_days == 0 {
        return Ok(summary);
    }
    if cancel() {
        summary.cancelled = true;
        return Ok(summary);
    }
    let root = sessions_dir.as_ref();
    if !is_directory(root)? {
        return Ok(summary);
    }
    let _lock = maintenance_lock(root)?;
    let mut eligible = Vec::new();
    for candidate in &plan.candidates {
        if cancel() {
            summary.cancelled = true;
            return Ok(summary);
        }
        if regular_session_file(root, &candidate.path)?.is_none() {
            summary.skipped_changed += 1;
            continue;
        }
        let path = root.join(&candidate.path);
        let Some(lease) = exclusive_writer_lock(root, &candidate.path)? else {
            summary.skipped_busy += 1;
            continue;
        };
        let metadata = regular_session_file(root, &candidate.path)?;
        if let Some(metadata) = metadata
            && at(&path, FileStamp::read(&metadata))? == candidate.stamp
        {
            eligible.push((candidate, lease));
        } else {
            summary.skipped_changed += 1;
        }
    }
    if eligible.is_empty() {
        return Ok(summary);
    }
    if cancel() {
        summary.cancelled = true;
        return Ok(summary);
    }
    let trash = settings
        .trash_first
        .then(|| {
            prepare_trash(
                root,
                eligible
                    .iter()
                    .map(|(candidate, _)| TrashFile {
                        path: candidate.path.clone(),
                        stamp: candidate.stamp.archive_key(),
                    })
                    .collect(),
            )
        })
        .transpose()?;
    let mut moved = Vec::new();
    for (candidate, _lease) in &eligible {
        if cancel() {
            summary.cancelled = true;
            break;
        }
        let relative = &candidate.path;
        let source = root.join(relative);
        let result = (|| {
            let metadata = regular_session_file(root, relative)?;
            if let Some(metadata) = metadata
                && at(&source, FileStamp::read(&metadata))? == candidate.stamp
            {
                match &trash {
                    Some(run) => move_to_trash(root, run, relative, &source)?,
                    None => at(&source, fs::remove_file(&source))?,
                }
                return Ok(true);
            }
            Ok(false)
        })();
        if let Err(apply) = result {
            if let Some(run) = &trash {
                let mut rollback_error = None;
                for relative in moved.into_iter().rev() {
                    if let Err(error) = move_back(root, run, relative) {
                        rollback_error.get_or_insert(error);
                    }
                }
                if let Some(rollback) = rollback_error {
                    return Err(MaintenanceError::Rollback {
                        apply: Box::new(apply),
                        rollback: Box::new(rollback),
                    });
                }
            }
            return Err(apply);
        } else if matches!(result, Ok(false)) {
            summary.skipped_changed += 1;
            continue;
        }
        moved.push(relative.as_path());
        summary.removed += 1;
    }
    summary.trash_run_dir = trash;
    Ok(summary)
}

/// Restore files listed in a trash run's manifest, including interrupted runs.
/// Existing session files are kept intact. Repeating a completed restore is safe.
pub fn restore_session_retention(
    sessions_dir: impl AsRef<Path>,
    run_id: &str,
) -> Result<usize, MaintenanceError> {
    let root = sessions_dir.as_ref();
    let trash = root.join(".trash");
    if Uuid::parse_str(run_id).is_err() {
        return Err(MaintenanceError::UnsafePath(trash.join(run_id)));
    }
    let run = trash.join(run_id);
    if !is_directory(root)? || !is_directory(&trash)? || !is_directory(&run)? {
        return Ok(0);
    }
    let _lock = maintenance_lock(root)?;
    check_trash_run(root, &run)?;
    let path = run.join(MANIFEST);
    check_regular_or_missing(&path)?;
    let bytes = at(&path, fs::read(&path))?;
    let manifest: TrashManifest =
        serde_json::from_slice(&bytes).map_err(|source| MaintenanceError::Manifest {
            path: path.clone(),
            source,
        })?;
    let mut restored = 0;
    for TrashFile {
        path: relative,
        stamp,
    } in manifest.files
    {
        check_trash_run(root, &run)?;
        let Some(metadata) = regular_session_file(&run, &relative)? else {
            continue;
        };
        let archived = run.join(&relative);
        if at(&archived, FileStamp::read(&metadata))?.archive_key() != stamp {
            return Err(MaintenanceError::UnsafePath(archived));
        }
        checked_session_parent(root, &relative)?;
        let source = root.join(&relative);
        ensure_absent(&source)?;
        let _lease = exclusive_writer_lock(root, &relative)?
            .ok_or_else(|| MaintenanceError::Busy(source.clone()))?;
        move_back(root, &run, &relative)?;
        restored += 1;
    }
    Ok(restored)
}

fn maintenance_lock(root: &Path) -> Result<FileLock, MaintenanceError> {
    let path = root.join(".maintenance.lock");
    try_lock(&path)?.ok_or(MaintenanceError::Busy(path))
}

fn try_lock(path: &Path) -> Result<Option<FileLock>, MaintenanceError> {
    check_regular_or_missing(path)?;
    at(path, FileLock::try_acquire_exclusive(path))
}

fn exclusive_writer_lock(
    root: &Path,
    relative: &Path,
) -> Result<Option<SessionFileLock>, MaintenanceError> {
    let path = root.join(relative);
    let expected = at(root, fs::canonicalize(root))?.join(relative);
    let key = lease_key(&expected);
    if key != expected {
        return Err(MaintenanceError::UnsafePath(path));
    }
    check_regular_or_missing(&coordination_path_for(&key))?;
    let lock_path = lock_path_for(&key);
    check_regular_or_missing(&lock_path)?;
    at(&lock_path, SessionFileLock::try_acquire(&key))
}

fn prepare_trash(root: &Path, files: Vec<TrashFile>) -> Result<PathBuf, MaintenanceError> {
    let trash = root.join(".trash");
    if !is_directory(&trash)? {
        create_private_dir(&trash)?;
    }
    let run = trash.join(Uuid::new_v4().to_string());
    create_private_dir(&run)?;
    let manifest_path = run.join(MANIFEST);
    let result = (|| {
        let value = serde_json::to_value(TrashManifest { files }).map_err(|source| {
            MaintenanceError::Manifest {
                path: manifest_path.clone(),
                source,
            }
        })?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = at(&manifest_path, options.open(&manifest_path))?;
        let bytes = kiana_json::js_object::stringify(&value);
        at(&manifest_path, file.write_all(bytes.as_bytes()))?;
        at(&manifest_path, file.sync_all())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&manifest_path);
        let _ = fs::remove_dir(&run);
    }
    result.map(|()| run)
}

fn move_to_trash(
    root: &Path,
    run: &Path,
    relative: &Path,
    source: &Path,
) -> Result<(), MaintenanceError> {
    check_trash_run(root, run)?;
    let destination = run.join(relative);
    let parent = checked_session_parent(run, relative)?;
    if parent != run && !is_directory(&parent)? {
        create_private_dir(&parent)?;
    }
    ensure_absent(&destination)?;
    at(&destination, fs::rename(source, &destination))
}

fn move_back(root: &Path, run: &Path, relative: &Path) -> Result<(), MaintenanceError> {
    check_trash_run(root, run)?;
    checked_session_parent(root, relative)?;
    let source = root.join(relative);
    ensure_absent(&source)?;
    let destination = run.join(relative);
    if regular_session_file(run, relative)?.is_none() {
        return Err(MaintenanceError::UnsafePath(destination));
    }
    at(&source, fs::rename(&destination, &source))
}

fn check_trash_run(root: &Path, run: &Path) -> Result<(), MaintenanceError> {
    for dir in [root, &root.join(".trash"), run] {
        if !is_directory(dir)? {
            return at(dir, Err(io::Error::from(io::ErrorKind::NotFound)));
        }
    }
    Ok(())
}

fn create_private_dir(path: &Path) -> Result<(), MaintenanceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        at(path, DirBuilder::new().mode(0o700).create(path))
    }
    #[cfg(not(unix))]
    at(path, DirBuilder::new().create(path))
}

fn checked_session_parent(root: &Path, relative: &Path) -> Result<PathBuf, MaintenanceError> {
    let mut parts = relative.components();
    let first = parts.next();
    let second = parts.next();
    let path = root.join(relative);
    if relative.extension() != Some(OsStr::new("jsonl"))
        || !matches!(first, Some(Component::Normal(name)) if !name.to_string_lossy().starts_with('.'))
        || !matches!(second, None | Some(Component::Normal(_)))
        || parts.next().is_some()
    {
        return Err(MaintenanceError::UnsafePath(path));
    }
    is_directory(root)?;
    if let (Some(Component::Normal(first)), Some(_)) = (first, second) {
        let parent = root.join(first);
        is_directory(&parent)?;
        Ok(parent)
    } else {
        Ok(root.to_owned())
    }
}

pub(crate) fn regular_session_file(
    root: &Path,
    relative: &Path,
) -> Result<Option<Metadata>, MaintenanceError> {
    checked_session_parent(root, relative)?;
    check_regular_or_missing(&root.join(relative))
}

pub(crate) fn check_regular_or_missing(path: &Path) -> Result<Option<Metadata>, MaintenanceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata)),
        Ok(_) => Err(MaintenanceError::UnsafePath(path.to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => at(path, Err(error)),
    }
}

fn is_directory(path: &Path) -> Result<bool, MaintenanceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(MaintenanceError::UnsafePath(path.to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => at(path, Err(error)),
    }
}

fn ensure_absent(path: &Path) -> Result<(), MaintenanceError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => at(path, Err(error)),
        Ok(_) => at(path, Err(io::Error::from(io::ErrorKind::AlreadyExists))),
    }
}
