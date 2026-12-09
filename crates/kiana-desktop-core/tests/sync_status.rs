use kiana_config::cloud_sync::{DeviceSyncConfig, SharingScope};
use kiana_config::config_sync_engine::{
    ConfigMergeOutcome, ConfigSyncEnvelope, ConfigSyncPlan, MachineLocalSettings,
    PortableAccountSettings, merge_portable_cas, split_settings_layers,
};
use kiana_desktop_core::sync_status::{
    ConfigSyncState, DevicePairingApproval, MeshStatusSnapshot, SessionRevocation, TemporarySession,
};
use serde_json::{Value, json};
use uuid::Uuid;

const NOW_MS: u64 = 1_800_000_000_000;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn envelope(revision: u64, base_revision: u64, payload: Value) -> ConfigSyncEnvelope {
    ConfigSyncEnvelope {
        revision,
        base_revision,
        updated_at_ms: NOW_MS,
        origin_device_id: "private-origin-canary".into(),
        payload: PortableAccountSettings::from_value(payload).unwrap(),
    }
}

fn config(device: &MachineLocalSettings) -> ConfigSyncState<'_> {
    ConfigSyncState {
        plan: ConfigSyncPlan::default(),
        policy: DeviceSyncConfig::default(),
        trusted: false,
        account: None,
        device,
        last_merge: None,
    }
}

fn project(
    config: ConfigSyncState<'_>,
    pairing: DevicePairingApproval,
    sessions: &[TemporarySession],
    now_ms: u64,
) -> (Value, String) {
    let body = MeshStatusSnapshot::project(config, pairing, sessions, now_ms)
        .to_json()
        .unwrap();
    (kiana_json::parse(&body).unwrap(), body)
}

#[test]
fn empty_snapshot_reports_private_device_and_idle_pairing() {
    let device = MachineLocalSettings::default();
    let (wire, _) = project(config(&device), DevicePairingApproval::Idle, &[], NOW_MS);

    assert_eq!(
        wire,
        json!({
            "configSync": {
                "sharingScope": "private_device",
                "offline": false,
                "canPullAccount": false,
                "canPublishAccount": false,
                "account": null,
                "device": {"topLevelFields": 0},
                "lastMerge": null,
            },
            "pairingApproval": "idle",
            "temporarySessions": [],
            "ephemeral": false,
        })
    );
}

#[test]
fn config_layers_and_cas_outcomes_include_metadata_without_payloads() {
    let settings = json!({
        "theme": "dark-theme-canary",
        "prompt": "unmarkedCredentialCanary",
        "ui": {"locale": "zh-CN", "editorBinary": "/opt/private-editor-canary/bin"},
        "credentials": {"token": "secret-value-canary"},
        "/private-setting-key-canary": r"C:\Users\local-path-canary\settings",
    });
    let (payload, device) = split_settings_layers(&settings);
    let previous = envelope(
        1,
        0,
        json!({"theme": "rollback-theme-canary", "ui": {"locale": "en-US"}}),
    );
    let current = ConfigSyncEnvelope {
        payload,
        ..envelope(2, 1, json!({}))
    };
    let applied = merge_portable_cas(Some(&previous), &current).unwrap();
    let (wire, raw) = project(
        ConfigSyncState {
            account: Some(&previous),
            last_merge: Some(&applied),
            ..config(&device)
        },
        DevicePairingApproval::Idle,
        &[],
        NOW_MS,
    );
    assert_eq!(
        wire["configSync"]["account"],
        json!({"revision": 2, "updatedAtMs": NOW_MS, "topLevelFields": 3})
    );
    assert_eq!(wire["configSync"]["device"], json!({"topLevelFields": 3}));
    assert_eq!(
        wire["configSync"]["lastMerge"],
        json!({"state": "applied", "revision": 2, "rollbackAvailable": true})
    );
    for private_data in [
        "dark-theme-canary",
        "unmarkedCredentialCanary",
        "private-editor-canary",
        "credentials",
        "secret-value-canary",
        "private-setting-key-canary",
        "local-path-canary",
        "private-origin-canary",
        "rollback-theme-canary",
    ] {
        assert!(!raw.contains(private_data), "leaked {private_data}: {raw}");
    }

    let competing = envelope(3, 1, json!({"theme": "competing-theme-canary"}));
    let mut conflict = merge_portable_cas(Some(&current), &competing).unwrap();
    let ConfigMergeOutcome::Conflict(ref mut details) = conflict else {
        panic!("expected conflict");
    };
    assert_eq!(details.fields.len(), 3);
    // Defensive fixture for a conflict assembled by a caller of the public API.
    details.fields.push("/private-conflict-field-canary".into());
    let unchanged = merge_portable_cas(Some(&current), &current).unwrap();
    for (outcome, expected) in [
        (
            &conflict,
            json!({"state": "conflict", "currentRevision": 2, "expectedRevision": 1,
                "incomingRevision": 3, "changedFieldCount": 4, "rollbackAvailable": true}),
        ),
        (&unchanged, json!({"state": "unchanged"})),
    ] {
        let (wire, raw) = project(
            ConfigSyncState {
                account: Some(&current),
                last_merge: Some(outcome),
                ..config(&device)
            },
            DevicePairingApproval::Idle,
            &[],
            NOW_MS,
        );
        assert_eq!(wire["configSync"]["account"]["revision"], 2);
        assert_eq!(wire["configSync"]["lastMerge"], expected);
        for private_data in [
            "private-conflict-field-canary",
            "competing-theme-canary",
            "unmarkedCredentialCanary",
        ] {
            assert!(!raw.contains(private_data), "leaked {private_data}: {raw}");
        }
    }
}

