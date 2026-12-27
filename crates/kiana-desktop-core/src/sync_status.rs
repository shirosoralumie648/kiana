//! Read-only Mesh status for the desktop renderer.
//!
//! The JSON contract carries configuration metadata, pairing state and temporary
//! session status. It omits setting names and values, origin IDs, pairing codes,
//! credentials, and raw errors. A host must recheck authorization before taking action.

use kiana_config::config_sync_engine::{
    ConfigMergeOutcome, ConfigSyncEnvelope, ConfigSyncPlan, MachineLocalSettings,
};
use kiana_protocol::mesh_sync::policy::{DeviceSyncConfig, SharingScope};
pub use kiana_protocol::mesh_sync::status::{
    AccountConfigStatus, ConfigMergeStatus, ConfigSyncSnapshot, DeviceConfigStatus,
    DevicePairingApproval, DevicePairingStatus, KickOutStatus, MeshStatusSnapshot,
    SessionRevocation, TemporarySession, TemporarySessionState, TemporarySessionStatus,
};

/// Configuration state from the sync engine at the time of projection.
pub struct ConfigSyncState<'a> {
    /// 同步引擎给出的同步计划。
    pub plan: ConfigSyncPlan,
    /// 设备级同步配置。
    pub policy: DeviceSyncConfig,
    /// Whether the selected peer is authenticated and trusted.
    pub trusted: bool,
    /// 当前账户的配置信封；尚未同步时为 `None`。
    pub account: Option<&'a ConfigSyncEnvelope>,
    /// 本机设置。
    pub device: &'a MachineLocalSettings,
    /// The outcome for the current account state, when available.
    pub last_merge: Option<&'a ConfigMergeOutcome>,
}

impl From<ConfigSyncState<'_>> for (ConfigSyncSnapshot, bool) {
    fn from(state: ConfigSyncState<'_>) -> Self {
        let account = match state.last_merge {
            Some(ConfigMergeOutcome::Applied { current, .. }) => Some(current),
            _ => state.account,
        };
        // Mirrors ConfigSyncPlan's transport policy without fetching or encoding a payload.
        let can_pull_account = !state.plan.offline
            && state.trusted
            && state.policy.sharing_scope == SharingScope::AccountSync;
        let config = ConfigSyncSnapshot {
            sharing_scope: state.policy.sharing_scope,
            offline: state.plan.offline,
            can_pull_account,
            can_publish_account: can_pull_account && !state.plan.ephemeral,
            account: account.map(|account| AccountConfigStatus {
                revision: account.revision,
                updated_at_ms: account.updated_at_ms,
                top_level_fields: account.payload.as_object().len(),
            }),
            device: DeviceConfigStatus {
                top_level_fields: state.device.as_object().len(),
            },
            last_merge: state.last_merge.map(ConfigMergeStatus::from),
        };
        (config, state.plan.ephemeral)
    }
}
