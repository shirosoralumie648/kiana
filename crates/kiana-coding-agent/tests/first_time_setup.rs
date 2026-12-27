//! `test/first-time-setup.test.ts` 的 Rust 版本（Kiana native 语义）。
//!
//! - `shouldRunFirstTimeSetup` 的判定：默认开启，`KIANA_FIRST_RUN=off` 关闭；自定义
//!   agent 目录或已有 `settings.json` 时仍不运行；
//! - `analytics settings`（`SettingsManager` 的默认值/生成/保留 tracking id）。
//!
//! `first-time-setup-fork.test.ts`（`vi.mock` 改写 `PACKAGE_NAME`）在
//! [`first_time_setup_fork`](first_time_setup_fork.rs) 里用可注入输入覆盖。

use kiana_coding_agent::cli::startup_ui::should_run_first_time_setup;
use kiana_config::settings::SettingsManager;
use kiana_core::config::ENV_AGENT_DIR;
use kiana_test_support::env::EnvGuard;

fn set_env(guard: &mut EnvGuard, key: &'static str, value: Option<&str>) {
    match value {
        Some(value) => guard.set_value(key, value),
        None => guard.remove(key),
    }
}

#[test]
fn returns_true_when_first_run_is_enabled_and_no_settings_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut guard = EnvGuard::new();
    set_env(&mut guard, "KIANA_FIRST_RUN", None);
    set_env(&mut guard, ENV_AGENT_DIR, None);
    let settings_path = temp.path().join("settings.json");
    assert!(should_run_first_time_setup(&settings_path));
}

#[test]
fn returns_false_when_first_run_is_turned_off() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut guard = EnvGuard::new();
    set_env(&mut guard, "KIANA_FIRST_RUN", Some("off"));
    set_env(&mut guard, ENV_AGENT_DIR, None);
    let settings_path = temp.path().join("settings.json");
    assert!(!should_run_first_time_setup(&settings_path));
}

#[test]
fn other_first_run_values_do_not_disable_the_wizard() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut guard = EnvGuard::new();
    // 只有精确的小写 "off" 生效。
    set_env(&mut guard, "KIANA_FIRST_RUN", Some("0"));
    set_env(&mut guard, ENV_AGENT_DIR, None);
    let settings_path = temp.path().join("settings.json");
    assert!(should_run_first_time_setup(&settings_path));
}

#[test]
fn returns_false_when_a_custom_agent_dir_is_set() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut guard = EnvGuard::new();
    set_env(&mut guard, "KIANA_FIRST_RUN", None);
    set_env(
        &mut guard,
        ENV_AGENT_DIR,
        Some(temp.path().to_str().expect("utf-8 temp path")),
    );
    let settings_path = temp.path().join("settings.json");
    assert!(!should_run_first_time_setup(&settings_path));
}

#[test]
fn returns_false_when_settings_json_already_exists() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut guard = EnvGuard::new();
    set_env(&mut guard, "KIANA_FIRST_RUN", None);
    set_env(&mut guard, ENV_AGENT_DIR, None);
    let settings_path = temp.path().join("settings.json");
    std::fs::write(&settings_path, "{}").expect("write settings");
    assert!(!should_run_first_time_setup(&settings_path));
}

// ---------------------------------------------------------------------------
// analytics settings
// ---------------------------------------------------------------------------

#[test]
fn analytics_defaults_to_disabled_with_no_tracking_identifier() {
    let manager = SettingsManager::in_memory(kiana_config::settings::Settings::default());
    assert!(!manager.get_enable_analytics());
    assert!(manager.get_tracking_id().is_none());
}

#[test]
fn generates_a_tracking_identifier_on_opt_in() {
    let manager = SettingsManager::in_memory(kiana_config::settings::Settings::default());
    manager.set_enable_analytics(true);
    assert!(manager.get_enable_analytics());
    let tracking_id = manager.get_tracking_id().expect("tracking id");
    assert_eq!(tracking_id.len(), 36, "{tracking_id}");
    assert!(
        tracking_id
            .chars()
            .all(|character| character == '-' || character.is_ascii_hexdigit()),
        "{tracking_id}"
    );
}

#[test]
fn does_not_generate_a_tracking_identifier_on_opt_out() {
    let manager = SettingsManager::in_memory(kiana_config::settings::Settings::default());
    manager.set_enable_analytics(false);
    assert!(!manager.get_enable_analytics());
    assert!(manager.get_tracking_id().is_none());
}

#[test]
fn keeps_the_tracking_identifier_when_toggling_analytics() {
    let manager = SettingsManager::in_memory(kiana_config::settings::Settings::default());
    manager.set_enable_analytics(true);
    let tracking_id = manager.get_tracking_id();
    manager.set_enable_analytics(false);
    manager.set_enable_analytics(true);
    assert_eq!(manager.get_tracking_id(), tracking_id);
}