#[test]
fn sync_availability_matches_the_engine_across_policy_and_session_modes() {
    use SharingScope::{AccountSync, EphemeralOnly, PrivateDevice, TeamShared};

    let directory = tempfile::tempdir().unwrap();
    let device = MachineLocalSettings::default();
    let account = envelope(1, 0, json!({}));
    for (scope, trusted, offline, ephemeral, can_pull, can_publish) in [
        (AccountSync, true, false, false, true, true),
        (AccountSync, true, false, true, true, false),
        (AccountSync, true, true, false, false, false),
        (AccountSync, false, false, false, false, false),
        (PrivateDevice, true, false, false, false, false),
        (TeamShared, true, false, false, false, false),
        (EphemeralOnly, true, false, false, false, false),
    ] {
        let plan = ConfigSyncPlan { offline, ephemeral };
        let policy = DeviceSyncConfig {
            sharing_scope: scope,
            ..DeviceSyncConfig::default()
        };
        let mut fetched = false;
        plan.pull_account(directory.path(), &policy, trusted, || {
            fetched = true;
            Ok(None)
        })
        .unwrap();
        assert_eq!(fetched, can_pull);
        assert_eq!(
            plan.outbound_json(&policy, trusted, &account)
                .unwrap()
                .is_some(),
            can_publish
        );
        let (wire, _) = project(
            ConfigSyncState {
                plan,
                policy,
                trusted,
                account: Some(&account),
                ..config(&device)
            },
            DevicePairingApproval::Idle,
            &[],
            NOW_MS,
        );
        assert_eq!(wire["ephemeral"], ephemeral);
        assert_eq!(wire["configSync"]["offline"], offline);
        assert_eq!(wire["configSync"]["canPullAccount"], can_pull);
        assert_eq!(wire["configSync"]["canPublishAccount"], can_publish);
    }
}

#[test]
fn pairing_projects_approval_and_expiry_at_the_exact_deadline() {
    use DevicePairingApproval::{Approved, Authorizing, Denied, Expired, Pending};

    let device = MachineLocalSettings::default();
    let expires_at_ms = NOW_MS + 1;
    for (approval, now_ms, expected) in [
        (Pending { expires_at_ms }, NOW_MS, "pending"),
        (Pending { expires_at_ms }, NOW_MS + 1, "expired"),
        (Authorizing { expires_at_ms }, NOW_MS, "authorizing"),
        (Authorizing { expires_at_ms }, NOW_MS + 1, "expired"),
        (Approved, NOW_MS + 1, "approved"),
        (Denied, NOW_MS + 1, "denied"),
        (Expired, NOW_MS, "expired"),
    ] {
        let (wire, _) = project(config(&device), approval, &[], now_ms);
        assert_eq!(wire["pairingApproval"], expected);
    }
}

