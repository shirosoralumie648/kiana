//! WP03-S7b：外部配置变更的会话侧热加载（hooks 准入、信任门、事件与审计）。

use crate::common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run};
use kiana_config::settings::audit::audit_path;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::watch::{DEBOUNCE_MS, POLL_INTERVAL_MS};
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_session::agent_session::AgentSessionEvent;
use serde_json::{Value, json};

/// 写入 JSON 设置文件（父目录自动创建）。
fn write_settings(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create settings dir");
    std::fs::write(path, kiana_json::stringify(value)).expect("write settings");
}

/// 项目 cwd 与 agent dir 都与 harness 自己的临时目录分离。
struct SettingsFiles {
    _root: tempfile::TempDir,
    cwd: String,
    agent_dir: String,
    paths: ConfigPaths,
}

fn settings_files() -> SettingsFiles {
    let root = tempfile::tempdir().expect("settings root");
    let cwd = root.path().join("project");
    let agent_dir = root.path().join("agent");
    std::fs::create_dir_all(&cwd).expect("project dir");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    let paths = ConfigPaths {
        system_dir: root.path().join("system"),
        managed_settings: root.path().join("system/managed-settings.json"),
        enterprise_settings: root.path().join("system/enterprise-settings.json"),
        user_settings: root.path().join("user/settings.json"),
    };
    SettingsFiles {
        cwd: cwd.to_string_lossy().into_owned(),
        agent_dir: agent_dir.to_string_lossy().into_owned(),
        paths,
        _root: root,
    }
}

impl SettingsFiles {
    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            &self.cwd,
            &self.agent_dir,
            Default::default(),
            &self.paths,
        )
    }

    fn project_settings(&self) -> PathBuf {
        ConfigLayerSource::Project
            .standard_path_with(&self.paths, Path::new(&self.cwd))
            .expect("project settings path")
    }
}

async fn harness_with(manager: SettingsManager) -> Harness {
    create_harness(HarnessOptions {
        settings_manager: Some(manager),
        ..Default::default()
    })
    .await
}

/// 等到第一条 `config_changed`，默认等待上限为 5 秒。
async fn next_config_changed(harness: &Harness) -> AgentSessionEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(event) = harness.events_of_type("config_changed").into_iter().next() {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
        }
    })
    .await
    .expect("5 秒内没有观察到 config_changed 事件")
}

/// 读取配置审计 JSONL。
fn audit_entries(manager: &SettingsManager) -> Vec<Value> {
    std::fs::read_to_string(audit_path(&manager.agent_dir()))
        .expect("read config audit")
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse config audit entry"))
        .collect()
}

fn config_change_warnings(harness: &Harness, text: &str) -> usize {
    harness
        .events_of_type("hook_notification")
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentSessionEvent::HookNotification { message, level, hook_event }
                    if level == "warning" && hook_event == "ConfigChange" && message.contains(text)
            )
        })
        .count()
}

