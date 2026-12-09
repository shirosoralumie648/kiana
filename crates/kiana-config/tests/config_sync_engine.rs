use std::fs;
use std::path::Path;
use std::sync::Barrier;
use std::thread;

use kiana_config::cloud_sync::{DeviceSyncConfig, SharingScope};
use kiana_config::config_sync_engine::{
    ACCOUNT_SETTINGS_FILE, ConfigMergeOutcome, ConfigSyncEnvelope, ConfigSyncPlan,
    DEVICE_SETTINGS_FILE, MachineLocalSettings, PortableAccountSettings, merge_effective_settings,
    merge_portable_cas, split_settings_layers,
};
use kiana_json::js_object::stringify;
use serde_json::{Value, json};

const ACCOUNT_LOCK_FILE: &str = "account-settings.json.lockfile";

fn account_sync() -> DeviceSyncConfig {
    DeviceSyncConfig {
        sharing_scope: SharingScope::AccountSync,
        ..DeviceSyncConfig::default()
    }
}

fn envelope(revision: u64, base_revision: u64, payload: Value) -> ConfigSyncEnvelope {
    ConfigSyncEnvelope {
        revision,
        base_revision,
        updated_at_ms: 1_800_000_000_000,
        origin_device_id: "device-a".into(),
        payload: PortableAccountSettings::from_value(payload).unwrap(),
    }
}

