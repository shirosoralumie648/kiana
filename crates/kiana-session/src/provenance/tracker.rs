//! Shared-workspace concurrency coordinator, black-box pre/post workspace snapshotter,
//! external filesystem change observer, and process-level workspace provenance registry.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::Value as JsonValue;
use uuid::Uuid;

use crate::subagent::result::sha256_hex;

use super::diff::{
    compute_line_diff_hunks, extract_structured_tool_targets, is_black_box_mutating_tool,
    is_structured_file_tool,
};
use super::ledger::{
    FileProvenanceLedger, canonical_or_owned, default_continuity_provenance_path, is_ephemeral_env,
    normalize_workspace_relative,
};
use super::model::{
    AttributionSource, FileChangeKind, FileProvenanceRecord, KianaBlameEntry, KianaBlameQuery,
    ProvenanceContext, ProvenanceError, ProvenanceOptions, now_millis,
};

const MAX_SNAPSHOT_FILES: usize = 4_096;
const MAX_SNAPSHOT_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SNAPSHOT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TEXT_DIFF_BYTES: usize = 512 * 1024;
const MAX_PENDING_CAPTURES: usize = 256;
const STALE_CAPTURE_TTL_MS: u64 = 15 * 60 * 1000;

mod snapshot;
mod tools;
pub use snapshot::{SnapshotDelta, SnapshotFileEntry, WorkspaceFileSnapshot};

#[derive(Debug, Clone)]
struct PreToolFileState {
    existed: bool,
    sha256: Option<String>,
    text: Option<String>,
}

#[derive(Debug)]
struct ActiveMutator {
    actor_id: String,
    started_at_ms: u64,
    observed_concurrency: bool,
    overlapped: bool,
}

#[derive(Debug)]
struct PendingToolCapture {
    context: ProvenanceContext,
    started_at_ms: u64,
    is_black_box: bool,
    pre_targets: HashMap<String, PreToolFileState>,
    pre_workspace: Option<WorkspaceFileSnapshot>,
}

/// RAII guard for an active mutating actor in a shared workspace.
///
/// While >= 2 guards with distinct `actor_id`s are active simultaneously on the same
/// [`WorkspaceProvenanceTracker`], both guards are permanently flagged concurrent so
/// neither actor guesses attribution when recording writes.
pub struct SharedMutationGuard {
    tracker: Arc<WorkspaceProvenanceTracker>,
    guard_id: String,
    active: bool,
}

impl SharedMutationGuard {
    /// Returns `true` if another distinct mutating actor overlapped in this shared workspace.
    pub fn observed_concurrency(&self) -> bool {
        let active = lock(&self.tracker.active_mutators);
        active
            .get(&self.guard_id)
            .is_some_and(|entry| entry.observed_concurrency)
    }

    /// Consumes the guard, releasing the active mutator slot and returning whether
    /// concurrent shared-workspace mutation was observed during its lifetime.
    pub fn finish(mut self) -> bool {
        self.active = false;
        self.tracker.release_mutator(&self.guard_id)
    }
}

impl Drop for SharedMutationGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            let _ = self.tracker.release_mutator(&self.guard_id);
        }
    }
}

fn capture_key(id: &str, context: &ProvenanceContext) -> String {
    format!(
        "{:?}",
        (&context.session_id, &context.run_id, &context.agent_id, id)
    )
}

struct ToolEvidence<'a> {
    tool_name: &'a str,
    args: &'a JsonValue,
    result_details: &'a JsonValue,
}

/// Host-owned lifetime. Scheduler cancellation or steering can drop a prepared
/// call before its after-hook, in which case no file delta should be inferred.
pub(crate) struct ToolCapture {
    tracker: Arc<WorkspaceProvenanceTracker>,
    token: String,
    identity: ProvenanceContext,
}

impl ToolCapture {
    pub(crate) fn start(
        tracker: Arc<WorkspaceProvenanceTracker>,
        name: &str,
        args: &JsonValue,
        identity: ProvenanceContext,
    ) -> Self {
        let capture = Self {
            tracker,
            token: Uuid::new_v4().to_string(),
            identity,
        };
        capture
            .tracker
            .begin_tool_capture(name, &capture.token, args, capture.identity.clone());
        capture
    }

