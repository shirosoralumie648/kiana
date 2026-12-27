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
    /// 还没收到第一份快照，客户端不知道当前状态。
    AwaitingSnapshot,
    /// 本地投影与最新快照一致。
    Current,
    /// 本地状态过期，需要重新同步。
    ResyncRequired,
    /// 当前离线，无法与云端同步。
    Offline,
}

/// The host's current device pairing flow, without authentication material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePairingApproval {
    /// 当前没有设备配对流程。
    Idle,
    /// 等待用户在另一台设备上确认配对。
    Pending {
        /// 这次待审批的到期毫秒时刻。
        expires_at_ms: u64,
    },
    /// 配对已确认，正在完成授权。
    Authorizing {
        /// 这次授权的到期毫秒时刻。
        expires_at_ms: u64,
    },
    /// 配对已通过。
    Approved,
    /// 配对被拒绝。
    Denied,
    /// 配对请求已过期。
    Expired,
}

/// Revocation progress as observed by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRevocation {
    /// 不需要吊销，或没有进行中的吊销。
    None,
    /// 吊销请求已发出，等待确认。
    Pending,
    /// 吊销已确认完成。
    Confirmed,
    /// 吊销失败。
    Failed,
}

/// Status inputs for one authenticated temporary session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporarySession {
    /// Public session ID used by the revocation endpoint.
    pub id: Uuid,
    /// 这个临时会话的到期 Unix 毫秒时刻。
    pub expires_at_ms: u64,
    /// Whether the current desktop principal owns the revocation capability.
    pub may_revoke: bool,
    /// 这个会话的吊销进度。
    pub revocation: SessionRevocation,
}

/// Safe to pass through desktop IPC as a structured value or canonical JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshStatusSnapshot {
    /// 配置同步的状态快照。
    pub config_sync: ConfigSyncSnapshot,
    /// 设备配对流程的当前状态。
    pub pairing_approval: DevicePairingStatus,
    /// 当前活跃的临时会话状态列表。
    pub temporary_sessions: Vec<TemporarySessionStatus>,
    /// 当前是否运行在临时（非持久）模式。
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
    /// 当前配置的共享范围。
    pub sharing_scope: SharingScope,
    /// 是否处于离线状态。
    pub offline: bool,
    /// Transport policy for an authenticated peer, independent of local data availability.
    pub can_pull_account: bool,
    /// 是否允许向账号配置发布。
    pub can_publish_account: bool,
    /// 账号配置的状态；没有账号时省略。
    pub account: Option<AccountConfigStatus>,
    /// 本机设备配置的状态。
    pub device: DeviceConfigStatus,
    /// 最近一次配置合并的结果。
    pub last_merge: Option<ConfigMergeStatus>,
}

/// Sync status and revision data for the account's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountConfigStatus {
    /// 配置修订号；超出安全整数范围时以字符串传输。
    #[serde(with = "wire_integer")]
    pub revision: u64,
    /// 最近一次更新的 Unix 毫秒时间戳。
    #[serde(with = "wire_integer")]
    pub updated_at_ms: u64,
    /// 配置顶层的字段数。
    pub top_level_fields: usize,
}

/// Counts the top-level fields in the device configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceConfigStatus {
    /// 设备配置顶层的字段数。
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
    /// 合并已应用。
    Applied {
        /// 应用后的配置修订号。
        #[serde(with = "wire_integer")]
        revision: u64,
        /// 这次应用之后是否还能回滚。
        rollback_available: bool,
    },
    /// 合并没有产生变化。
    Unchanged,
    /// 合并与当前修订冲突，需要处理。
    Conflict {
        /// 设备上当前的配置修订号。
        #[serde(with = "wire_integer")]
        current_revision: u64,
        /// 本次合并假定的基线修订号。
        #[serde(with = "wire_integer")]
        expected_revision: u64,
        /// 传入的配置修订号。
        #[serde(with = "wire_integer")]
        incoming_revision: u64,
        /// 冲突涉及的字段数。
        changed_field_count: usize,
        /// 冲突状态下是否仍可回滚。
        rollback_available: bool,
    },
}

/// Current device enrollment or pairing outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePairingStatus {
    /// 当前没有配对流程。
    Idle,
    /// 配对等待用户确认。
    Pending,
    /// 配对正在授权。
    Authorizing,
    /// 配对已通过。
    Approved,
    /// 配对被拒绝。
    Denied,
    /// 配对已过期。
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
    /// 这个临时会话的公开 ID。
    pub session_id: Uuid,
    /// 会话当前的生命周期状态。
    pub state: TemporarySessionState,
    /// 距离到期的剩余毫秒数。
    #[serde(with = "wire_integer")]
    pub remaining_ms: u64,
    /// 当前会话的踢出状态与进度；由 `TemporarySessionStatus::project` 按 `may_revoke`、`ephemeral`、到期时间和吊销进度计算：`Available` 可发起踢出，`InProgress` 吊销请求已发出等待确认，`Failed` 可重试，`Revoked` 设备已被踢出，`Unavailable` 当前不可用（无权限、临时模式或会话已到期）。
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
    /// 会话仍在有效期内。
    Active,
    /// 会话已到期。
    Expired,
    /// 会话已被吊销。
    Revoked,
}

/// Outcome of a request to remove a device from a mesh session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KickOutStatus {
    /// 当前没有可用的踢出操作。
    Unavailable,
    /// 可以发起踢出。
    Available,
    /// 踢出请求正在进行。
    InProgress,
    /// The current principal can retry while the session remains active.
    Failed,
    /// 设备已被踢出。
    Revoked,
}

/// Local policy reason for denying an otherwise valid mesh request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum CeilingDenialReason {
    /// 本机禁用了远程派发。
    #[error(
        "Remote dispatch is disabled on this device. Enable it and authorize a workspace in Settings."
    )]
    RemoteDispatchDisabled,
    /// 给出的工作区路径不合法。
    #[error("invalid workspace path")]
    InvalidWorkspacePath,
    /// 工作区超出了本机允许的范围。
    #[error("workspace is outside the local ceiling")]
    WorkspaceOutsideCeiling,
    /// 该操作要求沙箱环境。
    #[error("sandbox is required")]
    SandboxRequired,
    /// 本地并发数达到了上限。
    #[error("local concurrency limit reached ({limit})")]
    ConcurrencyLimitReached {
        /// 本地并发上限的数值。
        limit: usize,
    },
    /// 本地策略禁止写入。
    #[error("write access is disabled by the local ceiling")]
    WriteDenied,
    /// 本地策略禁止 shell 访问。
    #[error("shell access is disabled by the local ceiling")]
    ShellDenied,
    /// 必须使用已认证的端到端加密。
    #[error("authenticated E2EE is required")]
    E2eeRequired,
}

impl CeilingDenialReason {
    /// Serializes the denial reason using its stable wire representation.
    pub fn to_json(self) -> Result<String, serde_json::Error> {
        Ok(stringify(&serde_json::to_value(self)?))
    }
}