fn directory_entries(directory: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn split_keeps_allowed_nested_preferences_and_local_siblings() {
    let settings = json!({
        "defaultProvider": "anthropic",
        "defaultModel": "claude-sonnet-4-6",
        "defaultThinkingLevel": "high",
        "theme": "night",
        "telemetryPrivacyTier": "diagnostics",
        "mcpToggles": {"search": true, "notes": false},
        "ui": {"locale": "zh-CN", "editorBinary": "/opt/tools/edit"},
        "markdown": {"codeBlockIndent": "  ", "cachePath": "/tmp/markdown"},
        "shellPath": "/usr/bin/bash",
        "httpProxy": "http://user:pass@localhost:8080",
        "toolchain": {"npm": "/opt/node/bin/npm"},
        "remoteControlCeiling": {"write": false},
        "permissions": {"enabledMcpjsonServers": ["private-project-server"]}
    });
    let (portable, local) = split_settings_layers(&settings);
    assert_eq!(
        portable.as_object(),
        json!({
            "defaultProvider": "anthropic",
            "defaultModel": "claude-sonnet-4-6",
            "defaultThinkingLevel": "high",
            "theme": "night",
            "telemetryPrivacyTier": "diagnostics",
            "mcpToggles": {"search": true, "notes": false},
            "ui": {"locale": "zh-CN"},
            "markdown": {"codeBlockIndent": "  "}
        })
        .as_object()
        .unwrap()
    );
    assert_eq!(
        local.as_object(),
        json!({
            "ui": {"editorBinary": "/opt/tools/edit"},
            "markdown": {"cachePath": "/tmp/markdown"},
            "shellPath": "/usr/bin/bash",
            "httpProxy": "http://user:pass@localhost:8080",
            "toolchain": {"npm": "/opt/node/bin/npm"},
            "remoteControlCeiling": {"write": false},
            "permissions": {"enabledMcpjsonServers": ["private-project-server"]}
        })
        .as_object()
        .unwrap()
    );
    assert_eq!(merge_effective_settings(&portable, &local), settings);

    let local = MachineLocalSettings::from_value(json!({
        "theme": null,
        "ui": {"locale": "en-US"},
        "markdown": {"cachePath": "/local/cache"},
        "mcpToggles": {"notes": true}
    }))
    .unwrap();
    let effective = merge_effective_settings(&portable, &local);
    assert!(effective.get("theme").unwrap().is_null());
    assert_eq!(effective["ui"]["locale"], "en-US");
    assert_eq!(effective["markdown"]["codeBlockIndent"], "  ");
    assert_eq!(effective["markdown"]["cachePath"], "/local/cache");
    assert_eq!(effective["mcpToggles"]["notes"], true);
}

#[test]
fn privacy_guard_keeps_paths_credentials_and_trust_out_of_the_wire() {
    let invalid_fields = [
        json!({"trust.json": {"projects": ["private-repo"]}}),
        json!({"theme": "trust.json"}),
        json!({"defaultProjectTrust": "always"}),
        json!({"credentials": {"token": "private-value"}}),
        json!({"theme": "/private/themes/theme.json"}),
        json!({"theme": r"C:\Users\local\theme.json"}),
        json!({"theme": r"\\machine\share\theme.json"}),
        json!({"theme": "file:///private/theme.json"}),
        json!({"systemPrompt": "Read (/private/worktree) before replying"}),
        json!({"defaultModel": "sk-abcdefghijklmnopqrstuv"}),
        json!({"systemPrompt": "Authorization: Bearer hidden-credential"}),
        json!({"ui": {"trust.json": {"private-repo": true}}}),
        json!({"markdown": {"codeBlockIndent": {"password": "hidden"}}}),
        json!({"mcpToggles": {"/private/server": true}}),
        json!({"mcpToggles": {"notes": {"token": "hidden"}}}),
        json!({"enabledModels": ["openai/valid-model", "/private/model"]}),
        json!({"futureSetting": true}),
    ];
    for value in invalid_fields {
        let (portable, local) = split_settings_layers(&value);
        assert!(portable.as_object().is_empty(), "{value}");
        assert_eq!(local.as_object(), value.as_object().unwrap());
        assert!(PortableAccountSettings::from_value(value.clone()).is_err());
        let incoming = stringify(&json!({
            "revision": 1,
            "base_revision": 0,
            "updated_at_ms": 1,
            "origin_device_id": "device-a",
            "payload": value
        }));
        assert!(
            ConfigSyncEnvelope::from_json(&incoming).is_err(),
            "{incoming}"
        );
        let outgoing = ConfigSyncEnvelope {
            payload: portable,
            ..envelope(1, 0, json!({}))
        };
        let encoded = outgoing.to_json().unwrap();
        assert_eq!(ConfigSyncEnvelope::from_json(&encoded).unwrap(), outgoing);
        let wire = kiana_json::parse(&encoded).unwrap();
        assert_eq!(wire["payload"], json!({}));
    }

    for origin in ["/private/device-id", "sk-abcdefghijklmnopqrstuv", ""] {
        let unsafe_origin = ConfigSyncEnvelope {
            origin_device_id: origin.into(),
            ..envelope(1, 0, json!({}))
        };
        assert!(unsafe_origin.to_json().is_err(), "{origin:?}");
    }
}

#[test]
fn account_and_device_files_are_disjoint_and_leave_trust_file_alone() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let trust_path = path.join("trust.json");
    let trust = r#"{"privateProject":"trusted"}"#;
    fs::write(&trust_path, trust).unwrap();
    let plan = ConfigSyncPlan::default();
    assert!(plan.load_account(path).unwrap().is_none());
    assert!(plan.load_device(path).unwrap().as_object().is_empty());

    let raw_settings = json!({
        "theme": "dark",
        "shellPath": "/private/bin/bash",
        "credentials": {"token": "hidden"}
    });
    let (portable, local) = split_settings_layers(&raw_settings);
    let remote = ConfigSyncEnvelope {
        payload: portable,
        ..envelope(9, 8, json!({}))
    };
    assert!(plan.write_device(path, &local).unwrap());
    assert!(matches!(
        plan.commit_account(path, &remote).unwrap(),
        ConfigMergeOutcome::Conflict(_)
    ));
    assert_eq!(
        plan.pull_account(path, &account_sync(), true, || remote.to_json().map(Some))
            .unwrap(),
        Some(ConfigMergeOutcome::Applied {
            current: remote.clone(),
            rollback: None
        })
    );

    let saved = fs::read_to_string(path.join(ACCOUNT_SETTINGS_FILE)).unwrap();
    assert_eq!(saved, remote.to_json().unwrap());
    assert_eq!(plan.load_account(path).unwrap(), Some(remote.clone()));
    let device_json = fs::read_to_string(path.join(DEVICE_SETTINGS_FILE)).unwrap();
    assert_eq!(
        device_json,
        stringify(&Value::Object(local.as_object().clone()))
    );
    assert_eq!(plan.load_device(path).unwrap(), local);
    assert_eq!(
        merge_effective_settings(&remote.payload, &local),
        raw_settings
    );
    assert_eq!(fs::read_to_string(trust_path).unwrap(), trust);
    assert_eq!(
        directory_entries(path),
        [
            ACCOUNT_SETTINGS_FILE,
            ACCOUNT_LOCK_FILE,
            DEVICE_SETTINGS_FILE,
            "trust.json"
        ]
    );
}

