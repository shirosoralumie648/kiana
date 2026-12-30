//! 提供会话保留、更新、沙箱等进程运行设置的访问入口。

use std::path::Path;

use kiana_core::paths::{PathInputOptions, normalize_path};

use super::background;
use super::background::BackgroundSettings;
use super::defaults::SETTINGS_DEFAULTS;
use super::diagnostics::SettingsDiagnostic;
use super::integrations::{GitSettings, IdeSettings, ReviewSettings};
use super::layers::ConfigLayerSource;
use super::manager::{SettingsManager, mark_modified};
use super::planning::PlanningSettings;
use super::raw_values::boolean_setting;
use super::sandbox::{SandboxSettings, parse_sandbox_value};
use super::schema::{
    DefaultProjectTrust, QuietStartup, SessionRetentionSettings, SteeringMode,
    UpdatesSettingsInput, WarningSettings, WebSearchSettings,
};
use super::work_engagement::{WorkEngagementSettings, parse_work_engagement_settings};

impl SettingsManager {
    /// 当前分层设置中的 Work 上下文编译模式，缺省为 shadow。
    pub fn get_work_context_compiler(&self) -> super::work_context::WorkContextCompiler {
        super::work_context::compiler_from_settings(self.resolved().value())
    }

    /// Extra PM calls and request edits require user-layer consent.
    pub fn get_work_context_controls(&self) -> super::WorkContextControls {
        super::work_context::controls(self.read_state().global_settings.raw.get("work"))
    }

    /// 读取用户层的 Personal PM 派工偏好。项目设置不能改变账号级路由预算。
    pub fn get_work_engagement_settings(&self) -> WorkEngagementSettings {
        self.get_work_engagement_settings_with_diagnostics().0
    }

    /// 读取用户层派工偏好及其诊断。
    pub fn get_work_engagement_settings_with_diagnostics(
        &self,
    ) -> (WorkEngagementSettings, Vec<SettingsDiagnostic>) {
        let state = self.read_state();
        let raw = state.global_settings.raw.get("workEngagement");
        let (settings, mut diagnostics) = parse_work_engagement_settings(raw);
        for layer in state.layers.layers() {
            if layer.source != ConfigLayerSource::User
                && layer.value.get("workEngagement").is_some()
            {
                diagnostics.push(super::shell::warning(format!(
                    "workEngagement from the {} layer is ignored. Use user settings for the Personal PM.", layer.source
                )));
            }
        }
        (settings, diagnostics)
    }

    /// Read the effective session retention settings with defaults applied.
    pub fn get_session_retention_settings(&self) -> SessionRetentionSettings {
        self.with_settings(|settings| settings.session_retention.clone().unwrap_or_default())
    }

    /// Read the merged update overrides.
    pub fn get_updates_settings(&self) -> UpdatesSettingsInput {
        self.with_settings(|settings| settings.updates.clone().unwrap_or_default())
    }

    /// Read the effective sandbox settings with validation and defaults applied.
    pub fn get_sandbox_settings(&self) -> SandboxSettings {
        self.get_sandbox_settings_with_diagnostics().0
    }

    /// Read the sandbox settings and their diagnostics from the same merged snapshot.
    pub fn get_sandbox_settings_with_diagnostics(
        &self,
    ) -> (SandboxSettings, Vec<SettingsDiagnostic>) {
        let resolved = self.resolved();
        parse_sandbox_value(resolved.value().get("sandbox"))
    }

    /// 读取含默认值且经过路径校验的有效计划设置。
    pub fn get_planning_settings(&self) -> PlanningSettings {
        let state = self.read_state();
        let directory = state
            .resolved
            .plans_directory()
            .map_or_else(|| self.shared.agent_dir.join("plans"), Path::to_path_buf);
        state
            .settings()
            .planning
            .clone()
            .unwrap_or_default()
            .resolve(directory)
    }

    /// 读取已应用默认值的 IDE 设置。
    pub fn get_ide_settings(&self) -> IdeSettings {
        self.with_settings(|settings| settings.ide.clone().unwrap_or_default().into())
    }

    /// Read the effective Web search overrides without materializing all typed settings.
    pub fn get_web_search_settings(&self) -> Option<WebSearchSettings> {
        let resolved = self.resolved();
        let search = resolved.value().pointer("/web/search")?;
        serde_json::from_value(search.clone()).ok()
    }

    /// 读取已应用默认值的 Git 设置。
    pub fn get_git_settings(&self) -> GitSettings {
        self.with_settings(|settings| settings.git.clone().unwrap_or_default().into())
    }

    /// 读取已应用默认值的审查设置。
    pub fn get_review_settings(&self) -> ReviewSettings {
        self.with_settings(|settings| settings.review.clone().unwrap_or_default().into())
    }

    /// `getLastChangelogVersion()`。
    pub fn get_last_changelog_version(&self) -> Option<String> {
        self.with_settings(|settings| settings.last_changelog_version.clone())
    }

