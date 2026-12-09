//! Metadata exposed by Cloud sync and Mesh status operations.

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{policy::SharingScope, wire_integer};

/// Whether a client projection is awaiting a snapshot, current, stale, or offline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    AwaitingSnapshot,
    Current,
    ResyncRequired,
    Offline,
}

/// The host's current device pairing flow, without authentication material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePairingApproval {
    Idle,
    Pending { expires_at_ms: u64 },
    Authorizing { expires_at_ms: u64 },
    Approved,
    Denied,
    Expired,
}

/// Revocation progress as observed by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRevocation {
    None,
    Pending,
    Confirmed,
    Failed,
}

/// Status inputs for one authenticated temporary session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporarySession {
    /// Public session ID used by the revocation endpoint.
    pub id: Uuid,
    pub expires_at_ms: u64,
    /// Whether the current desktop principal owns the revocation capability.
    pub may_revoke: bool,
    pub revocation: SessionRevocation,
}

/// Safe to pass through desktop IPC as a structured value or canonical JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshStatusSnapshot {
    pub config_sync: ConfigSyncSnapshot,
    pub pairing_approval: DevicePairingStatus,
    pub temporary_sessions: Vec<TemporarySessionStatus>,
    pub ephemeral: bool,
}

impl MeshStatusSnapshot {
    /// Projects all deadlines against the same Unix epoch timestamp in milliseconds.
    pub fn project(
        config: impl Into<(ConfigSyncSnapshot, bool)>,
        pairing: DevicePairingApproval,
        sessions: &[TemporarySession],
        now_ms: u64,
    ) -> Self {
        let (config_sync, ephemeral) = config.into();
        Self {
            config_sync,
            pairing_approval: DevicePairingStatus::project(pairing, now_ms),
            temporary_sessions: sessions
                .iter()
                .map(|session| TemporarySessionStatus::project(session, ephemeral, now_ms))
                .collect(),
            ephemeral,
        }
    }

    /// Encodes the renderer contract with Kiana's JSON writer. Integers outside
    /// JavaScript's safe range are encoded as decimal strings.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        Ok(stringify(&serde_json::to_value(self)?))
    }
}

/// A point-in-time view of account and device configuration synchronization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSyncSnapshot {
    pub sharing_scope: SharingScope,
    pub offline: bool,
    /// Transport policy for an authenticated peer, independent of local data availability.
    pub can_pull_account: bool,
    pub can_publish_account: bool,
    pub account: Option<AccountConfigStatus>,
    pub device: DeviceConfigStatus,
    pub last_merge: Option<ConfigMergeStatus>,
}

/// Sync status and revision data for the account's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountConfigStatus {
    #[serde(with = "wire_integer")]
    pub revision: u64,
    #[serde(with = "wire_integer")]
    pub updated_at_ms: u64,
    pub top_level_fields: usize,
}

/// Counts the top-level fields in the device configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceConfigStatus {
    pub top_level_fields: usize,
}

/// Outcome of merging a configuration change on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ConfigMergeStatus {
    Applied {
        #[serde(with = "wire_integer")]
        revision: u64,
        rollback_available: bool,
    },
    Unchanged,
    Conflict {
        #[serde(with = "wire_integer")]
        current_revision: u64,
        #[serde(with = "wire_integer")]
        expected_revision: u64,
        #[serde(with = "wire_integer")]
        incoming_revision: u64,
        changed_field_count: usize,
        rollback_available: bool,
    },
}

/// Current device enrollment or pairing outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePairingStatus {
    Idle,
    Pending,
    Authorizing,
    Approved,
    Denied,
    Expired,
}

impl DevicePairingStatus {
    fn project(approval: DevicePairingApproval, now_ms: u64) -> Self {
        use DevicePairingApproval as Approval;

        match approval {
            Approval::Pending { expires_at_ms } if now_ms < expires_at_ms => Self::Pending,
            Approval::Authorizing { expires_at_ms } if now_ms < expires_at_ms => Self::Authorizing,
            Approval::Idle => Self::Idle,
            Approval::Approved => Self::Approved,
            Approval::Denied => Self::Denied,
            Approval::Pending { .. } | Approval::Authorizing { .. } | Approval::Expired => {
                Self::Expired
            }
        }
    }
}

/// State and timing of a temporary peer session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySessionStatus {
    pub session_id: Uuid,
    pub state: TemporarySessionState,
    #[serde(with = "wire_integer")]
    pub remaining_ms: u64,
    pub kick_out: KickOutStatus,
}

impl TemporarySessionStatus {
    fn project(session: &TemporarySession, ephemeral: bool, now_ms: u64) -> Self {
        let remaining_ms = session.expires_at_ms.saturating_sub(now_ms);
        let (state, remaining_ms, kick_out) = match session.revocation {
            SessionRevocation::Confirmed => {
                (TemporarySessionState::Revoked, 0, KickOutStatus::Revoked)
            }
            _ if remaining_ms == 0 => (
                TemporarySessionState::Expired,
                0,
                KickOutStatus::Unavailable,
            ),
            revocation => {
                let kick_out = match (session.may_revoke && !ephemeral, revocation) {
                    (true, SessionRevocation::None) => KickOutStatus::Available,
                    (true, SessionRevocation::Pending) => KickOutStatus::InProgress,
                    (true, SessionRevocation::Failed) => KickOutStatus::Failed,
                    _ => KickOutStatus::Unavailable,
                };
                (TemporarySessionState::Active, remaining_ms, kick_out)
            }
        };
        Self {
            session_id: session.id,
            state,
            remaining_ms,
            kick_out,
        }
    }
}

/// Lifecycle phase of a temporary mesh session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemporarySessionState {
    Active,
    Expired,
    Revoked,
}

/// Outcome of a request to remove a device from a mesh session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KickOutStatus {
    Unavailable,
    Available,
    InProgress,
    /// The current principal can retry while the session remains active.
    Failed,
    Revoked,
}

/// Local policy reason for denying an otherwise valid mesh request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum CeilingDenialReason {
    #[error(
        "Remote dispatch is disabled on this device. Enable it and authorize a workspace in Settings."
    )]
    RemoteDispatchDisabled,
    #[error("invalid workspace path")]
    InvalidWorkspacePath,
    #[error("workspace is outside the local ceiling")]
    WorkspaceOutsideCeiling,
    #[error("sandbox is required")]
    SandboxRequired,
    #[error("local concurrency limit reached ({limit})")]
    ConcurrencyLimitReached { limit: usize },
    #[error("write access is disabled by the local ceiling")]
    WriteDenied,
    #[error("shell access is disabled by the local ceiling")]
    ShellDenied,
    #[error("authenticated E2EE is required")]
    E2eeRequired,
}

impl CeilingDenialReason {
    /// Serializes the denial reason using its stable wire representation.
    pub fn to_json(self) -> Result<String, serde_json::Error> {
        Ok(stringify(&serde_json::to_value(self)?))
    }
}