#[test]
fn cas_reports_sorted_fields_and_keeps_previous_snapshot_for_rollback() {
    let first = envelope(1, 0, json!({"theme": "dark", "ui": {"locale": "en-US"}}));
    let next = envelope(3, 1, json!({"theme": "light", "ui": {"locale": "en-US"}}));
    let stale = envelope(
        2,
        1,
        json!({"ui": {"locale": "zh-CN"}, "defaultModel": "other"}),
    );
    assert_eq!(
        merge_portable_cas(Some(&first), &next).unwrap(),
        ConfigMergeOutcome::Applied {
            current: next.clone(),
            rollback: Some(first.clone())
        }
    );
    assert_eq!(
        merge_portable_cas(Some(&next), &next).unwrap(),
        ConfigMergeOutcome::Unchanged
    );
    let ConfigMergeOutcome::Conflict(conflict) = merge_portable_cas(Some(&next), &stale).unwrap()
    else {
        panic!("stale writer must see a conflict");
    };
    assert_eq!(conflict.current_revision, 3);
    assert_eq!(conflict.expected_revision, 1);
    assert_eq!(conflict.incoming_revision, 2);
    assert_eq!(conflict.fields, ["defaultModel", "theme", "ui.locale"]);
    assert_eq!(conflict.rollback, Some(next.clone()));

    let restore = ConfigSyncEnvelope {
        payload: first.payload.clone(),
        ..envelope(4, 3, json!({}))
    };
    assert_eq!(
        merge_portable_cas(Some(&next), &restore).unwrap(),
        ConfigMergeOutcome::Applied {
            current: restore,
            rollback: Some(next)
        }
    );
    let invalid = envelope(2, 2, json!({}));
    assert!(merge_portable_cas(None, &invalid).is_err());
}

#[test]
fn concurrent_commits_admit_one_writer_and_allow_guarded_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let plan = ConfigSyncPlan::default();
    let initial = envelope(1, 0, json!({"theme": "initial"}));
    plan.commit_account(path, &initial).unwrap();

    let barrier = Barrier::new(2);
    let outcomes = thread::scope(|scope| {
        let barrier = &barrier;
        let plan = &plan;
        let writer = |theme: &'static str| {
            scope.spawn(move || {
                let proposal = envelope(2, 1, json!({"theme": theme}));
                barrier.wait();
                plan.commit_account(path, &proposal).unwrap()
            })
        };
        let first = writer("first");
        let second = writer("second");
        [first.join().unwrap(), second.join().unwrap()]
    });
    let (winner, loser) = match (&outcomes[0], &outcomes[1]) {
        (ConfigMergeOutcome::Applied { .. }, ConfigMergeOutcome::Conflict(_)) => {
            (&outcomes[0], &outcomes[1])
        }
        (ConfigMergeOutcome::Conflict(_), ConfigMergeOutcome::Applied { .. }) => {
            (&outcomes[1], &outcomes[0])
        }
        _ => panic!("expected exactly one successful CAS: {outcomes:?}"),
    };
    let ConfigMergeOutcome::Applied { current, rollback } = winner else {
        unreachable!();
    };
    let ConfigMergeOutcome::Conflict(conflict) = loser else {
        unreachable!();
    };
    assert_eq!(conflict.fields, ["theme"]);
    assert_eq!(conflict.rollback.as_ref(), Some(current));
    assert_eq!(rollback.as_ref(), Some(&initial));
    assert_eq!(plan.load_account(path).unwrap().as_ref(), Some(current));

    let restore = ConfigSyncEnvelope {
        payload: rollback.as_ref().unwrap().payload.clone(),
        ..envelope(current.revision + 1, current.revision, json!({}))
    };
    assert!(matches!(
        plan.commit_account(path, &restore).unwrap(),
        ConfigMergeOutcome::Applied { .. }
    ));
    assert_eq!(plan.load_account(path).unwrap(), Some(restore));
    assert_eq!(
        directory_entries(path),
        [ACCOUNT_SETTINGS_FILE, ACCOUNT_LOCK_FILE]
    );
}

