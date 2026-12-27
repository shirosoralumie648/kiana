//! 从有效设置中读取默认渠道、模型和推理等级，并提供对应的更新入口。

use indexmap::IndexMap;
use serde_json::Value;

use super::defaults::SETTINGS_DEFAULTS;
use super::manager::{SettingsManager, mark_modified};
use super::manager_types::{SettingsScope, SettingsValueError};
use super::manager_writes::mark_project_modified;
use super::raw_values::{nested_parent_assignment_error, optional_string_array_setting};
use super::schema::{ModelThinkingLevel, Settings, TextVerbositySetting, ThinkingBudgetsSettings};

/// Resolve the default thinking level and report when a model requires thinking.
pub fn effective_default_thinking_level(
    settings: &Settings,
    model: Option<&kiana_ai::types::Model>,
) -> (ModelThinkingLevel, Option<String>) {
    if let Some(level) = settings.default_thinking_level {
        return (level, None);
    }
    let uses_positive_budget = settings.thinking_budgets.as_ref().is_some_and(|budgets| {
        [
            budgets.minimal,
            budgets.low,
            budgets.medium,
            budgets.high,
            budgets.xhigh,
            budgets.max,
        ]
        .into_iter()
        .flatten()
        .any(|budget| budget > 0.0)
    });
    if settings.always_thinking_enabled != Some(false) || uses_positive_budget {
        return (crate::defaults::DEFAULT_THINKING_LEVEL, None);
    }

    let off = ModelThinkingLevel::Off;
    if let Some(model) = model {
        let levels = kiana_ai::models::get_supported_thinking_levels(model);
        match levels.first().copied() {
            Some(ModelThinkingLevel::Off) => {}
            Some(level) => {
                return (
                    level,
                    Some(format!(
                        "alwaysThinkingEnabled=false cannot turn thinking off for {}/{}. Using the lowest supported level.",
                        model.provider, model.id
                    )),
                );
            }
            None => {
                return (
                    off,
                    Some(format!(
                        "alwaysThinkingEnabled=false cannot turn thinking off for {}/{}. The model has no supported thinking levels.",
                        model.provider, model.id
                    )),
                );
            }
        }
    }
    (off, None)
}

impl SettingsManager {
    /// `getDefaultProvider()`。
    pub fn get_default_provider(&self) -> Option<String> {
        self.with_settings(|settings| settings.default_provider.clone())
    }

    /// `getDefaultModel()`。
    pub fn get_default_model(&self) -> Option<String> {
        self.with_settings(|settings| settings.default_model.clone())
    }

