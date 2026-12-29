//! `cacheRetention` 设置的默认值、作用域与持久化。

use std::fs;
use std::path::{Path, PathBuf};

use kiana_config::settings::schema::CacheRetentionMode;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use serde_json::{Value, json};

struct TestDirs {
    _temp: tempfile::TempDir,
    agent_dir: PathBuf,
    project_dir: PathBuf,
}

impl TestDirs {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let agent_dir = root.join("agent");
        let project_dir = root.join("project");
        fs::create_dir_all(&agent_dir).expect("agent dir");
        fs::create_dir_all(project_dir.join(".kiana")).expect("project dir");
        Self {
            _temp: temp,
            agent_dir,
            project_dir,
        }
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_options(
            self.project_dir.to_str().expect("utf-8 path"),
            self.agent_dir.to_str().expect("utf-8 path"),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
        )
    }

    fn global_settings_path(&self) -> PathBuf {
        self.agent_dir.join("settings.json")
    }

    fn project_settings_path(&self) -> PathBuf {
        self.project_dir.join(".kiana").join("settings.json")
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, kiana_json::stringify_native(value)).expect("write json");
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read json")).expect("parse json")
}

#[test]
fn cache_retention_defaults_to_auto_and_ignores_project_settings() {
    let dirs = TestDirs::new();
    assert_eq!(
        dirs.manager().get_cache_retention(),
        CacheRetentionMode::Auto
    );

    write_json(
        &dirs.project_settings_path(),
        &json!({ "cacheRetention": "1h" }),
    );
    assert_eq!(
        dirs.manager().get_cache_retention(),
        CacheRetentionMode::Auto
    );

    write_json(
        &dirs.global_settings_path(),
        &json!({ "cacheRetention": "1h" }),
    );
    assert_eq!(
        dirs.manager().get_cache_retention(),
        CacheRetentionMode::OneHour
    );

    write_json(
        &dirs.global_settings_path(),
        &json!({ "cacheRetention": "bogus" }),
    );
    assert_eq!(
        dirs.manager().get_cache_retention(),
        CacheRetentionMode::Auto
    );
}

#[tokio::test]
async fn persists_cache_retention_globally() {
    let dirs = TestDirs::new();
    let manager = dirs.manager();
    manager.set_cache_retention(CacheRetentionMode::FiveMinutes);
    manager.flush().await;

    assert_eq!(
        dirs.manager().get_cache_retention(),
        CacheRetentionMode::FiveMinutes
    );
    assert_eq!(
        read_json(&dirs.global_settings_path()),
        json!({ "settingsVersion": 1, "cacheRetention": "5m" })
    );
}