#[tokio::test]
async fn blocked_config_change_does_not_apply() {
    run(async {
        let files = settings_files();
        let mut settings = json!({
            "hooks": {"ConfigChange": [{"hooks": [{
                "type": "command",
                "command": "printf 'settings blocked' >&2; exit 2"
            }]}]}
        });
        write_settings(&files.paths.user_settings, &settings);
        let harness = harness_with(files.manager()).await;
        let before = harness.session.settings_config_fingerprint();

        settings["theme"] = json!("dark");
        write_settings(&files.paths.user_settings, &settings);

        let event = next_config_changed(&harness).await;
        let AgentSessionEvent::ConfigChanged {
            source,
            applied,
            block_reason,
            ..
        } = &event
        else {
            panic!("expected config_changed, got {event:?}");
        };
        assert_eq!(source, "user_settings");
        assert!(!applied);
        assert_eq!(block_reason.as_deref(), Some("settings blocked"));
        assert_eq!(
            serde_json::to_value(&event).expect("event shape")["blockReason"],
            "settings blocked"
        );
        assert_eq!(harness.session.settings_config_fingerprint(), before);
        let entries = audit_entries(&harness.settings_manager);
        assert!(entries.iter().any(|entry| {
            entry["action"] == "blocked"
                && entry["result"] == "blocked"
                && entry["actor"] == "session"
                && entry["scope"] == "user"
                && entry["detail"]["reason"] == "settings blocked"
        }));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn policy_config_change_is_never_blocked() {
    run(async {
        let files = settings_files();
        let mut settings = json!({
            "hooks": {"ConfigChange": [{"hooks": [{
                "type": "command",
                "command": "printf '{\"decision\":\"deny\",\"reason\":\"managed says no\"}'"
            }]}]}
        });
        write_settings(&files.paths.managed_settings, &settings);
        let harness = harness_with(files.manager()).await;

        settings["theme"] = json!("dark");
        write_settings(&files.paths.managed_settings, &settings);

        let event = next_config_changed(&harness).await;
        let AgentSessionEvent::ConfigChanged {
            source,
            applied,
            block_reason,
            ..
        } = event
        else {
            panic!("expected config_changed, got {event:?}");
        };
        assert_eq!(source, "policy_settings");
        assert!(applied);
        assert_eq!(block_reason, None);
        assert_eq!(config_change_warnings(&harness, "downgraded"), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn timed_out_config_change_hook_does_not_block() {
    run(async {
        let files = settings_files();
        let mut settings = json!({
            "hooks": {"ConfigChange": [{"hooks": [{
                "type": "command",
                "command": "sleep 5",
                "timeout": 0.2
            }]}]}
        });
        write_settings(&files.paths.user_settings, &settings);
        let harness = harness_with(files.manager()).await;

        settings["theme"] = json!("dark");
        write_settings(&files.paths.user_settings, &settings);

        let event = next_config_changed(&harness).await;
        let AgentSessionEvent::ConfigChanged {
            applied,
            block_reason,
            ..
        } = event
        else {
            panic!("expected config_changed, got {event:?}");
        };
        assert!(applied);
        assert_eq!(block_reason, None);
        assert_eq!(config_change_warnings(&harness, "timed out"), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn untrusted_project_edit_never_applies() {
    run(async {
        let files = settings_files();
        let path = files.project_settings();
        write_settings(&path, &json!({"theme": "dark"}));
        let manager = files.manager();
        manager.set_project_trusted(false);
        let harness = harness_with(manager).await;
        let before = harness.session.settings_config_fingerprint();

        write_settings(&path, &json!({"theme": "light"}));

        let event = next_config_changed(&harness).await;
        let AgentSessionEvent::ConfigChanged {
            source,
            applied,
            block_reason,
            ..
        } = event
        else {
            panic!("expected config_changed, got {event:?}");
        };
        let reason = "project settings changed but the project is not trusted";
        assert_eq!(source, "project_settings");
        assert!(!applied);
        assert_eq!(block_reason.as_deref(), Some(reason));
        assert_eq!(harness.session.settings_config_fingerprint(), before);
        let entries = audit_entries(&harness.settings_manager);
        assert!(entries.iter().any(|entry| {
            entry["action"] == "skipped"
                && entry["result"] == "skipped"
                && entry["actor"] == "session"
                && entry["scope"] == "project"
                && entry["detail"]["reason"] == reason
        }));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn headless_session_applies_config_change_without_ui() {
    run(async {
        let files = settings_files();
        write_settings(&files.paths.user_settings, &json!({"theme": "dark"}));
        let harness = harness_with(files.manager()).await;
        let before = harness.session.settings_config_fingerprint();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        write_settings(&files.paths.user_settings, &json!({"theme": "light"}));

        let event = tokio::time::timeout_at(deadline, next_config_changed(&harness))
            .await
            .expect("headless config change did not apply within one second");
        let AgentSessionEvent::ConfigChanged {
            file,
            source,
            keys,
            applied,
            block_reason,
        } = &event
        else {
            panic!("expected config_changed, got {event:?}");
        };
        assert_eq!(*file, files.paths.user_settings.display().to_string());
        assert_eq!(source, "user_settings");
        assert_eq!(keys, &["theme"]);
        assert!(*applied);
        assert_eq!(*block_reason, None);
        assert_eq!(
            serde_json::to_value(&event).expect("event shape"),
            json!({
                "type": "config_changed",
                "file": file,
                "source": "user_settings",
                "keys": ["theme"],
                "applied": true
            })
        );
        assert_ne!(harness.session.settings_config_fingerprint(), before);
        assert_eq!(
            harness.settings_manager.get_theme().as_deref(),
            Some("light")
        );

        // Give a duplicate filesystem notification a full debounce window to surface.
        tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS + 2 * POLL_INTERVAL_MS)).await;
        assert_eq!(harness.events_of_type("config_changed").len(), 1);
        harness.cleanup();
    })
    .await;
}