    pub(crate) fn finish(
        &self,
        name: &str,
        args: &JsonValue,
        details: &JsonValue,
        error: bool,
        history: Option<&mut Option<Vec<crate::checkpoint::history::ToolFileChange>>>,
    ) -> Vec<FileProvenanceRecord> {
        self.tracker.finish_with_history(
            ToolEvidence {
                tool_name: name,
                args,
                result_details: details,
            },
            &self.token,
            error,
            self.identity.clone(),
            history,
        )
    }
}

impl Drop for ToolCapture {
    fn drop(&mut self) {
        let key = capture_key(&self.token, &self.identity);
        lock(&self.tracker.pending_calls).remove(&key);
        self.tracker.release_mutator(&key);
    }
}

/// Observed content and optional explanation for a guarded filesystem change.
#[derive(Debug, Default)]
pub struct MutationDetails {
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub hunks: Vec<super::model::ProvenanceHunk>,
    pub reason_summary: Option<String>,
}

/// Coordinates host-issued provenance recording, shared-workspace concurrency detection,
/// black-box tool snapshots, and external filesystem watcher attribution for one workspace.
#[derive(Debug)]
pub struct WorkspaceProvenanceTracker {
    workdir: PathBuf,
    ledger: Mutex<FileProvenanceLedger>,
    active_mutators: Arc<Mutators>,
    pending_calls: Mutex<HashMap<String, PendingToolCapture>>,
}

impl WorkspaceProvenanceTracker {
    /// Creates an isolated in-memory tracker (zero disk I/O).
    pub fn new_in_memory(workdir: impl AsRef<Path>) -> Arc<Self> {
        let workdir = canonical_or_owned(workdir.as_ref());
        Arc::new(Self {
            ledger: Mutex::new(FileProvenanceLedger::in_memory(&workdir)),
            active_mutators: shared_mutators(&workdir),
            workdir,
            pending_calls: Mutex::new(HashMap::new()),
        })
    }

    /// Creates a tracker backed by `storage_path` when `persisted && !is_ephemeral_env()`.
    pub fn new(
        workdir: impl AsRef<Path>,
        storage_path: impl Into<PathBuf>,
        persisted: bool,
        options: ProvenanceOptions,
    ) -> Arc<Self> {
        let workdir = canonical_or_owned(workdir.as_ref());
        Arc::new(Self {
            ledger: Mutex::new(FileProvenanceLedger::open(
                &workdir,
                storage_path,
                persisted,
                options,
            )),
            active_mutators: shared_mutators(&workdir),
            workdir,
            pending_calls: Mutex::new(HashMap::new()),
        })
    }

    /// Canonical workspace root tracked by this instance.
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// Detach from the watcher registry before enabling persistence. If another
    /// caller is using the watcher, leave it memory-only and return false. Use
    /// [`Self::new`] to create a dedicated sink in that case.
    pub fn attach_storage(&self, storage_path: PathBuf, persisted: bool) -> bool {
        let mut registry = lock(GLOBAL_TRACKERS.get_or_init(Mutex::default));
        if let Some(watcher) = registry.get(&self.workdir)
            && std::ptr::eq(watcher.as_ptr(), self)
        {
            if watcher.strong_count() > 1 {
                return !persisted;
            }
            registry.remove(&self.workdir);
        }
        drop(registry);
        let mut ledger = lock(&self.ledger);
        ledger.attach_storage(storage_path, persisted);
        ledger.is_persisted() == persisted
    }

    /// Returns `true` if this tracker has persistent disk storage attached.
    pub fn is_persisted(&self) -> bool {
        lock(&self.ledger).is_persisted()
    }