    /// `setDefaultProvider(provider)`。
    pub fn set_default_provider(&self, provider: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_provider = Some(provider);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultProvider");
            mark_modified(state, "defaultProvider", None);
        });
    }

    /// `setDefaultModel(modelId)`。
    pub fn set_default_model(&self, model_id: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_model = Some(model_id);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultModel");
            mark_modified(state, "defaultModel", None);
        });
    }

    /// `setDefaultModelAndProvider(provider, modelId)`。
    pub fn set_default_model_and_provider(&self, provider: String, model_id: String) {
        self.mutate_global_and_save(|state| {
            Self::assign_default_model_and_provider(
                &mut state.global_settings.typed,
                provider,
                model_id,
            );
            mark_modified(state, "defaultProvider", None);
            mark_modified(state, "defaultModel", None);
        });
    }

    /// Save the default model and its effort together. Use project settings when the project
    /// already overrides the model or the selected model's effort.
    pub fn set_default_model_with_thinking(
        &self,
        provider: String,
        model_id: String,
        level: ModelThinkingLevel,
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let key = format!("{provider}/{model_id}");
        {
            let mut state = self.write_state();
            state.check_resolve_error()?;
            let project = &state.project_settings.typed;
            let project_overrides = state.project_trusted
                && (project.raw("defaultProvider").is_some()
                    || project.raw("defaultModel").is_some()
                    || project.raw("modelThinkingLevels").is_some_and(|levels| {
                        levels
                            .as_object()
                            .is_none_or(|levels| levels.contains_key(&key))
                    }));
            let (settings, load_error) = if project_overrides {
                (&state.project_settings, &state.project_settings_load_error)
            } else {
                (&state.global_settings, &state.global_settings_load_error)
            };
            settings.check_version()?;
            if let Some(error) = load_error {
                return Err(SettingsValueError::new(format!(
                    "Cannot save model defaults because the settings file failed to load: {error}"
                )));
            }
            if let Some(error) =
                nested_parent_assignment_error(&settings.typed, "modelThinkingLevels", &key, false)
            {
                return Err(error);
            }
            if matches!(
                settings.typed.extra.get("modelThinkingLevels"),
                Some(Value::Array(_))
            ) {
                return Err(SettingsValueError::new(
                    "modelThinkingLevels must be an object",
                ));
            }

            let mut next = settings.typed.clone();
            Self::assign_model_thinking_level(&mut next, key.clone(), level);
            Self::assign_default_model_and_provider(&mut next, provider, model_id);
            let snapshot = settings.with_edited_settings(
                next,
                ["defaultProvider", "defaultModel", "modelThinkingLevels"],
            );
            let scope = if project_overrides {
                SettingsScope::Project
            } else {
                SettingsScope::Global
            };
            if project_overrides {
                mark_project_modified(&mut state, "defaultProvider", None);
                mark_project_modified(&mut state, "defaultModel", None);
                mark_project_modified(&mut state, "modelThinkingLevels", Some(&key));
            } else {
                mark_modified(&mut state, "defaultProvider", None);
                mark_modified(&mut state, "defaultModel", None);
                mark_modified(&mut state, "modelThinkingLevels", Some(&key));
            }
            let result = self.shared.persist_scope_edit(&mut state, scope, snapshot);
            if project_overrides {
                state.modified_project_fields.clear();
                state.modified_project_nested_fields.clear();
            } else {
                state.modified_fields.clear();
                state.modified_nested_fields.clear();
            }
            result
        }
    }

    fn assign_default_model_and_provider(
        settings: &mut Settings,
        provider: String,
        model_id: String,
    ) {
        settings.default_provider = Some(provider);
        settings.extra.shift_remove("defaultProvider");
        settings.default_model = Some(model_id);
        settings.extra.shift_remove("defaultModel");
    }

    pub fn get_fallback_models(&self) -> Vec<String> {
        self.with_settings(|settings| {
            settings.fallback_models.clone().unwrap_or_else(|| {
                SETTINGS_DEFAULTS
                    .fallback_models
                    .iter()
                    .map(|id| (*id).to_owned())
                    .collect()
            })
        })
    }

    pub fn get_fallback_disabled(&self) -> Vec<String> {
        self.with_settings(|settings| settings.fallback_disabled.clone().unwrap_or_default())
    }

    pub fn get_fast_mode(&self) -> bool {
        self.with_settings(|settings| settings.fast_mode.unwrap_or(SETTINGS_DEFAULTS.fast_mode))
    }

    pub fn get_fast_mode_per_session_opt_in(&self) -> bool {
        self.with_settings(|settings| {
            settings
                .fast_mode_per_session_opt_in
                .unwrap_or(SETTINGS_DEFAULTS.fast_mode_per_session_opt_in)
        })
    }

    pub fn get_text_verbosity(&self) -> Option<TextVerbositySetting> {
        self.with_settings(|settings| settings.text_verbosity)
    }

    pub fn get_always_thinking_enabled(&self) -> bool {
        self.with_settings(|settings| {
            settings
                .always_thinking_enabled
                .unwrap_or(SETTINGS_DEFAULTS.always_thinking_enabled)
        })
    }

    /// `getDefaultThinkingLevel()`。
    pub fn get_default_thinking_level(&self) -> Option<ModelThinkingLevel> {
        self.with_settings(|settings| settings.default_thinking_level)
    }

    /// `setDefaultThinkingLevel(level)`。
    pub fn set_default_thinking_level(&self, level: ModelThinkingLevel) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_thinking_level = Some(level);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultThinkingLevel");
            mark_modified(state, "defaultThinkingLevel", None);
        });
    }

    /// `getModelThinkingLevel(provider, modelId)`。
    ///
    /// 整张记录里只要有一个非法值，`modelThinkingLevels` 就整体进入 `extra`；此时回落到
    /// 原始记录，逐项解析（合法项仍可用，非法项按 `undefined` 处理）。
    pub fn get_model_thinking_level(
        &self,
        provider: &str,
        model_id: &str,
    ) -> Option<ModelThinkingLevel> {
        let key = format!("{provider}/{model_id}");
        self.with_settings(|settings| {
            if let Some(levels) = &settings.model_thinking_levels {
                return levels.get(&key).copied();
            }
            match settings.raw("modelThinkingLevels") {
                Some(Value::Object(levels)) => levels
                    .get(&key)
                    .and_then(|value| serde_json::from_value(value.clone()).ok()),
                _ => None,
            }
        })
    }

    /// `getAllModelThinkingLevels()`（浅拷贝）。
    ///
    /// 原始记录无法整体解析时，只保留能解析为 [`ModelThinkingLevel`] 的条目（Rust 的
    /// 枚举容纳不了 TS 里原样返回的非法值）。
    pub fn get_all_model_thinking_levels(&self) -> IndexMap<String, ModelThinkingLevel> {
        self.with_settings(|settings| {
            if let Some(levels) = &settings.model_thinking_levels {
                return levels.clone();
            }
            match settings.raw("modelThinkingLevels") {
                Some(Value::Object(levels)) => levels
                    .iter()
                    .filter_map(|(key, value)| {
                        serde_json::from_value(value.clone())
                            .ok()
                            .map(|level| (key.clone(), level))
                    })
                    .collect(),
                _ => IndexMap::new(),
            }
        })
    }

    /// `setModelThinkingLevel(provider, modelId, level)`。
    ///
    /// 整张记录里存在非法值时记录只存在于 `extra`：此时在原始对象上写入，避免把其它模型
    /// 的条目（可能非法）丢掉。
    ///
    /// # Errors
    ///
    /// `modelThinkingLevels` 是 truthy 的原始值时，严格模式下的属性赋值抛
    /// `TypeError: Cannot create property '<provider>/<modelId>' on …`；返回同一文案，
    /// 内存与磁盘均不变。
    pub fn set_model_thinking_level(
        &self,
        provider: &str,
        model_id: &str,
        level: ModelThinkingLevel,
    ) -> Result<(), SettingsValueError> {
        let key = format!("{provider}/{model_id}");
        self.mutate_global_nested_and_save("modelThinkingLevels", &key, false, |state| {
            Self::assign_model_thinking_level(&mut state.global_settings.typed, key.clone(), level);
            mark_modified(state, "modelThinkingLevels", None);
        })
    }

    fn assign_model_thinking_level(
        settings: &mut Settings,
        key: String,
        level: ModelThinkingLevel,
    ) {
        if settings.model_thinking_levels.is_none() {
            match settings.extra.get_mut("modelThinkingLevels") {
                // 记录无法整体解析：在原始对象上写入，避免丢掉其它（可能非法的）条目。
                Some(Value::Object(levels)) => {
                    levels.insert(key, serde_json::to_value(level).unwrap_or(Value::Null));
                    return;
                }
                // TS：数组也是 truthy 对象，赋值只给数组加一个属性（`JSON.stringify`
                // 忽略非索引属性），保存后文件仍是原数组；这里保留原数组并写盘。
                Some(Value::Array(_)) => return,
                // 键缺失 / `null` / falsy 原始值：替换成新对象。
                _ => {}
            }
        }
        settings
            .model_thinking_levels
            .get_or_insert_with(IndexMap::new)
            .insert(key, level);
        settings.extra.shift_remove("modelThinkingLevels");
    }

    /// `removeModelThinkingLevel(provider, modelId)`：没有对象时直接返回（不写盘）。
    pub fn remove_model_thinking_level(&self, provider: &str, model_id: &str) {
        let key = format!("{provider}/{model_id}");
        self.mutate_global_and_save_if(|state| {
            if state.global_settings.typed.model_thinking_levels.is_none() {
                // 记录无法整体解析时在原始对象上删除（TS 直接 `delete` 属性）。
                let Some(Value::Object(levels)) =
                    state.global_settings.typed.extra.get("modelThinkingLevels")
                else {
                    return false;
                };
                let mut levels = levels.clone();
                levels.shift_remove(&key);
                if levels.is_empty() {
                    state
                        .global_settings
                        .typed
                        .extra
                        .shift_remove("modelThinkingLevels");
                } else {
                    state
                        .global_settings
                        .typed
                        .extra
                        .insert("modelThinkingLevels".to_string(), Value::Object(levels));
                }
                mark_modified(state, "modelThinkingLevels", None);
            } else {
                let Some(mut levels) = state.global_settings.typed.model_thinking_levels.take()
                else {
                    return false;
                };
                levels.shift_remove(&key);
                state.global_settings.typed.model_thinking_levels = if levels.is_empty() {
                    None
                } else {
                    Some(levels)
                };
                mark_modified(state, "modelThinkingLevels", None);
            }
            true
        });
    }

    /// `getThinkingBudgets()`。
    pub fn get_thinking_budgets(&self) -> Option<ThinkingBudgetsSettings> {
        self.with_settings(|settings| settings.thinking_budgets.clone())
    }

    /// `getEnabledModels()`。
    pub fn get_enabled_models(&self) -> Option<Vec<String>> {
        self.with_settings(|settings| {
            optional_string_array_setting(settings, "enabledModels", &settings.enabled_models)
        })
    }

    /// `setEnabledModels(patterns)`。
    pub fn set_enabled_models(&self, patterns: Option<Vec<String>>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enabled_models = patterns;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enabledModels");
            mark_modified(state, "enabledModels", None);
        });
    }
}
