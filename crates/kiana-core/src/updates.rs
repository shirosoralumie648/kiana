//! Automatic version checks and their on-disk cache.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions, TryLockError};
use std::future::Future;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

mod install;
pub use install::{
    active_release, normalize_release_version, process_install_root, standalone_root,
};

use crate::changelog::LatestKianaRelease;
use crate::management_http::FetchError;
use crate::release_notes::{load_cached_release, save_cached_release};

pub const VERSION_CACHE_TTL_MS: u64 = 72_000_000;
const SCHEMA_VERSION: u32 = 1;
const MAX_SAFE_TIMESTAMP: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionCheckSkipReason {
    Offline,
    EnvDisabled,
    SourceBuild,
    Unconfigured,
    ConfigDisabled,
}

#[derive(Debug, Clone, Copy)]
pub struct VersionCheckPolicy<'a> {
    pub offline: bool,
    pub offline_env: Option<&'a OsStr>,
    pub skip_env: Option<&'a str>,
    pub is_source_build: bool,
    pub api_base_url: Option<&'a str>,
    pub check_enabled: bool,
}

impl Default for VersionCheckPolicy<'_> {
    fn default() -> Self {
        Self {
            offline: false,
            offline_env: None,
            skip_env: None,
            is_source_build: false,
            api_base_url: None,
            check_enabled: true,
        }
    }
}

pub fn should_skip_version_check(
    policy: &VersionCheckPolicy<'_>,
) -> Option<VersionCheckSkipReason> {
    use VersionCheckSkipReason::*;

    if policy.offline
        || policy.offline_env.is_some_and(|value| {
            crate::config::parse_os_bool("KIANA_OFFLINE", value).unwrap_or(false)
        })
    {
        Some(Offline)
    } else if policy.skip_env.is_some_and(|value| {
        crate::config::parse_named_bool_str("KIANA_SKIP_VERSION_CHECK", value).unwrap_or(false)
    }) {
        Some(EnvDisabled)
    } else if policy.is_source_build {
        Some(SourceBuild)
    } else if policy.api_base_url.is_none_or(|url| url.trim().is_empty()) {
        Some(Unconfigured)
    } else if !policy.check_enabled {
        Some(ConfigDisabled)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionCache {
    schema_version: u32,
    pub latest_version: String,
    pub checked_at_ms: u64,
    pub dismissed_version: Option<String>,
}

impl VersionCache {
    /// Returns `InvalidData` for malformed or unsupported records.
    pub fn load(agent_dir: &Path) -> io::Result<Option<Self>> {
        let bytes = match fs::read(agent_dir.join("version.json")) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let cache: Self = serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if !matches!(
            bytes.iter().find(|byte| !byte.is_ascii_whitespace()),
            Some(b'{')
        ) || cache.schema_version != SCHEMA_VERSION
            || cache.latest_version.trim().is_empty()
            || cache.checked_at_ms > MAX_SAFE_TIMESTAMP
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid version cache",
            ));
        }
        Ok(Some(cache))
    }

    pub fn is_fresh(&self, now_ms: u64) -> bool {
        now_ms
            .checked_sub(self.checked_at_ms)
            .is_some_and(|age| age < VERSION_CACHE_TTL_MS)
    }

    fn save(&self, agent_dir: &Path) -> io::Result<()> {
        write_json_atomically(
            agent_dir,
            "version.json",
            &json!({
                "schemaVersion": SCHEMA_VERSION,
                "latestVersion": self.latest_version,
                "checkedAtMs": self.checked_at_ms,
                "dismissedVersion": self.dismissed_version,
            }),
        )
    }

    fn release(&self, agent_dir: &Path) -> LatestKianaRelease {
        if let Some(cached) = load_cached_release(agent_dir)
            && cached.checked_at_ms == self.checked_at_ms
            && cached.release.version == self.latest_version
        {
            return cached.release;
        }
        LatestKianaRelease {
            version: self.latest_version.clone(),
            ..LatestKianaRelease::default()
        }
    }
}

/// Resolve the latest release from a policy snapshot, clock, and transport. Skip reasons
/// take precedence over cache hits. A concurrent refresh owns the network request.
pub async fn check_version<F>(
    agent_dir: &Path,
    now_ms: u64,
    policy: &VersionCheckPolicy<'_>,
    fetch: impl FnOnce() -> F,
) -> Result<Option<LatestKianaRelease>, FetchError>
where
    F: Future<Output = Result<Option<LatestKianaRelease>, FetchError>>,
{
    if let Some(reason) = should_skip_version_check(policy) {
        if reason == VersionCheckSkipReason::Offline {
            tracing::debug!(
                "{}",
                crate::config::format_offline_blocked_message("automatic version check")
            );
        }
        return Ok(None);
    }
    if let Ok(Some(cache)) = VersionCache::load(agent_dir)
        && cache.is_fresh(now_ms)
    {
        return Ok(Some(cache.release(agent_dir)));
    }

    let lock = fs::create_dir_all(agent_dir).and_then(|()| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(agent_dir.join("version.lock"))
    });
    // The OS releases the lock when the file closes, including after process exit.
    let lock = match lock {
        Ok(file) => match file.try_lock() {
            Ok(()) => Some(file),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(_)) => None,
        },
        Err(_) => None,
    };
    let cache = VersionCache::load(agent_dir);
    let can_write = lock.is_some()
        && match &cache {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => fs::rename(
                agent_dir.join("version.json"),
                agent_dir.join("version.json.bak"),
            )
            .is_ok(),
            Err(_) => false,
        };
    let cache = cache.ok().flatten();
    if let Some(cache) = cache.as_ref()
        && cache.is_fresh(now_ms)
    {
        return Ok(Some(cache.release(agent_dir)));
    }

    let release = fetch().await?;
    if can_write
        && let Some(release) = &release
        && !release.version.trim().is_empty()
        && now_ms <= MAX_SAFE_TIMESTAMP
    {
        let cache = VersionCache {
            schema_version: SCHEMA_VERSION,
            latest_version: release.version.clone(),
            checked_at_ms: now_ms,
            dismissed_version: cache.and_then(|cache| cache.dismissed_version),
        };
        // Publish details first so a newly visible version record can find them.
        let _ = save_cached_release(agent_dir, release, now_ms);
        let _ = cache.save(agent_dir);
    }
    Ok(release)
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_millis().min(MAX_SAFE_TIMESTAMP as u128) as u64
        })
}

pub(crate) fn is_source_build() -> bool {
    crate::config::parse_env_bool("KIANA_SOURCE_BUILD").unwrap_or(false)
        // Cargo puts its fingerprint directory beside the executable in the build profile.
        || std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|profile| profile.join(".fingerprint")))
            .is_some_and(|fingerprints| fingerprints.is_dir())
}

pub(crate) fn settings_check_enabled(agent_dir: &Path) -> bool {
    fs::read_to_string(agent_dir.join("settings.json"))
        .ok()
        .and_then(|text| {
            let text = crate::json::strip_json_comments(&crate::text::strip_bom(&text));
            serde_json::from_str::<Value>(&text).ok()
        })
        .and_then(|settings| settings.get("updates")?.get("check")?.as_bool())
        .unwrap_or(true)
}

pub(crate) fn write_json_atomically(dir: &Path, name: &str, value: &Value) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file
        .write_all(kiana_json::js_object::stringify(value).as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
