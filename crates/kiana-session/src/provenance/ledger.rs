//! Persistent append-only JSONL file provenance ledger with atomic compaction,
//! bounded retention, and strict Ephemeral zero-disk compliance.

use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};

use uuid::Uuid;

use crate::subagent::result::sha256_hex;

use super::model::{
    AttributionSource, BlameStatus, FileChangeKind, FileProvenanceRecord, KianaBlameEntry,
    KianaBlameQuery, ProvenanceError, ProvenanceOptions, ProvenanceRelationSource, now_millis,
};

mod blame;

const MAX_HASH_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Returns `true` when the process-wide `KIANA_EPHEMERAL` policy is active.
pub fn is_ephemeral_env() -> bool {
    std::env::var("KIANA_EPHEMERAL").ok().is_some_and(|value| {
        let trimmed = value.trim();
        trimmed == "1"
            || trimmed.eq_ignore_ascii_case("true")
            || trimmed.eq_ignore_ascii_case("yes")
    })
}

/// Resolves the default continuity-backed JSONL storage path for `workdir`.
pub fn default_continuity_provenance_path(workdir: &Path) -> PathBuf {
    let state_dir = std::env::var_os("KIANA_CONTINUITY_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| kiana_core::config::get_agent_dir().join("continuity"));
    FileProvenanceLedger::default_storage_path(&state_dir, workdir)
}

/// Normalizes `path` into a workspace-relative POSIX (`/`-separated) path.
///
/// Rejects NUL bytes, parent traversal (`..`), `.git` metadata components, and
/// absolute paths outside `workdir`.
pub fn normalize_workspace_relative(
    workdir: &Path,
    path: &Path,
) -> Result<String, ProvenanceError> {
    if path.to_string_lossy().contains('\0') {
        return Err(ProvenanceError::OutsideWorkdir {
            path: path.to_string_lossy().into_owned(),
            workdir: workdir.to_string_lossy().into_owned(),
        });
    }
    let relative: PathBuf = if path.is_absolute() {
        let workdir_canonical = workdir
            .canonicalize()
            .unwrap_or_else(|_| workdir.to_path_buf());
        let path_canonical = path
            .canonicalize()
            .ok()
            .or_else(|| {
                path.parent()
                    .and_then(|parent| parent.canonicalize().ok())
                    .map(|parent| match path.file_name() {
                        Some(name) => parent.join(name),
                        None => parent,
                    })
            })
            .unwrap_or_else(|| path.to_path_buf());
        path_canonical
            .strip_prefix(&workdir_canonical)
            .or_else(|_| path.strip_prefix(workdir))
            .map(Path::to_path_buf)
            .map_err(|_| ProvenanceError::OutsideWorkdir {
                path: path.to_string_lossy().into_owned(),
                workdir: workdir.to_string_lossy().into_owned(),
            })?
    } else {
        path.to_path_buf()
    };

    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                let text = part.to_string_lossy();
                if text.eq_ignore_ascii_case(".git") {
                    return Err(ProvenanceError::OutsideWorkdir {
                        path: path.to_string_lossy().into_owned(),
                        workdir: workdir.to_string_lossy().into_owned(),
                    });
                }
                parts.push(text.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ProvenanceError::OutsideWorkdir {
                    path: path.to_string_lossy().into_owned(),
                    workdir: workdir.to_string_lossy().into_owned(),
                });
            }
        }
    }
    if parts.is_empty() {
        return Err(ProvenanceError::OutsideWorkdir {
            path: path.to_string_lossy().into_owned(),
            workdir: workdir.to_string_lossy().into_owned(),
        });
    }
    Ok(parts.join("/"))
}

