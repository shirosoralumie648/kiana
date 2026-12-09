//! Versioned, incremental session stats cache with non-blocking writes.

use std::collections::BTreeMap;
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use kiana_core::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::session_maintenance::check_regular_or_missing;
use crate::stats::{
    FileStats, StatsError, StatsFilter, StatsReport, check_cancel, date_bounds,
    scan_sessions_stats_with_cancel, scan_with,
};

pub use crate::stats::report_to_json;

const SCHEMA_VERSION: u32 = 1;
const EXCLUSIVE_MAX_AGE: Duration = Duration::from_secs(600);
/// The path is normally `<agentDir>/stats-cache.json`.
#[derive(Debug, Clone)]
pub struct StatsCache {
    path: PathBuf,
}

impl StatsCache {
    /// Creates a statistics cache handle for the supplied file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    /// Computes session statistics, reusing compatible cached file summaries.
    pub fn scan(
        &self,
        sessions_dir: impl AsRef<Path>,
        filter: &StatsFilter,
    ) -> Result<StatsReport, StatsError> {
        self.scan_with_cancel(sessions_dir, filter, || false)
    }
    /// Computes cached session statistics while checking for cancellation.
    pub fn scan_with_cancel(
        &self,
        sessions_dir: impl AsRef<Path>,
        filter: &StatsFilter,
        cancel: impl Fn() -> bool,
    ) -> Result<StatsReport, StatsError> {
        let sessions_dir = sessions_dir.as_ref();
        if filter.no_cache {
            return scan_sessions_stats_with_cancel(sessions_dir, filter, cancel);
        }
        date_bounds(filter, filter.now_ms.unwrap_or_default())?;
        check_cancel(&cancel)?;
        let root = fs::canonicalize(sessions_dir).or_else(|_| std::path::absolute(sessions_dir));
        let Ok(root) = root else {
            return scan_sessions_stats_with_cancel(sessions_dir, filter, cancel);
        };
        let Some(root_key) = root.to_str() else {
            return scan_sessions_stats_with_cancel(sessions_dir, filter, cancel);
        };

        let lock_path = self.path.with_extension("lock");
        let lock = try_cache_lock(&lock_path);
        let mut warnings = Vec::new();
        let lock = match lock {
            Ok(lock) => {
                if lock.is_none() {
                    warnings.push("cache_locked");
                }
                lock
            }
            Err(_) => {
                warnings.push("cache_unavailable");
                None
            }
        };

        let mut original = None;
        match read_cache(&self.path) {
            Ok(bytes) => original = bytes,
            Err(_) if !warnings.contains(&"cache_unavailable") => {
                warnings.push("cache_unavailable")
            }
            Err(_) => {}
        }
        let parsed = original
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
        let object = parsed.as_ref().and_then(Value::as_object);
        let version = object.and_then(|object| object.get("schemaVersion"));
        let future = version
            .and_then(Value::as_f64)
            .is_some_and(|version| version > f64::from(SCHEMA_VERSION));
        if future {
            warnings.push("cache_future_version");
        }
        let legacy =
            object.is_some() && (version.is_none() || version.and_then(Value::as_u64) == Some(0));
        let mut old_records = BTreeMap::new();
        if version.and_then(Value::as_u64) == Some(u64::from(SCHEMA_VERSION))
            && let Some(object) = object
            && object.get("sessionsDir").and_then(Value::as_str) == Some(root_key)
            && let Some(files) = object.get("files").and_then(Value::as_object)
        {
            // A partial v1 record can be rebuilt independently from complete records.
            for (key, value) in files {
                if let Ok(record) = CacheRecord::deserialize(value)
                    && record.stats.valid_for_cache()
                {
                    old_records.insert(key.as_str(), record);
                }
            }
        }

        let write_cache = lock.is_some() && !future && !warnings.contains(&"cache_unavailable");
        let mut files = BTreeMap::new();
        let mut report = scan_with(sessions_dir, filter, &cancel, |path, relative, metadata| {
            let key = relative.to_str();
            let fingerprint = Fingerprint::read(metadata);
            if let (Some(key), Some(fingerprint)) = (key, fingerprint.as_ref())
                && let Some(record) = old_records.remove(key)
                && record.fingerprint == *fingerprint
            {
                let stats = record.stats.clone();
                if write_cache {
                    files.insert(key.to_owned(), record);
                }
                return Some(stats);
            }
            let stats = FileStats::read(path, metadata)?;
            if write_cache
                && let (Some(key), Some(fingerprint)) = (key, fingerprint)
                && check_regular_or_missing(path)
                    .ok()
                    .flatten()
                    .as_ref()
                    .and_then(Fingerprint::read)
                    .is_some_and(|after| after == fingerprint)
            {
                files.insert(
                    key.to_owned(),
                    CacheRecord {
                        fingerprint,
                        stats: stats.clone(),
                    },
                );
            }
            Some(stats)
        })?;
        report.cache_warnings = warnings;
        if write_cache {
            check_cancel(&cancel)?;
            let contents = CacheFile {
                schema_version: SCHEMA_VERSION,
                sessions_dir: root_key,
                files,
            };
            let value =
                serde_json::to_value(contents).expect("cache records contain only JSON values");
            let json = kiana_json::js_object::stringify(&value);
            if let Some(original) = original.as_deref()
                && legacy
            {
                let mut backup = self.path.as_os_str().to_owned();
                backup.push(".bak");
                let backup = PathBuf::from(backup);
                cache_io(&backup, atomic_write(&backup, original))?;
            }
            if original.as_deref() != Some(json.as_bytes()) {
                cache_io(&self.path, atomic_write(&self.path, json.as_bytes()))?;
            }
        }
        drop(lock);
        Ok(report)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile<'a> {
    schema_version: u32,
    sessions_dir: &'a str,
    files: BTreeMap<String, CacheRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheRecord {
    fingerprint: Fingerprint,
    stats: FileStats,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fingerprint {
    /// Seconds and nanos are separate to avoid JS rounding epoch nanoseconds.
    mtime_seconds: i64,
    mtime_nanoseconds: u32,
    size: u64,
}

impl Fingerprint {
    fn read(metadata: &Metadata) -> Option<Self> {
        let (seconds, nanos) = match metadata.modified().ok()?.duration_since(UNIX_EPOCH) {
            Ok(duration) => (
                i64::try_from(duration.as_secs()).ok()?,
                duration.subsec_nanos(),
            ),
            Err(error) => {
                let duration = error.duration();
                let seconds = -i64::try_from(duration.as_secs()).ok()?;
                match duration.subsec_nanos() {
                    0 => (seconds, 0),
                    nanos => (seconds - 1, 1_000_000_000 - nanos),
                }
            }
        };
        Some(Self {
            mtime_seconds: seconds,
            mtime_nanoseconds: nanos,
            size: metadata.len(),
        })
    }
}

fn read_cache(path: &Path) -> Result<Option<Vec<u8>>, std::io::Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn try_cache_lock(path: &Path) -> Result<Option<FileLock>, StatsError> {
    let exclusive = path.with_extension("exclusive");
    if let Some(metadata) = check_regular_or_missing(&exclusive)?
        && metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_none_or(|age| age < EXCLUSIVE_MAX_AGE)
    {
        return Ok(None);
    }
    check_regular_or_missing(path)?;
    cache_io(path, FileLock::try_acquire_exclusive(path))
}

fn cache_io<T>(path: &Path, result: io::Result<T>) -> Result<T, StatsError> {
    result.map_err(|source| StatsError::Cache {
        path: path.to_owned(),
        source,
    })
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = parent.join(format!(".stats-cache-{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
