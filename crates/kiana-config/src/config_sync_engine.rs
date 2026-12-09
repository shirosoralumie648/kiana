//! Account settings contain shareable preferences. Device settings remain on their
//! originating device. `trust.json` belongs to the local trust store and is never
//! read, written, synchronized, or inherited by this engine.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

use kiana_json::js_object::stringify;
use kiana_protocol::mesh_sync::{status::ConfigMergeStatus, wire_integer};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use crate::atomic_file::{AtomicWriteMode, LockError, acquire_lock_sync_with_retry, write_atomic};
use crate::cloud_sync::{DeviceSyncConfig, SharingScope};

mod layers;
pub use layers::{
    MachineLocalSettings, PortableAccountSettings, merge_effective_settings, split_settings_layers,
};
use layers::{safe_id, split_section};

pub const ACCOUNT_SETTINGS_FILE: &str = "account-settings.json";
pub const DEVICE_SETTINGS_FILE: &str = "device-settings.json";

/// Full account snapshot. The base revision is the expected current revision, or zero
/// for first publication. Large integers use decimal strings to preserve wire precision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSyncEnvelope {
    #[serde(serialize_with = "wire_integer::serialize")]
    pub revision: u64,
    #[serde(serialize_with = "wire_integer::serialize")]
    pub base_revision: u64,
    #[serde(serialize_with = "wire_integer::serialize")]
    pub updated_at_ms: u64,
    pub origin_device_id: String,
    pub payload: PortableAccountSettings,
}

