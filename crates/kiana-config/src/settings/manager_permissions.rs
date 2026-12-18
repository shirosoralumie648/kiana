//! 将项目共享权限与本机权限分别更新到各自的设置层，防止本机决定写入共享文件。

use std::fs;
use std::io::ErrorKind;

use kiana_core::text::strip_bom;
use serde_json::Value;

use super::layers::{ConfigLayer, ConfigLayerSource};
use super::manager::{SettingsManager, mark_modified};
use super::manager_migration::check_writable_version;
use super::manager_types::{PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsScope, SettingsValueError};
use super::permissions;

impl SettingsManager {
    /// 原子更新项目 settings 里的 `permissions` 对象。
    ///
    /// 供第 1 周的「总是允许（项目）」写回使用：只修改 `permissions` 这一个顶层键，
    /// 磁盘上的其它字段与键序由选择性持久化保留。
    ///
    /// 项目未受信时返回 [`PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]；项目 settings 文件
    /// 加载失败（损坏 JSON 等）时返回错误且不更新内存/磁盘——调用方必须 fail-closed，
    /// 不能把“写不进去”报告成“已记住”。
    pub fn update_project_permissions(
        &self,
        update: impl FnOnce(Option<&Value>) -> Value,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("permissions", |settings| {
            let current = settings.raw("permissions");
            let next = update(current.as_ref());
            settings.extra.insert("permissions".to_string(), next);
        })
    }

    /// 读改写本项目的 Local 权限，成功写盘后刷新缓存的 Local 层。
    pub fn update_local_permissions(
        &self,
        update: impl FnOnce(&mut Value) -> Result<bool, SettingsValueError>,
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let path = {
            let state = self.read_state();
            if !state.project_trusted {
                return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
            }
            if let Some(layer) = state
                .current_layers()
                .layers()
                .iter()
                .find(|layer| layer.source == ConfigLayerSource::Local)
            {
                check_writable_version(&layer.value)?;
            }
            state.check_resolve_error()?;
            state.settings_paths.local.clone().ok_or_else(|| {
                SettingsValueError::new("Local settings require a file-backed settings manager")
            })?
        };

        let mut changed_state = None;
        permissions::update_permissions_file(&path, |permissions| {
            // 此时 Local 文件已持锁，重新检查外部写入的新版本。
            match fs::read_to_string(&path) {
                Ok(text) if !text.trim().is_empty() => {
                    let value = kiana_json::js_parse::parse(&strip_bom(&text))
                        .map_err(|error| SettingsValueError::new(error.message))?;
                    check_writable_version(&value)?;
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(SettingsValueError::new(error.to_string())),
            }
            // Validation can read this manager. Take the write lock afterward and keep it
            // through the file commit and cache refresh so trust cannot change between them.
            if !update(permissions)? {
                return Ok(false);
            }
            let state = self.write_state();
            if !state.project_trusted {
                return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
            }
            state.check_resolve_error()?;
            changed_state = Some(state);
            Ok(true)
        })?;
        if let Some(mut state) = changed_state
            && !self.load_policy().skip_user_project_local
        {
            let local = ConfigLayer::load_settings_file(ConfigLayerSource::Local, &path);
            let mut layers = state.layers_for_update();
            state.apply_read_only_layer(
                &mut layers,
                ConfigLayerSource::Local,
                SettingsScope::Project,
                local,
            );
            state.publish_refreshed_layers(layers, false);
        }
        Ok(())
    }

    /// 当前项目作用域里的 `permissions` 对象（不做 global 合并）。
    pub fn project_permissions(&self) -> Option<Value> {
        self.read_state().project_settings.typed.raw("permissions")
    }

    /// 原子更新全局 settings 里的 `permissions` 对象（`/permissions` 面板的 User 作用域）。
    ///
    /// 与 [`Self::update_project_permissions`] 一样只修改 `permissions` 这一个顶层键，
    /// 磁盘上的其它字段与键序由选择性持久化保留。全局 settings 文件加载失败时返回错误
    /// 且不更新内存/磁盘——写回路径必须 fail-closed，不能覆盖损坏的文件。
    pub fn update_global_permissions(
        &self,
        update: impl FnOnce(Option<&Value>) -> Value,
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        {
            let mut state = self.write_state();
            state.global_settings.check_version()?;
            if let Some(error) = &state.global_settings_load_error {
                return Err(SettingsValueError::new(format!(
                    "Cannot save global settings because the global settings file failed to load: {error}"
                )));
            }
            self.mutate_global_locked(&mut state, |state| {
                let current = state.global_settings.typed.raw("permissions");
                let next = update(current.as_ref());
                state
                    .global_settings
                    .typed
                    .extra
                    .insert("permissions".to_string(), next);
                mark_modified(state, "permissions", None);
                true
            })?;
        }
        Ok(())
    }

    /// 比较权限对象并提交修改，写盘成功后才更新内存。
    pub async fn commit_permissions(
        &self,
        scope: SettingsScope,
        expected: Option<Value>,
        next: Value,
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        self.shared.commit_permissions(scope, expected, next)
    }
}