#[test]
fn offline_or_unapproved_plans_never_prepare_outbound_or_invoke_pull() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let update = envelope(1, 0, json!({"theme": "dark"}));
    let standard = ConfigSyncPlan::default();
    let offline = ConfigSyncPlan {
        offline: true,
        ephemeral: false,
    };
    for (plan, sharing_scope, trusted) in [
        (&offline, SharingScope::AccountSync, true),
        (&standard, SharingScope::PrivateDevice, true),
        (&standard, SharingScope::TeamShared, true),
        (&standard, SharingScope::EphemeralOnly, true),
        (&standard, SharingScope::AccountSync, false),
    ] {
        let policy = DeviceSyncConfig {
            sharing_scope,
            ..DeviceSyncConfig::default()
        };
        assert!(
            plan.outbound_json(&policy, trusted, &update)
                .unwrap()
                .is_none()
        );
        assert!(
            plan.pull_account(path, &policy, trusted, || panic!("unexpected network call"))
                .unwrap()
                .is_none()
        );
    }
    assert!(directory_entries(path).is_empty());
    assert_eq!(
        standard
            .outbound_json(&account_sync(), true, &update)
            .unwrap(),
        Some(update.to_json().unwrap())
    );
}

#[test]
fn ephemeral_pull_is_read_only_with_existing_or_missing_directory() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let existing = envelope(1, 0, json!({"theme": "dark"}));
    let changed = envelope(2, 1, json!({"theme": "light"}));
    let local = MachineLocalSettings::from_value(json!({"shellPath": "/bin/bash"})).unwrap();
    let standard = ConfigSyncPlan::default();
    standard.commit_account(path, &existing).unwrap();
    standard.write_device(path, &local).unwrap();
    let original_account = fs::read(path.join(ACCOUNT_SETTINGS_FILE)).unwrap();
    let original_device = fs::read(path.join(DEVICE_SETTINGS_FILE)).unwrap();
    let original_entries = directory_entries(path);

    let ephemeral = ConfigSyncPlan {
        offline: false,
        ephemeral: true,
    };
    let policy = account_sync();
    assert!(
        ephemeral
            .outbound_json(&policy, true, &changed)
            .unwrap()
            .is_none()
    );
    let result = ephemeral
        .pull_account(path, &policy, true, || changed.to_json().map(Some))
        .unwrap();
    assert_eq!(
        result,
        Some(ConfigMergeOutcome::Applied {
            current: changed.clone(),
            rollback: Some(existing)
        })
    );
    assert!(
        !ephemeral
            .write_device(path, &MachineLocalSettings::default())
            .unwrap()
    );
    assert_eq!(
        fs::read(path.join(ACCOUNT_SETTINGS_FILE)).unwrap(),
        original_account
    );
    assert_eq!(
        fs::read(path.join(DEVICE_SETTINGS_FILE)).unwrap(),
        original_device
    );
    assert_eq!(directory_entries(path), original_entries);

    let missing = path.join("uncreated");
    let first = envelope(9, 8, json!({"theme": "light"}));
    assert_eq!(
        ephemeral
            .pull_account(&missing, &policy, true, || first.to_json().map(Some))
            .unwrap(),
        Some(ConfigMergeOutcome::Applied {
            current: first,
            rollback: None
        })
    );
    assert!(!ephemeral.write_device(&missing, &local).unwrap());
    assert!(!missing.exists());
}

