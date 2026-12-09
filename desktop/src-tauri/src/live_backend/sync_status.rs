//! Desktop synchronization status read from host settings and local mesh state.

use std::path::{Path, PathBuf};

use kiana_desktop_core::sync_status::{ConfigSyncState, DevicePairingApproval, MeshStatusSnapshot};
use kiana_session_core::session_manager::get_default_session_dir_path;
use serde_json::{Map, Value, json};

use super::env_path;

pub(super) fn agent_dir(workspace: &Path) -> Option<PathBuf> {
    let configured = env_path("KIANA_CODING_AGENT_DIR").or_else(|| {
        env_path("HOME")
            .or_else(|| env_path("USERPROFILE"))
            .map(|home| home.join(".kiana").join("agent"))
    })?;
    // The shared resolver computes <agent>/sessions/<workspace> without touching disk.
    // Its agent path normalization matches the host, including relative paths and file URLs.
    let session_dir =
        get_default_session_dir_path(&workspace.to_string_lossy(), &configured.to_string_lossy());
    let dir = Path::new(&session_dir).parent()?.parent()?;
    dir.is_absolute().then(|| dir.to_path_buf())
}

/// Reads the two configuration layers and returns only renderer-safe sync status.
pub fn sync_status_from_local_settings(agent_dir: Option<&Path>, offline: bool) -> Value {
    let (local, recent_error) = match agent_dir {
        Some(dir) => project_local(dir, offline),
        None => (None, Some("local_settings_unavailable")),
    };
    let health = match (agent_dir, recent_error, offline) {
        (None, _, _) => "unavailable",
        (_, Some(_), _) => "degraded",
        (_, None, true) => "offline",
        (_, None, false) => "local_only",
    };
    json!({
        "health": health,
        "local": local,
        // The local desktop host does not expose an authenticated Mesh peer or an offline queue.
        "remote": null,
        "offlineQueue": { "state": "unavailable", "pending": null },
        "recentError": recent_error,
    })
}

fn project_local(
    agent_dir: &Path,
    offline: bool,
) -> (Option<MeshStatusSnapshot>, Option<&'static str>) {
    let empty_device = Default::default();
    let mut config = ConfigSyncState {
        plan: Default::default(),
        policy: Default::default(),
        // Authentication of the local sidecar does not authenticate a sync peer.
        trusted: false,
        account: None,
        device: &empty_device,
        last_merge: None,
    };
    config.plan.offline = offline;

    let Ok(device) = config.plan.load_device(agent_dir) else {
        return (None, Some("invalid_device_settings"));
    };
    config.device = &device;
    let policy = ["sharingScope", "telemetryPrivacyTier"]
        .into_iter()
        .filter_map(|key| {
            device
                .as_object()
                .get(key)
                .map(|value| (key.into(), value.clone()))
        })
        .collect::<Map<_, _>>();
    let Ok(policy) = serde_json::from_value(Value::Object(policy)) else {
        return (None, Some("invalid_device_policy"));
    };
    config.policy = policy;

    let account = config.plan.load_account(agent_dir);
    config.account = account.as_ref().ok().and_then(Option::as_ref);
    let recent_error = account.is_err().then_some("invalid_account_settings");
    let local = MeshStatusSnapshot::project(config, DevicePairingApproval::Idle, &[], 0);
    (Some(local), recent_error)
}