/// Persistent append-only engineering provenance ledger for a workspace.
///
/// - Serializes every persisted record as canonical JSONL via `kiana_json::js_object::stringify`.
/// - Guarantees **zero disk I/O** when constructed in memory, with `persisted == false`,
///   or while `KIANA_EPHEMERAL` is active.
/// - Survives process restart via append-only JSONL replay with crash-resilient line loading.
#[derive(Debug)]
pub struct FileProvenanceLedger {
    workdir: PathBuf,
    storage_path: Option<PathBuf>,
    options: ProvenanceOptions,
    records: Vec<FileProvenanceRecord>,
    workspace_revision: u64,
}

impl FileProvenanceLedger {
    /// Deterministic storage path `<base_dir>/provenance/<workdir_hash_16>/file-provenance.jsonl`.
    pub fn default_storage_path(base_dir: &Path, workdir: &Path) -> PathBuf {
        let canonical = workdir
            .canonicalize()
            .unwrap_or_else(|_| workdir.to_path_buf());
        let key = &sha256_hex(canonical.to_string_lossy().as_bytes())[..16];
        base_dir
            .join("provenance")
            .join(key)
            .join("file-provenance.jsonl")
    }

    /// Creates a strictly in-memory ledger (zero disk writes).
    pub fn in_memory(workdir: impl AsRef<Path>) -> Self {
        Self::in_memory_with_options(workdir, ProvenanceOptions::default())
    }

    /// Creates a strictly in-memory ledger with custom retention options (zero disk writes).
    pub fn in_memory_with_options(workdir: impl AsRef<Path>, options: ProvenanceOptions) -> Self {
        let workdir = canonical_or_owned(workdir.as_ref());
        Self {
            workdir,
            storage_path: None,
            options,
            records: Vec::new(),
            workspace_revision: 0,
        }
    }

    /// Opens a provenance ledger backed by `storage_path` when `persisted && !is_ephemeral_env()`.
    ///
    /// When `!persisted || is_ephemeral_env()`, returns a strictly in-memory ledger without
    /// touching the filesystem (no reads, no directory creation, no files written).
    pub fn open(
        workdir: impl AsRef<Path>,
        storage_path: impl Into<PathBuf>,
        persisted: bool,
        options: ProvenanceOptions,
    ) -> Self {
        if !persisted || is_ephemeral_env() {
            return Self::in_memory_with_options(workdir, options);
        }
        let workdir = canonical_or_owned(workdir.as_ref());
        let storage_path = storage_path.into();
        let mut ledger = Self {
            workdir,
            storage_path: Some(storage_path.clone()),
            options,
            records: Vec::new(),
            workspace_revision: 0,
        };
        ledger.load_from_disk(&storage_path);
        ledger
    }

    /// Loads records from `storage_path` for read-only inspection without creating or modifying files.
    pub fn load_read_only(
        workdir: impl AsRef<Path>,
        storage_path: impl AsRef<Path>,
        options: ProvenanceOptions,
    ) -> Self {
        let mut ledger = Self::in_memory_with_options(workdir, options);
        if !is_ephemeral_env() && storage_path.as_ref().is_file() {
            ledger.load_from_disk(storage_path.as_ref());
        }
        ledger
    }

    fn load_from_disk(&mut self, path: &Path) {
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        self.replay(&bytes);
    }

