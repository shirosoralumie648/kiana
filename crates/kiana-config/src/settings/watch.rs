//! 文件层变更检测与配置 watcher 的心跳。

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use kiana_core::fs_watch::{
    FS_WATCH_RETRY_DELAY_MS, WatchEventType, WatchHandle, watch_with_error_handler,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::time::{self, Instant, Interval, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use super::layers::{ConfigLayerSource, ConfigLayers, ConfigPaths, MergedConfig};
use super::managed_files;
use super::storage::write_settings_atomic;
use crate::logging::timestamp_now;

mod internal_writes;
use internal_writes::SuppressedWrite;
pub(super) use internal_writes::replace_with_internal_mark;
pub use internal_writes::{InternalWrites, armed_internal_writes, global_internal_writes};

pub const DEBOUNCE_MS: u64 = 250;
pub const DELETION_GRACE_MS: u64 = 1700;
/// Former polling interval, retained for callers using it as a timing tolerance.
pub const POLL_INTERVAL_MS: u64 = 25;
pub const INTERNAL_WRITE_WINDOW_MS: u64 = 5000;
pub const HEARTBEAT_INTERVAL_MS: u64 = 5000;
pub const HEARTBEAT_MAX_AGE_MS: i64 = 15000;
pub const WATCH_RETRY_MS: u64 = FS_WATCH_RETRY_DELAY_MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchKind {
    Modify,
    Remove,
}

impl WatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Modify => "modify",
            Self::Remove => "remove",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigChange {
    pub kind: WatchKind,
    pub file: PathBuf,
    pub scope: ConfigLayerSource,
    pub keys: Vec<String>,
    pub fingerprint: Option<String>,
}

impl ConfigChange {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind.as_str(),
            "file": self.file.to_string_lossy(),
            "scope": self.scope.as_str(),
            "keys": self.keys,
            "fingerprint": self.fingerprint,
        })
    }

    pub fn to_line(&self) -> String {
        kiana_json::stringify(&self.to_json())
    }
}

/// 一次外部配置变更经过信任门与重载后的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigChangeOutcome {
    /// 原始变更。
    pub change: ConfigChange,
    /// 是否已重载生效。
    pub applied: bool,
    /// 未生效的原因（项目未受信等）。
    pub block_reason: Option<String>,
    /// 审计写入失败的告警；不影响 `applied`。
    pub audit_warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebouncedEvent {
    pub path: PathBuf,
    pub kind: WatchKind,
}

#[derive(Default)]
pub struct Debouncer {
    pending: BTreeMap<PathBuf, (Instant, WatchKind)>,
}

