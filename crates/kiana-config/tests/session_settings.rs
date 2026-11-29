use std::path::Path;

use kiana_config::settings::schema::{SettingsInput, validate_settings_schema};
use kiana_config::settings::strict::{parse_strict_settings, strict_settings_schema};
use kiana_config::settings::{
    CheckpointRetentionSettings, DoubleEscapeAction, SessionRetentionSettings, Settings,
    SettingsManager, parse_checkpoint_retention,
};
use serde_json::{Value, json};

#[test]
fn session_retention_schema() {
    let defaults = SessionRetentionSettings {
        cleanup_period_days: 30,
        max_sessions_per_project: 500,
        dry_run: true,
        trash_first: true,
        keep_named: vec![],
    };
    let legacy = SettingsManager::in_memory(Settings::default());
    assert_eq!(legacy.get_session_retention_settings(), defaults);

    let partial = json!({"sessionRetention": {"cleanupPeriodDays": 0}});
    validate_settings_schema(&partial).unwrap();
    let input: SettingsInput = serde_json::from_value(partial.clone()).unwrap();
    assert_eq!(
        input.session_retention.unwrap().cleanup_period_days,
        Some(0)
    );
    let settings: Settings = serde_json::from_value(partial).unwrap();
    let expected = SessionRetentionSettings {
        cleanup_period_days: 0,
        ..defaults
    };
    assert_eq!(settings.session_retention.as_ref(), Some(&expected));
    let manager = SettingsManager::in_memory(settings);
    assert_eq!(manager.get_session_retention_settings(), expected);

    let valid = json!({"sessionRetention": {
        "cleanupPeriodDays": u32::MAX,
        "maxSessionsPerProject": u32::MAX,
        "dryRun": false,
        "trashFirst": false,
        "keepNamed": ["release notes"]
    }});
    validate_settings_schema(&valid).unwrap();
    let settings: Settings = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(serde_json::to_value(settings).unwrap(), valid);

    for (path, retention) in [
        ("", json!([])),
        ("", Value::Null),
        ("", json!("enabled")),
        (
            ".maxSessionsPerProject",
            json!({"maxSessionsPerProject": 0}),
        ),
        (".keepNamed", json!({"keepNamed": "release notes"})),
        (".keepNamed[1]", json!({"keepNamed": ["release notes", 1]})),
        (".dryRun", json!({"dryRun": "false"})),
        (".trashFirst", json!({"trashFirst": 1})),
        (".unknown", json!({"unknown": false})),
    ] {
        assert_invalid_retention(retention, path);
    }
    for key in ["cleanupPeriodDays", "maxSessionsPerProject"] {
        for value in [
            json!(-1),
            json!(7.5),
            json!(7.0),
            json!("7"),
            json!(true),
            Value::Null,
            json!(u64::from(u32::MAX) + 1),
        ] {
            assert_invalid_retention(json!({(key): value}), &format!(".{key}"));
        }
    }
}

fn assert_invalid_retention(retention: Value, suffix: &str) {
    let path = format!("sessionRetention{suffix}");
    let error = validate_settings_schema(&json!({"sessionRetention": retention.clone()}))
        .expect_err("invalid session retention settings");
    assert_eq!(error.path, path);
    let error = serde_json::from_value::<SessionRetentionSettings>(retention).unwrap_err();
    let field_path = path.split('[').next().unwrap();
    assert!(error.to_string().contains(field_path), "{error}");
}