    /// Acquires an RAII [`SharedMutationGuard`] for `actor_id` in this shared workspace.
    pub fn begin_shared_mutation(
        self: &Arc<Self>,
        actor_id: impl Into<String>,
    ) -> SharedMutationGuard {
        let guard_id = format!("mut_{}", Uuid::new_v4().simple());
        self.register_mutator(guard_id.clone(), actor_id.into());
        SharedMutationGuard {
            tracker: Arc::clone(self),
            guard_id,
            active: true,
        }
    }

    /// Number of currently active shared-workspace mutators.
    pub fn active_shared_mutator_count(&self) -> usize {
        let mut active = lock(&self.active_mutators);
        prune_stale_mutators(&mut active, now_millis());
        active.len()
    }

    /// Distinct active mutating actor IDs currently executing in this shared workspace.
    pub fn active_distinct_actor_count(&self) -> usize {
        let mut active = lock(&self.active_mutators);
        prune_stale_mutators(&mut active, now_millis());
        let actors: HashSet<&str> = active
            .values()
            .map(|entry| entry.actor_id.as_str())
            .collect();
        actors.len()
    }

    fn register_mutator(&self, key: String, actor_id: String) -> bool {
        let now = now_millis();
        let mut active = lock(&self.active_mutators);
        prune_stale_mutators(&mut active, now);
        let has_other_actor = active.values().any(|entry| entry.actor_id != actor_id);
        let overlapped = !active.is_empty();
        for entry in active.values_mut() {
            entry.observed_concurrency |= has_other_actor;
            entry.overlapped = true;
        }
        active.insert(
            key,
            ActiveMutator {
                actor_id,
                started_at_ms: now,
                observed_concurrency: has_other_actor,
                overlapped,
            },
        );
        has_other_actor
    }

    fn release_mutator(&self, key: &str) -> bool {
        self.release_tool_mutator(key).0
    }

    fn release_tool_mutator(&self, key: &str) -> (bool, bool) {
        lock(&self.active_mutators)
            .remove(key)
            .map_or((false, true), |entry| {
                (entry.observed_concurrency, entry.overlapped)
            })
    }

    /// Records a mutation directly through an active [`SharedMutationGuard`], automatically
    /// enforcing [`AttributionSource::UnknownConcurrent`] with `agent_id: None` whenever
    /// >= 2 distinct mutating actors overlapped in this shared workspace.
    pub fn record_guarded_mutation(
        &self,
        guard: &SharedMutationGuard,
        path: impl Into<String>,
        kind: FileChangeKind,
        context: &ProvenanceContext,
        details: MutationDetails,
    ) -> Result<FileProvenanceRecord, ProvenanceError> {
        let concurrent = guard.observed_concurrency();
        let source = if concurrent {
            AttributionSource::UnknownConcurrent
        } else {
            AttributionSource::RecordedTool
        };
        let mut record = FileProvenanceRecord::from_context(path, kind, source, context);
        record.before_sha256 = details.before_sha256;
        record.after_sha256 = details.after_sha256;
        record.hunks = details.hunks;
        record.reason_summary = if concurrent {
            Some(
                "concurrent shared-workspace mutating actors active; attribution unknown"
                    .to_owned(),
            )
        } else {
            details.reason_summary
        };
        lock(&self.ledger).append(record)
    }

