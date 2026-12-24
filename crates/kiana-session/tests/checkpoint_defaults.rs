use crate::common;

use common::run;
use kiana_config::settings::SettingsManager;
use kiana_session::checkpoint::{CheckpointManager, CheckpointOptions};
use kiana_session::continuity::{CheckpointRetentionSettings, ContinuityOptions};
use kiana_session::sdk::{
    CreateAgentSessionError, CreateAgentSessionOptions, create_agent_session,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use std::path::Path;

fn options(root: &Path, settings: Value) -> CreateAgentSessionOptions {
    let cwd = root.join("workspace");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_str().unwrap();
    CreateAgentSessionOptions {
        agent_dir: Some(root.join("agent").to_str().unwrap().to_owned()),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(
            serde_json::from_value(settings).unwrap(),
        )),
        ..Default::default()
    }
}

#[tokio::test]
async fn interactive_default_enables_only_checkpoints() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("continuity");
        let mut opts = options(root.path(), json!({}));
        opts.continuity_default = Some(ContinuityOptions::checkpoints_only(&state));
        let session = create_agent_session(opts).await.unwrap().session;
        assert!(session.continuity_enabled());
        assert!(session.background_task_manager().is_none());
        assert!(session.durable_work_store().is_none());
        let manager = session.checkpoint_manager().unwrap();
        assert_eq!(manager.state_dir(), state.join("checkpoints"));
        manager
            .ensure_checkpoint(root.path().join("workspace"), "first")
            .unwrap();
        assert!(state.join("checkpoints").is_dir());
        for name in ["executions", "background", "work", "acceptance"] {
            assert!(!state.join(name).exists(), "{name}");
        }
    })
    .await;
}

#[tokio::test]
async fn interactive_default_respects_explicit_settings_and_options() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let default_state = root.path().join("default");
        let explicit_state = root.path().join("explicit");
        for (settings, enabled) in [
            (json!({"continuity": false}), false),
            (json!({"continuity": {"dir": explicit_state, "checkpoints": false, "futureSetting": {"value": true}}}), true),
        ] {
            let mut opts = options(root.path(), settings);
            opts.continuity_default = Some(ContinuityOptions::checkpoints_only(&default_state));
            let session = create_agent_session(opts).await.unwrap().session;
            assert_eq!(session.continuity_enabled(), enabled);
            assert!(session.checkpoint_manager().is_none());
        }
        let mut opts = options(root.path(), json!({"continuity": false}));
        opts.continuity_default = Some(ContinuityOptions::checkpoints_only(&default_state));
        opts.continuity = Some(ContinuityOptions::checkpoints_only(&explicit_state));
        let session = create_agent_session(opts).await.unwrap().session;
        assert_eq!(
            session.checkpoint_manager().unwrap().state_dir(),
            explicit_state.join("checkpoints")
        );
        let session = create_agent_session(options(root.path(), json!({})))
            .await
            .unwrap()
            .session;
        assert!(!session.continuity_enabled());
    })
    .await;
}

#[test]
fn checkpoint_retention_rejects_invalid_values_and_accepts_unknown_keys() {
    let parse = |value: &Value| CheckpointRetentionSettings::from_settings(Some(value));
    let defaults = CheckpointRetentionSettings {
        retention_days: 30,
        max_bytes: 1_073_741_824,
        max_checkpoints_per_session: 100,
    };
    assert_eq!(parse(&json!(true)).unwrap(), defaults);
    assert_eq!(parse(&json!({"checkpoints": false})).unwrap(), defaults);
    assert_eq!(
        parse(&json!({"checkpointRetention": {
            "retentionDays": 0,
            "maxBytes": 1,
            "maxCheckpointsPerSession": 0,
            "unknown": []
        }}))
        .unwrap(),
        CheckpointRetentionSettings {
            retention_days: 0,
            max_bytes: 1,
            max_checkpoints_per_session: 0,
        }
    );
    for invalid in [
        json!(null),
        json!({"retentionDays": -1}),
        json!({"retentionDays": u64::MAX}),
        json!({"maxBytes": 0}),
        json!({"maxBytes": "1024"}),
        json!({"maxCheckpointsPerSession": 2.5}),
        json!({"maxCheckpointsPerSession": false}),
    ] {
        assert!(parse(&json!({"checkpointRetention": invalid})).is_err());
    }
}

#[tokio::test]
async fn invalid_checkpoint_retention_rejects_sdk_creation() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let opts = options(root.path(), json!({"continuity": {"checkpointRetention": {"maxBytes": 0}}}));
        assert!(matches!(
            create_agent_session(opts).await,
            Err(CreateAgentSessionError::Other(message)) if message.contains("continuity.checkpointRetention.maxBytes")
        ));
    })
    .await;
}

#[tokio::test]
async fn retention_days_zero_disables_prune_and_max_bytes_reaches_startup_prune() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("continuity");
        let active = root.path().join("workspace");
        let orphan = root.path().join("deleted");
        for path in [&active, &orphan] {
            std::fs::create_dir_all(path).unwrap();
            std::fs::write(path.join("file"), "saved").unwrap();
        }
        let manager =
            CheckpointManager::new(state.join("checkpoints"), CheckpointOptions::default());
        manager.ensure_checkpoint(&active, "active").unwrap();
        manager.ensure_checkpoint(&orphan, "orphan").unwrap();
        std::fs::remove_dir_all(&orphan).unwrap();
        let project_count = || {
            std::fs::read_dir(manager.state_dir().join("projects"))
                .unwrap()
                .count()
        };
        for (days, remaining) in [(0, 2), (30, 1)] {
            let settings = json!({"continuity": {
                "enabled": false,
                "checkpoints": true,
                "dir": state,
                "checkpointRetention": {"retentionDays": days, "maxBytes": 1}
            }});
            create_agent_session(options(root.path(), settings))
                .await
                .unwrap();
            assert_eq!(project_count(), remaining);
            assert!(manager.latest_checkpoint(&active).unwrap().is_some());
        }
    })
    .await;
}

#[tokio::test]
async fn list_checkpoints_caps_at_max_per_session() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("continuity");
        let settings = |limit| {
            json!({"continuity": {
                "enabled": false,
                "checkpoints": true,
                "dir": state,
                "checkpointRetention": {"maxCheckpointsPerSession": limit}
            }})
        };
        let session = create_agent_session(options(root.path(), settings(1)))
            .await
            .unwrap()
            .session;
        let cwd = root.path().join("workspace");
        let manager = session.checkpoint_manager().unwrap();
        for (turn, text) in [("one", "first"), ("two", "second")] {
            std::fs::write(cwd.join("file"), text).unwrap();
            manager.ensure_checkpoint(&cwd, turn).unwrap();
        }
        let all = manager.list_checkpoints(&cwd, None).unwrap();
        assert_eq!(session.list_checkpoints().unwrap(), all[..1]);
        assert_eq!(
            manager.resolve_checkpoint(&cwd, &all[1].short_sha).unwrap(),
            all[1]
        );
        let session = create_agent_session(options(root.path(), settings(0)))
            .await
            .unwrap()
            .session;
        assert_eq!(session.list_checkpoints().unwrap(), all);
    })
    .await;
}
