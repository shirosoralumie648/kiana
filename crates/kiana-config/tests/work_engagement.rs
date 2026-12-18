//! Settings contract tests for the account-level Personal PM route.
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions, WorkEngagementPolicy};
use kiana_json::js_object::stringify;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

struct Fixture {
    _temp: tempfile::TempDir,
    agent: PathBuf,
    project: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("agent");
        let project = temp.path().join("project");
        fs::create_dir_all(&agent).unwrap();
        fs::create_dir_all(project.join(".kiana")).unwrap();
        Self {
            _temp: temp,
            agent,
            project,
        }
    }
    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_options(
            self.project.to_str().unwrap(),
            self.agent.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
        )
    }
    fn write_global(&self, value: serde_json::Value) {
        fs::write(self.agent.join("settings.json"), stringify(&value)).unwrap();
    }
    fn write_project(&self, value: serde_json::Value) {
        fs::write(self.project.join(".kiana/settings.json"), stringify(&value)).unwrap();
    }
}

#[test]
fn project_layer_cannot_change_personal_route_or_budget() {
    let f = Fixture::new();
    f.write_global(json!({"workEngagement":{"policy":"direct","projectPmBudget":24000}}));
    f.write_project(json!({"workEngagement":{"policy":"project","projectPmBudget":64000}}));
    let (settings, diagnostics) = f.manager().get_work_engagement_settings_with_diagnostics();
    assert_eq!(settings.policy, WorkEngagementPolicy::Direct);
    assert_eq!(settings.project_pm_budget, 24000);
    let manager = f.manager();
    assert_eq!(
        manager.get_key_info("workEngagement.policy", None).value,
        Some(json!("direct"))
    );
    assert_eq!(
        manager
            .get_key_info("workEngagement.projectPmBudget", None)
            .value,
        Some(json!(24000))
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("workEngagement")),
        "{diagnostics:?}"
    );
}

#[test]
fn user_layer_accepts_js_number_and_reports_invalid_budget() {
    let f = Fixture::new();
    f.write_global(json!({"workEngagement":{"policy":"project","projectPmBudget":32000.0}}));
    let (settings, diagnostics) = f.manager().get_work_engagement_settings_with_diagnostics();
    assert_eq!(settings.policy, WorkEngagementPolicy::Project);
    assert_eq!(settings.project_pm_budget, 32000);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    f.write_global(json!({"workEngagement":{"projectPmBudget":1}}));
    let (settings, diagnostics) = f.manager().get_work_engagement_settings_with_diagnostics();
    assert_eq!(settings.project_pm_budget, 16000);
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn edits_only_allow_user_preferences_and_validate_each_field() {
    use kiana_config::settings::{FingerprintExpectation, SettingsScope};
    let f = Fixture::new();
    let manager = f.manager();
    let set =
        |scope, key, value| manager.set_value(scope, key, value, &FingerprintExpectation::Any);
    for scope in [SettingsScope::Project, SettingsScope::Local] {
        let error = set(scope, "workEngagement.policy", json!("project")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("work_engagement_in_project_layer_ignored")
        );
    }
    let global = SettingsScope::Global;
    assert!(set(global, "workEngagement.policy", json!("experimental")).is_err());
    assert!(set(global, "workEngagement.projectPmBudget", json!(-1)).is_err());
    assert!(set(global, "workEngagement", json!({"typo": "direct"})).is_err());
    set(global, "workEngagement.policy", json!("project")).unwrap();
    set(global, "workEngagement.projectPmBudget", json!(48000)).unwrap();
    for current in [manager, f.manager()] {
        let updated = current.get_work_engagement_settings();
        assert_eq!(updated.policy, WorkEngagementPolicy::Project);
        assert_eq!(updated.project_pm_budget, 48000);
    }
}
