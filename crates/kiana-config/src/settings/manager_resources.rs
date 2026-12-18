//! 读写包和扩展等资源的设置。这里维护声明，资源发现和实际加载由资源层负责。

use indexmap::IndexSet;
use serde_json::Value;

use super::defaults::SETTINGS_DEFAULTS;
use super::manager::{SettingsManager, mark_modified};
use super::manager_types::SettingsValueError;
use super::raw_values::{boolean_setting, package_source_array_setting, string_array_setting};
use super::schema::PackageSource;
use super::tools::{apply_tool_modifiers, is_tool_modifier, resolve_default_tools};

impl SettingsManager {
    /// `getPackages()`。
    pub fn get_packages(&self) -> Vec<PackageSource> {
        self.with_settings(|settings| {
            package_source_array_setting(settings, "packages", &settings.packages)
        })
    }

    /// `setPackages(packages)`。
    pub fn set_packages(&self, packages: Vec<PackageSource>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.packages = Some(packages);
            state.global_settings.typed.extra.shift_remove("packages");
            mark_modified(state, "packages", None);
        });
    }

    /// `setProjectPackages(packages)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回 `Project is not trusted; refusing to write project settings`。
    pub fn set_project_packages(
        &self,
        packages: Vec<PackageSource>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("packages", |settings| {
            settings.packages = Some(packages);
        })
    }

    /// `getExtensionPaths()`。
    pub fn get_extension_paths(&self) -> Vec<String> {
        self.with_settings(|settings| {
            string_array_setting(settings, "extensions", &settings.extensions)
        })
    }

    /// `setExtensionPaths(paths)`。
    pub fn set_extension_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.extensions = Some(paths);
            state.global_settings.typed.extra.shift_remove("extensions");
            mark_modified(state, "extensions", None);
        });
    }

    /// `setProjectExtensionPaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_extension_paths(
        &self,
        paths: Vec<String>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("extensions", |settings| {
            settings.extensions = Some(paths);
        })
    }

    /// `getSkillPaths()`。
    pub fn get_skill_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "skills", &settings.skills))
    }

    /// `setSkillPaths(paths)`。
    pub fn set_skill_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.skills = Some(paths);
            state.global_settings.typed.extra.shift_remove("skills");
            mark_modified(state, "skills", None);
        });
    }

    /// `setProjectSkillPaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_skill_paths(&self, paths: Vec<String>) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("skills", |settings| {
            settings.skills = Some(paths);
        })
    }

    /// `getPromptTemplatePaths()`。
    pub fn get_prompt_template_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "prompts", &settings.prompts))
    }

    /// `setPromptTemplatePaths(paths)`。
    pub fn set_prompt_template_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.prompts = Some(paths);
            state.global_settings.typed.extra.shift_remove("prompts");
            mark_modified(state, "prompts", None);
        });
    }

    /// `setProjectPromptTemplatePaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_prompt_template_paths(
        &self,
        paths: Vec<String>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("prompts", |settings| {
            settings.prompts = Some(paths);
        })
    }

    /// `getThemePaths()`。
    pub fn get_theme_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "themes", &settings.themes))
    }

    /// `setThemePaths(paths)`。
    pub fn set_theme_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.themes = Some(paths);
            state.global_settings.typed.extra.shift_remove("themes");
            mark_modified(state, "themes", None);
        });
    }

    /// `setProjectThemePaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_theme_paths(&self, paths: Vec<String>) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("themes", |settings| {
            settings.themes = Some(paths);
        })
    }

    /// `getEnableSkillCommands()`。
    pub fn get_enable_skill_commands(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableSkillCommands",
                settings.enable_skill_commands,
                SETTINGS_DEFAULTS.enable_skill_commands,
            )
        })
    }

    /// `setEnableSkillCommands(enabled)`。
    pub fn set_enable_skill_commands(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_skill_commands = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableSkillCommands");
            mark_modified(state, "enableSkillCommands", None);
        });
    }

    /// `getDefaultTools()`：`undefined` 当且仅当没有任何设置层定义 `defaultTools`。
    ///
    /// 名单去重后按原顺序应用修饰符，同一修饰符可以在移除工具后重新添加它。
    pub fn get_default_tools(&self) -> Option<Vec<String>> {
        let state = self.read_state();
        let raw = state.resolved.value().get("defaultTools")?;
        let mut plain_names = IndexSet::new();
        let entries: Vec<String> = match raw {
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .filter(|entry| is_tool_modifier(entry) || plain_names.insert(*entry))
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        Some(if state.resolved.default_tools_start_from_empty() {
            apply_tool_modifiers(&[], &entries)
        } else {
            resolve_default_tools(&entries)
        })
    }
}