impl Debouncer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_change(&mut self, now: Instant, path: PathBuf) {
        self.pending.insert(
            path,
            (now + Duration::from_millis(DEBOUNCE_MS), WatchKind::Modify),
        );
    }

    pub fn on_remove(&mut self, now: Instant, path: PathBuf) {
        let pending = self.pending.entry(path).or_insert_with(|| {
            (
                now + Duration::from_millis(DELETION_GRACE_MS),
                WatchKind::Remove,
            )
        });
        if pending.1 == WatchKind::Modify {
            *pending = (
                now + Duration::from_millis(DELETION_GRACE_MS),
                WatchKind::Remove,
            );
        }
    }

    async fn wait_ready(&self) {
        match self.pending.values().map(|(at, _)| *at).min() {
            Some(at) => time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }

    pub fn poll(&mut self, now: Instant) -> Vec<DebouncedEvent> {
        let mut ready = self
            .pending
            .extract_if(.., |_, (deadline, _)| *deadline <= now)
            .collect::<Vec<_>>();
        ready.sort_unstable_by(
            |(left_path, (left_deadline, _)), (right_path, (right_deadline, _))| {
                (left_deadline, left_path).cmp(&(right_deadline, right_path))
            },
        );
        ready
            .into_iter()
            .map(|(path, (_, kind))| DebouncedEvent { path, kind })
            .collect()
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

fn path_forms(path: &Path) -> (PathBuf, PathBuf) {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| absolute.clone());
    (resolved, absolute)
}

struct RawEvent {
    dir: PathBuf,
    kind: WatchEventType,
    filename: Option<String>,
}

struct WatchedFile {
    standard: PathBuf,
    scope: ConfigLayerSource,
}

#[cfg(unix)]
type DirectoryIdentity = (u64, u64);
#[cfg(not(unix))]
type DirectoryIdentity = ();

#[cfg(unix)]
fn directory_identity(dir: &Path) -> Option<DirectoryIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(dir).ok().filter(fs::Metadata::is_dir)?;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn directory_identity(dir: &Path) -> Option<DirectoryIdentity> {
    dir.is_dir().then_some(())
}

pub struct SettingsWatcher {
    cwd: PathBuf,
    agent_dir: PathBuf,
    paths: ConfigPaths,
    files: HashMap<PathBuf, WatchedFile>,
    dropin_dirs: HashMap<PathBuf, WatchedFile>,
    handles: Vec<(PathBuf, WatchHandle)>,
    identities: HashMap<PathBuf, DirectoryIdentity>,
    missing: BTreeSet<PathBuf>,
    raw_tx: Sender<RawEvent>,
    raw_rx: Receiver<RawEvent>,
    raw_overflow: Arc<AtomicBool>,
    debouncer: Debouncer,
    suppressed: HashMap<PathBuf, SuppressedWrite>,
    last_keys: BTreeMap<String, String>,
    started_at: String,
}

impl SettingsWatcher {
    pub fn start(cwd: &Path, agent_dir: &Path, paths: &ConfigPaths) -> Self {
        let mut files = HashMap::new();
        let mut missing = BTreeSet::new();
        let mut dropin_dirs = HashMap::new();
        // 来源按优先级从低到高遍历，后写入的层覆盖先写入的层。
        for scope in ConfigLayerSource::ALL {
            let Some(path) = scope.standard_path_with(paths, cwd) else {
                continue;
            };
            for directory in managed_files::directories(scope, &path) {
                let parent = directory
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let (resolved, standard) = path_forms(parent);
                let name = directory.file_name().expect("drop-in directory has a name");
                let directory = resolved.join(name);
                missing.insert(resolved);
                missing.insert(directory.clone());
                dropin_dirs.insert(
                    directory,
                    WatchedFile {
                        standard: standard.join(name),
                        scope,
                    },
                );
            }
            let (resolved, standard) = path_forms(&path);
            if let Some(parent) = resolved.parent() {
                missing.insert(parent.to_path_buf());
                files.insert(resolved, WatchedFile { standard, scope });
            }
        }
        let (raw_tx, raw_rx) = mpsc::channel(64);
        let mut watcher = Self {
            cwd: cwd.to_path_buf(),
            agent_dir: agent_dir.to_path_buf(),
            paths: paths.clone(),
            files,
            dropin_dirs,
            handles: Vec::new(),
            identities: HashMap::new(),
            missing,
            raw_tx,
            raw_rx,
            raw_overflow: Arc::new(AtomicBool::new(false)),
            debouncer: Debouncer::new(),
            suppressed: HashMap::new(),
            last_keys: merged_keys(load_merged(cwd, paths).as_ref()),
            started_at: timestamp_now(),
        };
        watcher.refresh_heartbeat(&watcher.started_at);
        watcher.retry_watches();
        watcher
    }

    pub async fn run(mut self, sink: Sender<ConfigChange>, cancel: CancellationToken) {
        let mut heartbeat = delayed_interval(HEARTBEAT_INTERVAL_MS);
        let mut retry = delayed_interval(WATCH_RETRY_MS);
        let mut ready = VecDeque::new();
        loop {
            let accepting = ready.len() < self.raw_rx.max_capacity();
            if accepting && self.raw_overflow.swap(false, Ordering::AcqRel) {
                self.rescan_after_overflow();
            }
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = sink.closed() => return,
                Some(raw) = self.raw_rx.recv(), if accepting => self.on_raw_event(raw),
                _ = self.debouncer.wait_ready(), if accepting => {
                    // Capture the diff now, before another internal write can advance last_keys.
                    let mut due = self.debouncer.poll(Instant::now()).into_iter().peekable();
                    while let Some(event) = due.next() {
                        if !self.suppress_internal_event(&event.path, due.peek().is_none()) {
                            ready.push_back(self.reload(event));
                        }
                    }
                }
                Ok(permit) = sink.reserve(), if !ready.is_empty() => {
                    if let Some(change) = ready.pop_front() {
                        permit.send(change);
                        self.refresh_heartbeat(&timestamp_now());
                    }
                }
                _ = heartbeat.tick() => self.refresh_heartbeat(&timestamp_now()),
                _ = retry.tick() => self.retry_watches(),
            }
        }
    }

    fn rescan_after_overflow(&mut self) {
        let now = Instant::now();
        let mut paths = self.files.keys().cloned().collect::<Vec<_>>();
        paths.extend(self.dropin_dirs.keys().cloned());
        for path in paths {
            self.debouncer.on_change(now, path);
        }
    }

    fn retry_watches(&mut self) {
        let identity = |dir: &Path| {
            if self.dropin_dirs.contains_key(dir) && !managed_files::is_safe_directory(dir) {
                return None;
            }
            directory_identity(dir)
        };
        self.handles.retain(|(dir, _)| {
            if identity(dir) == self.identities.get(dir).copied() {
                return true;
            }
            self.identities.remove(dir);
            self.missing.insert(dir.clone());
            false
        });
        self.missing.retain(|dir| {
            let Some(identity) = identity(dir) else {
                return true;
            };
            let event_dir = dir.clone();
            let sender = self.raw_tx.clone();
            let overflow = Arc::clone(&self.raw_overflow);
            let handle = watch_with_error_handler(
                dir,
                move |kind, filename| {
                    if let Err(mpsc::error::TrySendError::Full(_)) = sender.try_send(RawEvent {
                        dir: event_dir.clone(),
                        kind,
                        filename,
                    }) {
                        overflow.store(true, Ordering::Release);
                    }
                },
                || {},
            );
            if let Some(handle) = handle {
                self.handles.push((dir.clone(), handle));
                self.identities.insert(dir.clone(), identity);
                return false;
            }
            true
        });
    }

    fn on_raw_event(&mut self, event: RawEvent) {
        let Some(filename) = event.filename else {
            return;
        };
        let path = event.dir.join(filename);
        if self.watched_file(&path).is_none() || self.suppress_internal_event(&path, true) {
            return;
        }
        if self.dropin_dirs.contains_key(&path) {
            self.retry_watches();
        }
        let now = Instant::now();
        match event.kind {
            WatchEventType::Rename | WatchEventType::Change if path.exists() => {
                self.debouncer.on_change(now, path);
            }
            WatchEventType::Rename | WatchEventType::Change => self.debouncer.on_remove(now, path),
        }
    }

    fn suppress_internal_event(&mut self, path: &Path, no_other_ready_events: bool) -> bool {
        if let Some(write) = global_internal_writes().consume_for_event(path) {
            // A pending event for another file must still diff against the previous baseline.
            let refresh_baseline = no_other_ready_events
                && self.debouncer.pending.keys().all(|pending| pending == path);
            let merged = refresh_baseline.then(|| load_merged(&self.cwd, &self.paths));
            if write.is_current(path) {
                if let Some(merged) = merged {
                    self.last_keys = merged_keys(merged.as_ref());
                }
                self.suppressed.insert(path.to_path_buf(), write);
                self.debouncer.pending.remove(path);
                return true;
            }
        }
        // Backends may send several notifications for one replacement, even in different batches.
        // The mark is consumed once, and only repeats for that same file revision are ignored.
        if let Some(write) = self.suppressed.get(path) {
            if write.is_current(path) {
                return true;
            }
            self.suppressed.remove(path);
        }
        false
    }

    fn watched_file(&self, path: &Path) -> Option<WatchedFile> {
        if let Some(file) = self.files.get(path).or_else(|| self.dropin_dirs.get(path)) {
            return Some(WatchedFile {
                standard: file.standard.clone(),
                scope: file.scope,
            });
        }
        let name = path
            .file_name()
            .filter(|name| managed_files::is_candidate(name))?;
        let directory = self.dropin_dirs.get(path.parent()?)?;
        Some(WatchedFile {
            standard: directory.standard.join(name),
            scope: directory.scope,
        })
    }

    fn reload(&mut self, event: DebouncedEvent) -> ConfigChange {
        let merged = load_merged(&self.cwd, &self.paths);
        let next_keys = merged_keys(merged.as_ref());
        let mut keys = self
            .last_keys
            .iter()
            .filter(|(key, previous)| next_keys.get(*key) != Some(*previous))
            .map(|(key, _)| key.clone())
            .chain(
                next_keys
                    .keys()
                    .filter(|key| !self.last_keys.contains_key(*key))
                    .cloned(),
            )
            .collect::<Vec<_>>();
        keys.sort_unstable();
        self.last_keys = next_keys;

        let file = self
            .watched_file(&event.path)
            .expect("debounced path is watched");
        ConfigChange {
            kind: event.kind,
            file: file.standard,
            scope: file.scope,
            keys,
            fingerprint: merged.as_ref().map(|merged| merged.fingerprint().into()),
        }
    }

    fn refresh_heartbeat(&self, last_event_at: &str) {
        let _ = write_heartbeat(&self.agent_dir, &self.started_at, last_event_at);
    }
}