impl ConfigSyncEnvelope {
    fn validate(&self) -> Result<(), ConfigSyncError> {
        if self.revision <= self.base_revision {
            return Err(ConfigSyncError::InvalidRevision);
        }
        if !safe_id(&self.origin_device_id) {
            return Err(ConfigSyncError::InvalidOrigin);
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, ConfigSyncError> {
        self.validate()?;
        Ok(stringify(&serde_json::to_value(self)?))
    }

    pub fn from_json(json: &str) -> Result<Self, ConfigSyncError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireEnvelope<'a> {
            #[serde(deserialize_with = "wire_integer::deserialize")]
            revision: u64,
            #[serde(deserialize_with = "wire_integer::deserialize")]
            base_revision: u64,
            #[serde(deserialize_with = "wire_integer::deserialize")]
            updated_at_ms: u64,
            origin_device_id: String,
            #[serde(borrow)]
            payload: &'a RawValue,
        }
        let wire: WireEnvelope<'_> = serde_json::from_str(json)?;
        let envelope = Self {
            revision: wire.revision,
            base_revision: wire.base_revision,
            updated_at_ms: wire.updated_at_ms,
            origin_device_id: wire.origin_device_id,
            payload: PortableAccountSettings::from_value(kiana_json::parse(wire.payload.get())?)?,
        };
        envelope.validate()?;
        Ok(envelope)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSyncConflict {
    pub current_revision: u64,
    pub expected_revision: u64,
    pub incoming_revision: u64,
    /// Sorted fields differing between the two snapshots, including additions and removals.
    pub fields: Vec<String>,
    pub rollback: Option<ConfigSyncEnvelope>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigMergeOutcome {
    Applied {
        current: ConfigSyncEnvelope,
        /// To restore this payload, publish it as a new revision against the current head.
        rollback: Option<ConfigSyncEnvelope>,
    },
    Unchanged,
    Conflict(ConfigSyncConflict),
}

impl From<&ConfigMergeOutcome> for ConfigMergeStatus {
    fn from(outcome: &ConfigMergeOutcome) -> Self {
        match outcome {
            ConfigMergeOutcome::Applied { current, rollback } => Self::Applied {
                revision: current.revision,
                rollback_available: rollback.is_some(),
            },
            ConfigMergeOutcome::Unchanged => Self::Unchanged,
            ConfigMergeOutcome::Conflict(conflict) => Self::Conflict {
                current_revision: conflict.current_revision,
                expected_revision: conflict.expected_revision,
                incoming_revision: conflict.incoming_revision,
                changed_field_count: conflict.fields.len(),
                rollback_available: conflict.rollback.is_some(),
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigSyncError {
    #[error("settings must be a JSON object")]
    ExpectedObject,
    #[error("account settings contain a non-portable field or value")]
    NonPortableSetting,
    #[error("sync revision must advance its base revision")]
    InvalidRevision,
    #[error("sync origin must be a portable device identifier")]
    InvalidOrigin,
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    SettingsJson(#[from] kiana_json::ParseError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Lock(#[from] LockError),
}

/// Compare the incoming base to the current revision before accepting a newer snapshot.
/// An identical replay is idempotent. Time and device ID never break CAS ties.
pub fn merge_portable_cas(
    local: Option<&ConfigSyncEnvelope>,
    remote: &ConfigSyncEnvelope,
) -> Result<ConfigMergeOutcome, ConfigSyncError> {
    remote.validate()?;
    if let Some(local) = local {
        local.validate()?;
        if local == remote {
            return Ok(ConfigMergeOutcome::Unchanged);
        }
    }
    let current_revision = local.map_or(0, |snapshot| snapshot.revision);
    let rollback = local.cloned();
    if remote.base_revision == current_revision {
        return Ok(ConfigMergeOutcome::Applied {
            current: remote.clone(),
            rollback,
        });
    }
    let empty = PortableAccountSettings::default();
    let previous = local.map_or(&empty, |snapshot| &snapshot.payload);
    Ok(ConfigMergeOutcome::Conflict(ConfigSyncConflict {
        current_revision,
        expected_revision: remote.base_revision,
        incoming_revision: remote.revision,
        fields: differing_fields(previous.as_object(), remote.payload.as_object(), ""),
        rollback,
    }))
}

fn differing_fields(
    left: &Map<String, Value>,
    right: &Map<String, Value>,
    prefix: &str,
) -> Vec<String> {
    let mut fields = Vec::new();
    let empty = Map::new();
    for key in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        let (before, after) = (left.get(key), right.get(key));
        if before != after {
            let path = format!("{prefix}{key}");
            if prefix.is_empty() && split_section(key) {
                fields.extend(differing_fields(
                    before.and_then(Value::as_object).unwrap_or(&empty),
                    after.and_then(Value::as_object).unwrap_or(&empty),
                    &format!("{path}."),
                ));
            } else {
                fields.push(path);
            }
        }
    }
    fields
}

/// Enforces offline and ephemeral behavior at the storage and transport boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConfigSyncPlan {
    pub offline: bool,
    pub ephemeral: bool,
}

impl ConfigSyncPlan {
    pub fn load_account(
        &self,
        directory: &Path,
    ) -> Result<Option<ConfigSyncEnvelope>, ConfigSyncError> {
        read_settings(&directory.join(ACCOUNT_SETTINGS_FILE))?
            .as_deref()
            .map(ConfigSyncEnvelope::from_json)
            .transpose()
    }

    pub fn load_device(&self, directory: &Path) -> Result<MachineLocalSettings, ConfigSyncError> {
        match read_settings(&directory.join(DEVICE_SETTINGS_FILE))? {
            Some(text) => MachineLocalSettings::from_value(kiana_json::parse(&text)?),
            None => Ok(MachineLocalSettings::default()),
        }
    }

    /// Returns whether the local settings were written.
    pub fn write_device(
        &self,
        directory: &Path,
        local: &MachineLocalSettings,
    ) -> Result<bool, ConfigSyncError> {
        if self.ephemeral {
            return Ok(false);
        }
        fs::create_dir_all(directory)?;
        let json = stringify(&Value::Object(local.as_object().clone()));
        write_atomic(
            &directory.join(DEVICE_SETTINGS_FILE),
            json.as_bytes(),
            AtomicWriteMode::Private,
        )?;
        Ok(true)
    }

    /// Commit a full snapshot under the account file's lock, or compute it in memory.
    pub fn commit_account(
        &self,
        directory: &Path,
        candidate: &ConfigSyncEnvelope,
    ) -> Result<ConfigMergeOutcome, ConfigSyncError> {
        self.apply_account(directory, candidate, false)
    }

    fn apply_account(
        &self,
        directory: &Path,
        candidate: &ConfigSyncEnvelope,
        allow_bootstrap: bool,
    ) -> Result<ConfigMergeOutcome, ConfigSyncError> {
        candidate.validate()?;
        let merge = || {
            let stored = self.load_account(directory)?;
            if allow_bootstrap && stored.is_none() {
                return Ok(ConfigMergeOutcome::Applied {
                    current: candidate.clone(),
                    rollback: None,
                });
            }
            merge_portable_cas(stored.as_ref(), candidate)
        };
        if self.ephemeral {
            return merge();
        }
        fs::create_dir_all(directory)?;
        let path = directory.join(ACCOUNT_SETTINGS_FILE);
        let _lock = acquire_lock_sync_with_retry(&path)?;
        let outcome = merge()?;
        if let ConfigMergeOutcome::Applied { current, .. } = &outcome {
            write_atomic(
                &path,
                current.to_json()?.as_bytes(),
                AtomicWriteMode::Private,
            )?;
        }
        Ok(outcome)
    }

    /// Prepare only an opted-in account upload to an authenticated, trusted destination.
    pub fn outbound_json(
        &self,
        policy: &DeviceSyncConfig,
        trusted: bool,
        envelope: &ConfigSyncEnvelope,
    ) -> Result<Option<String>, ConfigSyncError> {
        if self.ephemeral || !self.can_pull(policy, trusted) {
            return Ok(None);
        }
        envelope.to_json().map(Some)
    }

    /// Fetch an already committed account snapshot from a trusted source. The caller
    /// authenticates the peer and origin. A device without a snapshot can start at the
    /// current head. Offline never invokes the read-only fetch callback.
    pub fn pull_account(
        &self,
        directory: &Path,
        policy: &DeviceSyncConfig,
        trusted: bool,
        fetch: impl FnOnce() -> Result<Option<String>, ConfigSyncError>,
    ) -> Result<Option<ConfigMergeOutcome>, ConfigSyncError> {
        if !self.can_pull(policy, trusted) {
            return Ok(None);
        }
        fetch()?
            .map(|json| self.apply_account(directory, &ConfigSyncEnvelope::from_json(&json)?, true))
            .transpose()
    }

    fn can_pull(&self, policy: &DeviceSyncConfig, trusted: bool) -> bool {
        !self.offline && trusted && policy.sharing_scope == SharingScope::AccountSync
    }
}

fn read_settings(path: &Path) -> io::Result<Option<String>> {
    let invalid_file = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "settings require a regular file",
        )
    };
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(invalid_file());
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(invalid_file());
    }
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(Some(content))
}