    fn replay(&mut self, bytes: &[u8]) {
        for raw_line in bytes.split(|byte| *byte == b'\n') {
            if raw_line.is_empty() {
                continue;
            }
            let Ok(text) = std::str::from_utf8(raw_line) else {
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(mut record) = serde_json::from_str::<FileProvenanceRecord>(trimmed) else {
                // Crash-resilient: skip torn/corrupt lines rather than failing startup.
                continue;
            };
            record.enforce_honesty_invariants();
            if record.kind.is_mutation() {
                self.workspace_revision = self.workspace_revision.saturating_add(1);
            }
            self.records.push(record);
        }
        self.prune(now_millis());
    }

    /// Change storage domains without importing data recorded in another domain.
    pub fn attach_storage(&mut self, storage_path: PathBuf, persisted: bool) {
        let target = (persisted && !is_ephemeral_env()).then_some(storage_path);
        if target == self.storage_path {
            return;
        }
        self.records.clear();
        self.workspace_revision = 0;
        if let Some(path) = &target {
            self.load_from_disk(path);
        }
        self.storage_path = target;
    }

    /// Workspace root associated with this ledger.
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// Persisted JSONL file path (`None` when in-memory / ephemeral).
    pub fn storage_path(&self) -> Option<&Path> {
        self.storage_path.as_deref()
    }

    /// Returns `true` when this ledger persists to disk.
    pub fn is_persisted(&self) -> bool {
        self.storage_path.is_some() && !is_ephemeral_env()
    }

    /// Monotonic count of recorded workspace mutations.
    pub fn workspace_revision(&self) -> u64 {
        self.workspace_revision
    }

    /// All retained provenance records in append order.
    pub fn records(&self) -> &[FileProvenanceRecord] {
        &self.records
    }

    /// Number of retained records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when no provenance records exist.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Returns all records targeting `path` in append order.
    pub fn records_for_path(&self, path: &str) -> Vec<&FileProvenanceRecord> {
        let Ok(relative) = normalize_workspace_relative(&self.workdir, Path::new(path)) else {
            return Vec::new();
        };
        self.records
            .iter()
            .filter(|record| {
                record.path == relative || record.old_path.as_deref() == Some(relative.as_str())
            })
            .collect()
    }

    /// Returns the newest record (read or mutation) for `path`.
    pub fn latest_for_path(&self, path: &str) -> Option<&FileProvenanceRecord> {
        let relative = normalize_workspace_relative(&self.workdir, Path::new(path)).ok()?;
        self.records
            .iter()
            .rev()
            .find(|record| record.path == relative)
    }

    /// Returns the newest mutating record (`Create | Modify | Delete | Rename`) for `path`.
    pub fn latest_mutation_for_path(&self, path: &str) -> Option<&FileProvenanceRecord> {
        let relative = normalize_workspace_relative(&self.workdir, Path::new(path)).ok()?;
        self.records
            .iter()
            .rev()
            .find(|record| record.path == relative && record.kind.is_mutation())
    }

    /// Appends a single provenance record and persists it via canonical `kiana-json` JSONL.
    pub fn append(
        &mut self,
        mut record: FileProvenanceRecord,
    ) -> Result<FileProvenanceRecord, ProvenanceError> {
        record.path = normalize_workspace_relative(&self.workdir, Path::new(&record.path))?;
        if let Some(old) = record.old_path.take() {
            record.old_path = Some(normalize_workspace_relative(
                &self.workdir,
                Path::new(&old),
            )?);
        }
        if record.event_id.is_empty() {
            record.event_id = format!("prov_{}", Uuid::new_v4().simple());
        }
        if record.timestamp_ms == 0 {
            record.timestamp_ms = now_millis();
        }
        record.enforce_honesty_invariants();
        let now = now_millis();
        if self.is_persisted()
            && let Some(path) = self.storage_path.clone()
        {
            let _lease = writer_lease(&path)?;
            if (self.options.max_records > 0 && self.records.len() >= self.options.max_records)
                || self.has_expired_records(now)
                || self.storage_exceeds_byte_limit()
            {
                self.compact_locked(&path, Some(&record))?;
                return Ok(record);
            }
            append_record_line(&path, &record)?;
        }
        if record.kind.is_mutation() {
            self.workspace_revision = self.workspace_revision.saturating_add(1);
        }
        self.records.push(record.clone());
        if (self.options.max_records > 0 && self.records.len() > self.options.max_records)
            || self.has_expired_records(now)
        {
            self.prune(now);
        }
        Ok(record)
    }

    /// Appends a batch of provenance records.
    pub fn append_batch(
        &mut self,
        records: Vec<FileProvenanceRecord>,
    ) -> Result<Vec<FileProvenanceRecord>, ProvenanceError> {
        let mut appended = Vec::with_capacity(records.len());
        for record in records {
            appended.push(self.append(record)?);
        }
        Ok(appended)
    }

    /// Prunes expired and excess records in-memory, returning the number removed.
    pub fn prune(&mut self, now_ms: u64) -> usize {
        let before = self.records.len();
        if self.options.retention_ms > 0 {
            let retention_ms = self.options.retention_ms;
            self.records
                .retain(|record| now_ms.saturating_sub(record.timestamp_ms) <= retention_ms);
        }
        if self.options.max_records > 0 && self.records.len() > self.options.max_records {
            let excess = self.records.len() - self.options.max_records;
            self.records.drain(..excess);
        }
        before.saturating_sub(self.records.len())
    }

    /// Atomically compacts and persists all retained records via temp-file + `sync_all` + `rename`.
    ///
    /// Strictly a no-op when in-memory or while `KIANA_EPHEMERAL` is active.
    pub fn save_atomic(&mut self) -> Result<(), ProvenanceError> {
        self.prune(now_millis());
        if !self.is_persisted() {
            return Ok(());
        }
        let Some(path) = self.storage_path.clone() else {
            return Ok(());
        };
        let _lease = writer_lease(&path)?;
        self.compact_locked(&path, None)
    }

    // All successful writes already went to disk. Replaying that file under the
    // same lease as append avoids both lost writes and resurrecting pruned events.
    fn compact_locked(
        &mut self,
        path: &Path,
        pending: Option<&FileProvenanceRecord>,
    ) -> Result<(), ProvenanceError> {
        let mut latest = Self::in_memory_with_options(&self.workdir, self.options.clone());
        match fs::read(path) {
            Ok(bytes) => latest.replay(&bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        latest.workspace_revision = latest.workspace_revision.max(self.workspace_revision);
        if let Some(record) = pending {
            if record.kind.is_mutation() {
                latest.workspace_revision = latest.workspace_revision.saturating_add(1);
            }
            latest.records.push(record.clone());
        }
        latest.prune(now_millis());
        let mut encoded = String::new();
        for record in &latest.records {
            encoded.push_str(&encode_record_line(record)?);
            encoded.push('\n');
        }
        let temp = unique_temp_path(path);
        let write_result = (|| -> Result<(), ProvenanceError> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(encoded.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temp, path)?;
            self.records = latest.records;
            self.workspace_revision = latest.workspace_revision;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write_result
    }

    fn has_expired_records(&self, now_ms: u64) -> bool {
        self.options.retention_ms > 0
            && self.records.first().is_some_and(|oldest| {
                now_ms.saturating_sub(oldest.timestamp_ms) > self.options.retention_ms
            })
    }

    fn storage_exceeds_byte_limit(&self) -> bool {
        if self.options.max_file_bytes == 0 {
            return false;
        }
        let Some(path) = self.storage_path.as_deref() else {
            return false;
        };
        fs::metadata(path)
            .map(|metadata| metadata.len() > self.options.max_file_bytes)
            .unwrap_or(false)
    }
}

fn encode_record_line(record: &FileProvenanceRecord) -> Result<String, ProvenanceError> {
    let value = serde_json::to_value(record)
        .map_err(|error| ProvenanceError::Serialize(error.to_string()))?;
    Ok(kiana_json::js_object::stringify(&value))
}

// Lock the sibling file because compaction replaces the JSONL inode.
fn writer_lease(path: &Path) -> io::Result<fs::File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let lease = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_file_name(name))?;
    lease.lock()?;
    Ok(lease)
}

fn append_record_line(path: &Path, record: &FileProvenanceRecord) -> Result<(), ProvenanceError> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    let mut line = encode_record_line(record)?;
    line.push('\n');
    if file.metadata()?.len() != 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            // Preserve a complete final record even if the previous process did
            // not write its newline. A torn record remains isolated and skipped.
            line.insert(0, '\n');
        }
    }
    file.write_all(line.as_bytes())?;
    file.sync_data()?;
    Ok(())
}

fn unique_temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    path.with_file_name(name)
}

pub(crate) fn canonical_or_owned(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