fn delayed_interval(ms: u64) -> Interval {
    let period = Duration::from_millis(ms);
    let mut interval = time::interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    interval
}

fn load_merged(cwd: &Path, paths: &ConfigPaths) -> Option<MergedConfig> {
    let (layers, errors) = ConfigLayers::with_paths(cwd, paths);
    if !errors.is_empty() {
        return None;
    }
    layers.resolve().ok()
}

fn merged_keys(merged: Option<&MergedConfig>) -> BTreeMap<String, String> {
    merged
        .and_then(|merged| merged.value().as_object())
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            (
                key.clone(),
                kiana_json::stringify(&kiana_json::sort_js_keys(value)),
            )
        })
        .collect()
}

pub fn heartbeat_path(agent_dir: &Path) -> PathBuf {
    agent_dir.join("state").join("config-watch.json")
}

pub fn write_heartbeat(agent_dir: &Path, started_at: &str, last_event_at: &str) -> io::Result<()> {
    let path = heartbeat_path(agent_dir);
    let heartbeat = json!({
        "version": 1,
        "pid": std::process::id(),
        "startedAt": started_at,
        "lastEventAt": last_event_at,
    });
    fs::create_dir_all(agent_dir.join("state"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // 原子写入会保留目标文件的既有权限，所以先在这里收紧。
        if let Some(file) = open_heartbeat(&path)?
            && file.metadata()?.permissions().mode() & 0o7777 != 0o600
        {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    let result = write_settings_atomic(&path, kiana_json::stringify(&heartbeat).as_bytes());
    // 共用写入口也会给 heartbeat 留下内部写标记，但文件层没有对应事件来消费它。
    global_internal_writes().consume(&path);
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeartbeatStatus {
    Running,
    Stale,
    Unavailable,
    Malformed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeartbeatInspection {
    pub status: HeartbeatStatus,
    pub detail: String,
}

pub fn inspect_heartbeat(agent_dir: &Path) -> HeartbeatInspection {
    let (status, detail) = match read_heartbeat(&heartbeat_path(agent_dir)) {
        Ok(None) => (
            HeartbeatStatus::Unavailable,
            "config watcher is not running (no heartbeat)".into(),
        ),
        Err(error) => (
            HeartbeatStatus::Malformed,
            format!("config watcher heartbeat is malformed ({error})"),
        ),
        Ok(Some((pid, last_event_at))) => {
            let age = Utc::now().signed_duration_since(last_event_at);
            if age > chrono::Duration::milliseconds(HEARTBEAT_MAX_AGE_MS) {
                (
                    HeartbeatStatus::Stale,
                    format!(
                        "config watcher heartbeat is stale (age {} ms)",
                        age.num_milliseconds()
                    ),
                )
            } else if !pid_is_alive(pid) {
                (
                    HeartbeatStatus::Stale,
                    format!("config watcher heartbeat is stale (pid {pid} is not alive)"),
                )
            } else {
                (
                    HeartbeatStatus::Running,
                    format!("config watcher is running (pid {pid})"),
                )
            }
        }
    };
    HeartbeatInspection { status, detail }
}

fn open_heartbeat(path: &Path) -> io::Result<Option<fs::File>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(io::Error::other("heartbeat is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("heartbeat is not a regular file"));
    }
    Ok(Some(file))
}

fn read_heartbeat(path: &Path) -> io::Result<Option<(u64, DateTime<chrono::FixedOffset>)>> {
    let Some(mut file) = open_heartbeat(path)? else {
        return Ok(None);
    };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let value = kiana_json::parse(&text).map_err(|_| io::Error::other("invalid JSON"))?;
    let invalid = |field| io::Error::other(format!("invalid {field}"));
    if value["version"].as_u64() != Some(1) {
        return Err(invalid("version"));
    }
    let pid = value["pid"].as_u64().ok_or_else(|| invalid("pid"))?;
    value["startedAt"]
        .as_str()
        .ok_or_else(|| invalid("startedAt"))?;
    let last_event_at = value["lastEventAt"]
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .ok_or_else(|| invalid("lastEventAt"))?;
    Ok(Some((pid, last_event_at)))
}

#[cfg(unix)]
fn pid_is_alive(pid: u64) -> bool {
    u32::try_from(pid).is_ok_and(kiana_core::process::pid_exists)
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u64) -> bool {
    true
}

mod tests;
