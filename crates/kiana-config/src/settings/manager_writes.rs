//! 在写锁内组合设置变更和保存操作，避免并发更新分别基于过期的内存视图提交。

use super::manager::{SettingsManager, record_global_edit_error_locked};
use super::manager_state::ManagerState;
use super::manager_types::{PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsScope, SettingsValueError};
use super::raw_values::nested_parent_assignment_error;
use super::schema::Settings;

impl SettingsManager {
    /// 在同一次状态更新中修改候选值、写回已变更字段并发布快照。
    pub(super) fn mutate_global_and_save(&self, apply: impl FnOnce(&mut ManagerState)) {
        self.mutate_global_and_save_if(|state| {
            apply(state);
            true
        });
    }

    /// [`Self::mutate_global_and_save`] 的条件版本：闭包返回 `false` 表示不写盘
    /// （对应 TS 里提前 `return`、没有调用 `save()` 的分支）。
    pub(super) fn mutate_global_and_save_if(
        &self,
        apply: impl FnOnce(&mut ManagerState) -> bool,
    ) -> bool {
        if self.load_policy().read_only {
            return false;
        }
        let mut state = self.write_state();
        match self.mutate_global_locked(&mut state, apply) {
            Ok(should_write) => should_write,
            Err(error) => {
                record_global_edit_error_locked(&mut state, &error);
                false
            }
        }
    }

    pub(super) fn mutate_global_locked(
        &self,
        state: &mut ManagerState,
        apply: impl FnOnce(&mut ManagerState) -> bool,
    ) -> Result<bool, SettingsValueError> {
        self.shared.check_writable()?;
        state.global_settings.check_version()?;
        state.check_resolve_error()?;
        let previous = state.global_settings.typed.clone();
        let previous_fields = state.modified_fields.clone();
        let previous_nested = state.modified_nested_fields.clone();
        if !apply(state) {
            return Ok(false);
        }
        let next = std::mem::replace(&mut state.global_settings.typed, previous);
        let snapshot = state
            .global_settings
            .with_edited_settings(next, state.modified_fields.iter().map(String::as_str));
        if let Err(error) = self
            .shared
            .persist_scope_edit(state, SettingsScope::Global, snapshot)
        {
            state.modified_fields = previous_fields;
            state.modified_nested_fields = previous_nested;
            return Err(error);
        }
        if state.global_settings_load_error.is_none() {
            state.modified_fields.clear();
            state.modified_nested_fields.clear();
        }
        Ok(true)
    }

    /// 嵌套 setter 的原子版本：在写锁内先按 JS 严格模式检查父值是否可赋值，再改内存、
    /// 标记修改，写盘成功后发布快照。
    ///
    /// TS 里父值是 数字/字符串/布尔 时，`settings[parent][property] = …` 会同步抛
    /// `TypeError`，因此 setter 在调用方观察到的结果是一条错误（这里用
    /// [`SettingsValueError`] 表达），且内存与磁盘都不变。
    pub(super) fn mutate_global_nested_and_save(
        &self,
        parent_key: &str,
        property_key: &str,
        nullish_replace: bool,
        apply: impl FnOnce(&mut ManagerState),
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        state.global_settings.check_version()?;
        if let Some(error) = nested_parent_assignment_error(
            &state.global_settings.typed,
            parent_key,
            property_key,
            nullish_replace,
        ) {
            return Err(error);
        }

        self.mutate_global_locked(&mut state, |state| {
            apply(state);
            true
        })
        .map(|_| ())
    }

    /// `saveProjectSettings(settings)` + `updateProjectSettings(field, update)` 的原子版本。
    ///
    /// 写锁保护信任检查与候选快照的提交。这里只标记顶层字段，因为 `update` 会替换整个字段。
    ///
    /// 以下情况返回 `Err`：
    /// - 设置为只读；
    /// - 项目未受信（[`PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]）；
    /// - 项目 settings 文件加载失败（损坏 JSON 等）。此时磁盘上的文件不可解析，写回会
    ///   覆盖用户内容，所以**不写盘、也不更新内存**，并把错误交给调用方。静默返回
    ///   `Ok` 会让「总是允许（项目）」报告成功但重启后规则消失。
    pub(super) fn mutate_project_and_save(
        &self,
        field: &str,
        update: impl FnOnce(&mut Settings),
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        if !state.project_trusted {
            return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
        }
        state.project_settings.check_version()?;
        state.check_resolve_error()?;
        if let Some(error) = &state.project_settings_load_error {
            return Err(SettingsValueError::new(format!(
                "Cannot save project settings because the project settings file failed to load: {error}"
            )));
        }
        let mut project_settings = state.project_settings.typed.clone();
        update(&mut project_settings);
        let snapshot = state
            .project_settings
            .with_edited_settings(project_settings, [field]);
        mark_project_modified(&mut state, field, None);
        let result = self
            .shared
            .persist_scope_edit(&mut state, SettingsScope::Project, snapshot);
        state.modified_project_fields.clear();
        state.modified_project_nested_fields.clear();
        result
    }
}

/// `mark_modified` 的项目作用域版本（两套集合互不影响）。
pub(super) fn mark_project_modified(
    state: &mut ManagerState,
    field: &str,
    nested_key: Option<&str>,
) {
    state.modified_project_fields.insert(field.to_string());
    if let Some(nested_key) = nested_key {
        state
            .modified_project_nested_fields
            .entry(field.to_string())
            .or_default()
            .insert(nested_key.to_string());
    }
}