#[test]
fn temporary_sessions_show_countdown_and_kick_out_progress() {
    let device = MachineLocalSettings::default();
    let id = Uuid::from_u128(1);
    let expires_at_ms = NOW_MS + 10;
    for (revocation, now_ms, state, remaining_ms, kick_out) in [
        (SessionRevocation::None, NOW_MS, "active", 10, "available"),
        (
            SessionRevocation::Pending,
            NOW_MS + 9,
            "active",
            1,
            "in_progress",
        ),
        (SessionRevocation::Failed, NOW_MS + 9, "active", 1, "failed"),
        (
            SessionRevocation::Confirmed,
            NOW_MS + 9,
            "revoked",
            0,
            "revoked",
        ),
        (
            SessionRevocation::None,
            expires_at_ms,
            "expired",
            0,
            "unavailable",
        ),
        (
            SessionRevocation::Failed,
            expires_at_ms + 1,
            "expired",
            0,
            "unavailable",
        ),
        (
            SessionRevocation::Confirmed,
            expires_at_ms + 1,
            "revoked",
            0,
            "revoked",
        ),
    ] {
        let temporary = TemporarySession {
            id,
            expires_at_ms,
            may_revoke: true,
            revocation,
        };
        let (wire, _) = project(
            config(&device),
            DevicePairingApproval::Idle,
            &[temporary],
            now_ms,
        );
        assert_eq!(
            wire["temporarySessions"],
            json!([{"sessionId": id.to_string(), "state": state, "remainingMs": remaining_ms,
                "kickOut": kick_out}])
        );
    }
}

#[test]
fn temporary_sessions_require_authority_to_kick_out_or_retry() {
    let device = MachineLocalSettings::default();
    for (ephemeral, may_revoke) in [(false, false), (true, true), (true, false)] {
        let sessions = [SessionRevocation::None, SessionRevocation::Failed].map(|revocation| {
            TemporarySession {
                id: Uuid::from_u128(match revocation {
                    SessionRevocation::None => 1,
                    _ => 2,
                }),
                expires_at_ms: NOW_MS + 1,
                may_revoke,
                revocation,
            }
        });
        let (wire, _) = project(
            ConfigSyncState {
                plan: ConfigSyncPlan {
                    ephemeral,
                    ..ConfigSyncPlan::default()
                },
                ..config(&device)
            },
            DevicePairingApproval::Idle,
            &sessions,
            NOW_MS,
        );
        let sessions = wire["temporarySessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        for session in sessions {
            assert_eq!(session["state"], "active");
            assert_eq!(session["remainingMs"], 1);
            assert_eq!(session["kickOut"], "unavailable");
        }
    }
}

#[test]
fn browser_wire_preserves_large_revisions_and_remaining_time() {
    let device = MachineLocalSettings::default();
    let current = envelope(MAX_SAFE_INTEGER, 0, json!({}));
    let competing = envelope(MAX_SAFE_INTEGER + 2, MAX_SAFE_INTEGER + 1, json!({}));
    let conflict = merge_portable_cas(Some(&current), &competing).unwrap();
    let session = TemporarySession {
        id: Uuid::from_u128(1),
        expires_at_ms: u64::MAX,
        may_revoke: false,
        revocation: SessionRevocation::None,
    };
    let (wire, _) = project(
        ConfigSyncState {
            account: Some(&current),
            last_merge: Some(&conflict),
            ..config(&device)
        },
        DevicePairingApproval::Idle,
        &[session],
        0,
    );
    assert_eq!(wire["configSync"]["account"]["revision"], MAX_SAFE_INTEGER);
    assert_eq!(
        wire["configSync"]["lastMerge"],
        json!({"state": "conflict", "currentRevision": MAX_SAFE_INTEGER,
            "expectedRevision": "9007199254740992", "incomingRevision": "9007199254740993",
            "changedFieldCount": 0, "rollbackAvailable": true})
    );
    assert_eq!(
        wire["temporarySessions"][0]["remainingMs"],
        "18446744073709551615"
    );
}