#[test]
fn kiana_json_round_trips_exact_revisions_and_stable_bytes() {
    let regular = envelope(
        1,
        0,
        json!({"theme": "夜间", "mcpToggles": {"notes": false}, "fontSize": 12.345678901234567}),
    );
    let encoded = regular.to_json().unwrap();
    let parsed = kiana_json::parse(&encoded).unwrap();
    assert_eq!(parsed["revision"], 1);
    assert_eq!(parsed["base_revision"], 0);
    assert_eq!(parsed["payload"]["theme"], "夜间");
    assert_eq!(encoded, stringify(&parsed));
    assert_eq!(ConfigSyncEnvelope::from_json(&encoded).unwrap(), regular);

    let large = ConfigSyncEnvelope {
        updated_at_ms: u64::MAX,
        ..envelope(u64::MAX, u64::MAX - 1, json!({}))
    };
    let encoded = large.to_json().unwrap();
    let parsed = kiana_json::parse(&encoded).unwrap();
    assert_eq!(parsed["revision"], u64::MAX.to_string());
    assert_eq!(parsed["base_revision"], (u64::MAX - 1).to_string());
    assert_eq!(parsed["updated_at_ms"], u64::MAX.to_string());
    let decoded = ConfigSyncEnvelope::from_json(&encoded).unwrap();
    assert_eq!(decoded, large);
    assert_eq!(decoded.to_json().unwrap(), encoded);
    let imprecise = encoded.replace("\"18446744073709551615\"", "18446744073709551615");
    assert!(ConfigSyncEnvelope::from_json(&imprecise).is_err());
}

#[cfg(unix)]
#[test]
fn layer_files_cannot_point_at_the_local_trust_store() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let trust = path.join("trust.json");
    let bytes = r#"{"defaultProjectTrust":"trusted"}"#;
    fs::write(&trust, bytes).unwrap();
    symlink(&trust, path.join(DEVICE_SETTINGS_FILE)).unwrap();
    symlink(&trust, path.join(ACCOUNT_SETTINGS_FILE)).unwrap();
    let plan = ConfigSyncPlan::default();
    assert!(plan.load_device(path).is_err());
    assert!(plan.load_account(path).is_err());
    assert!(
        plan.write_device(path, &MachineLocalSettings::default())
            .is_err()
    );
    assert!(
        plan.commit_account(path, &envelope(1, 0, json!({})))
            .is_err()
    );
    assert_eq!(fs::read_to_string(trust).unwrap(), bytes);
    assert_eq!(
        directory_entries(path),
        [
            ACCOUNT_SETTINGS_FILE,
            ACCOUNT_LOCK_FILE,
            DEVICE_SETTINGS_FILE,
            "trust.json"
        ]
    );
}

#[test]
fn persisted_cas_treats_an_integral_float_as_the_same_canonical_replay() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let plan = ConfigSyncPlan::default();
    let first = envelope(1, 0, json!({"fontSize": 12.0, "editorPaddingX": -0.0}));
    assert!(matches!(
        plan.commit_account(path, &first).unwrap(),
        ConfigMergeOutcome::Applied { .. }
    ));
    assert_eq!(
        plan.commit_account(path, &first).unwrap(),
        ConfigMergeOutcome::Unchanged
    );
}

#[test]
fn failed_atomic_writes_leave_only_the_stable_lock_and_targets() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    fs::create_dir(path.join(ACCOUNT_SETTINGS_FILE)).unwrap();
    fs::create_dir(path.join(DEVICE_SETTINGS_FILE)).unwrap();
    let plan = ConfigSyncPlan::default();
    assert!(
        plan.commit_account(path, &envelope(1, 0, json!({})))
            .is_err()
    );
    assert!(
        plan.write_device(path, &MachineLocalSettings::default())
            .is_err()
    );
    assert_eq!(
        directory_entries(path),
        [
            ACCOUNT_SETTINGS_FILE,
            ACCOUNT_LOCK_FILE,
            DEVICE_SETTINGS_FILE
        ]
    );
    assert!(path.join(ACCOUNT_SETTINGS_FILE).is_dir());
    assert!(path.join(DEVICE_SETTINGS_FILE).is_dir());
}