    /// Records an external filesystem change observed by a workspace watcher.
    ///
    /// - Deduplicates echo notifications whose disk SHA-256 already matches the latest
    ///   recorded mutation for `relative_path`.
    /// - Tags as [`AttributionSource::ExternalEditor`] when no mutating tool is active.
    /// - Tags as [`AttributionSource::UnknownConcurrent`] (`agent_id: None`) when observed
    ///   concurrently with any active shared-workspace mutator.
    pub fn record_external_change(
        &self,
        relative_path: &str,
        space_id: Option<&str>,
    ) -> Option<FileProvenanceRecord> {
        let relative =
            normalize_workspace_relative(&self.workdir, Path::new(relative_path)).ok()?;
        if relative == ".kiana" || relative.starts_with(".kiana/") {
            return None;
        }
        let absolute = self.workdir.join(&relative);
        let state = match fs::symlink_metadata(&absolute) {
            Ok(metadata) if metadata.is_dir() || metadata.file_type().is_symlink() => return None,
            Ok(metadata) if metadata.is_file() => {
                let sha = if metadata.len() <= MAX_SNAPSHOT_FILE_BYTES {
                    fs::read(&absolute).ok().map(|bytes| sha256_hex(&bytes))
                } else {
                    None
                };
                WatchedFileState::Present(sha)
            }
            Ok(_) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => WatchedFileState::Deleted,
            Err(_) => return None,
        };

        let active_mutators = self.active_shared_mutator_count();
        let mut ledger = lock(&self.ledger);
        let latest = ledger.latest_mutation_for_path(&relative).cloned();

        let (kind, before_sha256, after_sha256) = match state {
            WatchedFileState::Present(current_sha) => {
                if let (Some(latest_rec), Some(sha)) = (&latest, &current_sha)
                    && latest_rec.after_sha256.as_deref() == Some(sha.as_str())
                {
                    // Byte-identical echo of an already-recorded mutation.
                    return None;
                }
                let kind = match &latest {
                    None => FileChangeKind::Create,
                    Some(prev) if prev.kind == FileChangeKind::Delete => FileChangeKind::Create,
                    Some(_) => FileChangeKind::Modify,
                };
                (
                    kind,
                    latest.as_ref().and_then(|prev| prev.after_sha256.clone()),
                    current_sha,
                )
            }
            WatchedFileState::Deleted => {
                if latest
                    .as_ref()
                    .is_some_and(|prev| prev.kind == FileChangeKind::Delete)
                {
                    return None;
                }
                (
                    FileChangeKind::Delete,
                    latest.as_ref().and_then(|prev| prev.after_sha256.clone()),
                    None,
                )
            }
        };

        let (source, reason_summary) = if active_mutators == 0 {
            (
                AttributionSource::ExternalEditor,
                Some("external filesystem change observed by workspace watcher".to_owned()),
            )
        } else {
            (
                AttributionSource::UnknownConcurrent,
                Some(
                    "filesystem change observed during active shared-workspace mutation; attribution unknown"
                        .to_owned(),
                ),
            )
        };

        let context = ProvenanceContext {
            space_id: space_id.map(str::to_owned),
            ..Default::default()
        };
        let mut record = FileProvenanceRecord::from_context(relative, kind, source, &context);
        record.before_sha256 = before_sha256;
        record.after_sha256 = after_sha256;
        record.reason_summary = reason_summary;
        ledger
            .append(record)
            .inspect_err(|error| {
                kiana_core::tracing::warn!(target: "provenance", "failed to record external change: {error}")
            })
            .ok()
    }

    /// Appends isolated worktree/clone delta provenance records into this tracker's ledger.
    pub fn record_isolated_delta(
        &self,
        records: Vec<FileProvenanceRecord>,
    ) -> Result<Vec<FileProvenanceRecord>, ProvenanceError> {
        lock(&self.ledger).append_batch(records)
    }

    /// Runs a blame query against this tracker's in-memory records.
    pub fn blame(&self, query: &KianaBlameQuery) -> Vec<KianaBlameEntry> {
        lock(&self.ledger).blame(query)
    }

    /// Runs a blame query with live disk hash verification.
    pub fn blame_against_workdir(&self, query: &KianaBlameQuery) -> Vec<KianaBlameEntry> {
        lock(&self.ledger).blame_against_workdir(query)
    }

    /// Returns `(workspace_revision, records)` snapshot for projections and HTTP routes.
    pub fn snapshot_records(&self) -> (u64, Vec<FileProvenanceRecord>) {
        let ledger = lock(&self.ledger);
        (ledger.workspace_revision(), ledger.records().to_vec())
    }
}

enum WatchedFileState {
    Present(Option<String>),
    Deleted,
}

fn prune_stale_mutators(active: &mut HashMap<String, ActiveMutator>, now_ms: u64) {
    active.retain(|_, entry| now_ms.saturating_sub(entry.started_at_ms) <= STALE_CAPTURE_TTL_MS);
}