#[test]
fn checkpoint_retention_and_rewind_escape() {
    let defaults = CheckpointRetentionSettings {
        retention_days: 30,
        max_bytes: 1_073_741_824,
        max_checkpoints_per_session: 100,
    };
    let manager = SettingsManager::in_memory(Settings::default());
    assert_eq!(manager.get_double_escape_action(), DoubleEscapeAction::Tree);
    assert_eq!(parse_checkpoint_retention(None).unwrap(), defaults);
    for continuity in [
        json!(true),
        json!({"checkpoints": false, "extension": true}),
    ] {
        validate_settings_schema(&json!({"continuity": continuity})).unwrap();
        assert_eq!(
            parse_checkpoint_retention(Some(&continuity)).unwrap(),
            defaults
        );
    }
    let partial = json!({"checkpointRetention": {"retentionDays": 7}});
    assert_eq!(
        parse_checkpoint_retention(Some(&partial)).unwrap(),
        CheckpointRetentionSettings {
            retention_days: 7,
            ..defaults
        }
    );

    let continuity = json!({"checkpointRetention": {
        "retentionDays": 0,
        "maxBytes": u64::MAX,
        "maxCheckpointsPerSession": 0,
    }});
    validate_settings_schema(&json!({"continuity": continuity})).unwrap();
    let settings = parse_checkpoint_retention(Some(&continuity)).unwrap();
    assert_eq!(settings.retention_days, 0);
    assert_eq!(settings.max_bytes, u64::MAX);
    assert_eq!(settings.max_checkpoints_per_session, 0);

    for (suffix, retention) in [
        ("", json!([])),
        ("", json!(false)),
        ("", Value::Null),
        (".retentionDays", json!({"retentionDays": -1})),
        (
            ".retentionDays",
            json!({"retentionDays": u64::from(u32::MAX) + 1}),
        ),
        (".maxBytes", json!({"maxBytes": 0})),
        (".maxBytes", json!({"maxBytes": 1.0})),
        (".maxBytes", json!({"maxBytes": "1024"})),
        (
            ".maxCheckpointsPerSession",
            json!({"maxCheckpointsPerSession": true}),
        ),
        (
            ".maxCheckpointsPerSession",
            json!({"maxCheckpointsPerSession": u64::from(u32::MAX) + 1}),
        ),
    ] {
        let continuity = json!({"checkpointRetention": retention});
        let path = format!("continuity.checkpointRetention{suffix}");
        let error = parse_checkpoint_retention(Some(&continuity)).unwrap_err();
        assert_eq!(error.path, path);
        let error = validate_settings_schema(&json!({"continuity": continuity})).unwrap_err();
        assert_eq!(error.path, path);
    }

    for (name, action) in [
        ("fork", DoubleEscapeAction::Fork),
        ("tree", DoubleEscapeAction::Tree),
        ("none", DoubleEscapeAction::None),
        ("rewind", DoubleEscapeAction::Rewind),
    ] {
        let value = json!({"doubleEscapeAction": name});
        validate_settings_schema(&value).unwrap();
        let settings: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.double_escape_action, Some(action));
    }
    let error = validate_settings_schema(&json!({"doubleEscapeAction": "unknown"})).unwrap_err();
    assert_eq!(error.path, "doubleEscapeAction");
}

#[test]
fn new_settings_keys_are_accepted_by_strict_policy() {
    let file = Path::new("managed-settings.json");
    let schema = strict_settings_schema();
    let (_, diagnostics) = parse_strict_settings(
        file,
        r#"{
            "doubleEscapeAction": "rewind",
            "sessionRetention": {"cleanupPeriodDays": 0, "maxSessionsPerProject": 500},
            "continuity": {"checkpointRetention": {"retentionDays": 7}, "extension": true},
            "telemetry": {"logs": {"bridge": true}},
            "updates": {"check": false}
        }"#,
        &schema,
    )
    .unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let (_, diagnostics) = parse_strict_settings(
        file,
        r#"{
            "checkpointRetention": {},
            "sessionRetention": {"unexpected": true},
            "continuity": {"checkpointRetention": {"maxBytes": 0}}
        }"#,
        &schema,
    )
    .unwrap();
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.key_path.as_str())
            .collect::<Vec<_>>(),
        [
            "checkpointRetention",
            "sessionRetention.unexpected",
            "continuity.checkpointRetention.maxBytes"
        ]
    );
}