    /// `setLastChangelogVersion(version)`。
    pub fn set_last_changelog_version(&self, version: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.last_changelog_version = Some(version);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("lastChangelogVersion");
            mark_modified(state, "lastChangelogVersion", None);
        });
    }

    /// `getSessionDir()`：非空值经 `normalizePath`（展开 `~`）。
    pub fn get_session_dir(&self) -> Option<String> {
        let session_dir = self.with_settings(|settings| settings.session_dir.clone());
        match session_dir {
            Some(value) if !value.is_empty() => {
                Some(normalize_path(&value, &PathInputOptions::default()))
            }
            other => other,
        }
    }

    /// `getSteeringMode()`。
    pub fn get_steering_mode(&self) -> SteeringMode {
        self.with_settings(|settings| {
            settings
                .steering_mode
                .unwrap_or(SETTINGS_DEFAULTS.steering_mode)
        })
    }

    /// `setSteeringMode(mode)`。
    pub fn set_steering_mode(&self, mode: SteeringMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.steering_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("steeringMode");
            mark_modified(state, "steeringMode", None);
        });
    }

    /// `getFollowUpMode()`。
    pub fn get_follow_up_mode(&self) -> SteeringMode {
        self.with_settings(|settings| {
            settings
                .follow_up_mode
                .unwrap_or(SETTINGS_DEFAULTS.follow_up_mode)
        })
    }

    /// `setFollowUpMode(mode)`。
    pub fn set_follow_up_mode(&self, mode: SteeringMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.follow_up_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("followUpMode");
            mark_modified(state, "followUpMode", None);
        });
    }

    /// 生效的后台任务并发上限与保留时长。
    pub fn get_background_settings(&self) -> BackgroundSettings {
        self.get_background_settings_with_diagnostics().0
    }

    /// 解析 background 设置时产生的 Warning。
    pub fn background_settings_diagnostics(&self) -> Vec<SettingsDiagnostic> {
        self.get_background_settings_with_diagnostics().1
    }

    /// 从同一份快照读出生效的 background 设置及其 Warning。
    pub fn get_background_settings_with_diagnostics(
        &self,
    ) -> (BackgroundSettings, Vec<SettingsDiagnostic>) {
        let raw = self.read_state().raw_object_setting("background");
        background::parse_background_settings(raw.as_ref())
    }

    /// `getQuietStartup()`：`true` / `"header"` 原样，其余 `false`。
    pub fn get_quiet_startup(&self) -> QuietStartup {
        self.with_settings(|settings| match settings.quiet_startup {
            Some(QuietStartup::Header) => QuietStartup::Header,
            Some(QuietStartup::Boolean(true)) => QuietStartup::Boolean(true),
            _ => SETTINGS_DEFAULTS.quiet_startup,
        })
    }

    /// `setQuietStartup(quiet)`。
    pub fn set_quiet_startup(&self, quiet: QuietStartup) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.quiet_startup = Some(quiet);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("quietStartup");
            mark_modified(state, "quietStartup", None);
        });
    }

    /// 管理员可以锁定默认信任策略，其他情况下只读取用户的全局设置。
    pub fn get_default_project_trust(&self) -> DefaultProjectTrust {
        let state = self.read_state();
        let trust = if state
            .resolved
            .origin("defaultProjectTrust")
            .is_some_and(|source| {
                matches!(
                    source,
                    ConfigLayerSource::Managed | ConfigLayerSource::Enterprise
                )
            }) {
            state.settings().default_project_trust
        } else {
            state.global_settings.typed.default_project_trust
        };
        trust.unwrap_or(SETTINGS_DEFAULTS.default_project_trust)
    }

    /// `setDefaultProjectTrust(defaultProjectTrust)`。
    pub fn set_default_project_trust(&self, default_project_trust: DefaultProjectTrust) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_project_trust = Some(default_project_trust);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultProjectTrust");
            mark_modified(state, "defaultProjectTrust", None);
        });
    }

    /// `getCollapseChangelog()`。
    pub fn get_collapse_changelog(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "collapseChangelog",
                settings.collapse_changelog,
                SETTINGS_DEFAULTS.collapse_changelog,
            )
        })
    }

    /// `setCollapseChangelog(collapse)`。
    pub fn set_collapse_changelog(&self, collapse: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.collapse_changelog = Some(collapse);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("collapseChangelog");
            mark_modified(state, "collapseChangelog", None);
        });
    }

    /// `getWarnings()`（浅拷贝）。
    pub fn get_warnings(&self) -> WarningSettings {
        self.with_settings(|settings| settings.warnings.clone().unwrap_or_default())
    }

    /// `setWarnings(warnings)`。
    pub fn set_warnings(&self, warnings: WarningSettings) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.warnings = Some(warnings);
            state.global_settings.typed.extra.shift_remove("warnings");
            mark_modified(state, "warnings", None);
        });
    }
}