type Mutators = Mutex<HashMap<String, ActiveMutator>>;
type WorkspaceRegistry<T> = OnceLock<Mutex<HashMap<PathBuf, Weak<T>>>>;

static GLOBAL_TRACKERS: WorkspaceRegistry<WorkspaceProvenanceTracker> = OnceLock::new();
static MUTATORS: WorkspaceRegistry<Mutators> = OnceLock::new();

fn shared_mutators(root: &Path) -> Arc<Mutators> {
    let mut map = lock(MUTATORS.get_or_init(Mutex::default));
    map.retain(|_, entry| entry.strong_count() != 0);
    if let Some(active) = map.get(root).and_then(Weak::upgrade) {
        return active;
    }
    let active = Arc::new(Mutex::default());
    map.insert(root.to_owned(), Arc::downgrade(&active));
    active
}

/// A live, memory-only watcher view. Durable sessions and private sessions use
/// their own ledgers, sharing only the detector for overlapping mutations.
pub fn global_tracker(workdir: impl AsRef<Path>) -> Arc<WorkspaceProvenanceTracker> {
    let canonical = canonical_or_owned(workdir.as_ref());
    let mut map = lock(GLOBAL_TRACKERS.get_or_init(Mutex::default));
    map.retain(|_, entry| entry.strong_count() != 0);
    if let Some(tracker) = map.get(&canonical).and_then(Weak::upgrade) {
        return tracker;
    }
    let tracker = WorkspaceProvenanceTracker::new_in_memory(&canonical);
    map.insert(canonical, Arc::downgrade(&tracker));
    tracker
}

/// Reads all known provenance records for `workdir` without creating any files on disk.
///
/// Merges read-only persisted JSONL records (when `allow_disk_fallback && !is_ephemeral_env()`)
/// with live in-memory records from [`global_tracker`].
pub fn read_workspace_provenance(
    workdir: &Path,
    allow_disk_fallback: bool,
) -> (u64, Vec<FileProvenanceRecord>) {
    let tracker = global_tracker(workdir);
    if tracker.is_persisted() || !allow_disk_fallback || is_ephemeral_env() {
        return tracker.snapshot_records();
    }
    let disk_path = default_continuity_provenance_path(workdir);
    if !disk_path.is_file() {
        return tracker.snapshot_records();
    }
    let mut disk_ledger =
        FileProvenanceLedger::load_read_only(workdir, &disk_path, ProvenanceOptions::default());
    let (_, live_records) = tracker.snapshot_records();
    for record in live_records {
        if !disk_ledger
            .records()
            .iter()
            .any(|existing| existing.event_id == record.event_id)
        {
            let _ = disk_ledger.append(record);
        }
    }
    (
        disk_ledger.workspace_revision(),
        disk_ledger.records().to_vec(),
    )
}

/// Queries live + persisted blame entries for `workdir` without creating any files on disk.
pub fn query_workspace_blame(
    workdir: &Path,
    query: &KianaBlameQuery,
    allow_disk_fallback: bool,
) -> (u64, Vec<KianaBlameEntry>) {
    let tracker = global_tracker(workdir);
    if tracker.is_persisted() || !allow_disk_fallback || is_ephemeral_env() {
        let (revision, _) = tracker.snapshot_records();
        return (revision, tracker.blame_against_workdir(query));
    }
    let disk_path = default_continuity_provenance_path(workdir);
    if !disk_path.is_file() {
        let (revision, _) = tracker.snapshot_records();
        return (revision, tracker.blame_against_workdir(query));
    }
    let mut disk_ledger =
        FileProvenanceLedger::load_read_only(workdir, &disk_path, ProvenanceOptions::default());
    let (_, live_records) = tracker.snapshot_records();
    for record in live_records {
        if !disk_ledger
            .records()
            .iter()
            .any(|existing| existing.event_id == record.event_id)
        {
            let _ = disk_ledger.append(record);
        }
    }
    (
        disk_ledger.workspace_revision(),
        disk_ledger.blame_against_workdir(query),
    )
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
