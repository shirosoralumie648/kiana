//! Shared storage and locked publication of settings edits.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use super::load_policy::{READ_ONLY_SETTINGS_MESSAGE, SettingsLoadPolicy};
use super::manager_file_loading::{
    observed_settings_bytes, prepare_settings_for_write, spread_object,
    stringify_settings_for_write,
};
use super::manager_state::{ManagerState, ScopeSnapshot};
use super::migrations::migrate_shell;
use super::versioning::{settings_bytes_sha256, settings_version};
use super::{SettingsScope, SettingsStorage, SettingsValueError, SettingsWatchSource};

/// 所有 `SettingsManager` 克隆共享的存储和设置状态。
pub(super) struct Shared {
    pub(super) storage: Arc<dyn SettingsStorage>,
    pub(super) agent_dir: PathBuf,
    pub(super) watch_source: Option<SettingsWatchSource>,
    pub(super) audit_actor: Option<&'static str>,
    pub(super) state: RwLock<ManagerState>,
    pub(super) load_policy: SettingsLoadPolicy,
}

impl Shared {
    pub(super) fn check_writable(&self) -> Result<(), SettingsValueError> {
        if self.load_policy.read_only {
            return Err(SettingsValueError::new(READ_ONLY_SETTINGS_MESSAGE));
        }
        Ok(())
    }

    pub(super) fn commit_permissions(
        &self,
        scope: SettingsScope,
        expected: Option<Value>,
        next: Value,
    ) -> Result<(), SettingsValueError> {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.check_project_write(scope)?;
        state.check_resolve_error()?;
        let (settings, load_error) = match scope {
            SettingsScope::Global => (&state.global_settings, &state.global_settings_load_error),
            SettingsScope::Project => (&state.project_settings, &state.project_settings_load_error),
            _ => return Err(scope.read_only_error()),
        };
        settings.check_version()?;
        if let Some(error) = load_error {
            return Err(SettingsValueError::new(format!(
                "Settings file failed to load: {error}"
            )));
        }
        let conflict = || {
            SettingsValueError::new("Permissions settings changed. Reload settings and try again.")
        };
        if settings.typed.raw("permissions") != expected {
            return Err(conflict());
        }
        let mut typed = settings.typed.clone();
        typed.extra.insert("permissions".to_string(), next.clone());
        let snapshot = settings.with_edited_settings(typed, ["permissions"]);
        state.publish_scope_edit(scope, snapshot, |_| {
            let mut written = Vec::new();
            self.storage
                .with_lock_atomic(scope, &mut |current| {
                    let (mut root, backup) = match current {
                        Some(content) if !content.trim().is_empty() => {
                            prepare_settings_for_write(content)?
                        }
                        _ => (Value::Object(serde_json::Map::new()), false),
                    };
                    let version = settings_version(&root)?;
                    let object = root.as_object_mut().ok_or_else(|| {
                        SettingsValueError::new("Settings file must contain a JSON object")
                    })?;
                    let permissions = object
                        .get("permissions")
                        .filter(|value| version != 0 || !value.is_null());
                    if permissions != expected.as_ref() {
                        return Err(Box::new(conflict()));
                    }
                    object.insert("permissions".to_string(), next.clone());
                    if backup {
                        self.backup_before_shell_migration(scope);
                    }
                    let text = stringify_settings_for_write(root, version, current);
                    written = text.as_bytes().to_vec();
                    Ok(Some(text))
                })
                .map_err(|error| SettingsValueError::new(error.to_string()))?;
            Ok(Some(written))
        })
    }

    /// 解析候选层栈后再写文件，写成功才能发布新的设置快照。
    pub(super) fn persist_scope_edit(
        &self,
        state: &mut ManagerState,
        scope: SettingsScope,
        snapshot: ScopeSnapshot,
    ) -> Result<(), SettingsValueError> {
        let (load_error, path, fields, nested_fields) = match scope {
            SettingsScope::Global => (
                &state.global_settings_load_error,
                state.settings_paths.global.clone(),
                &state.modified_fields,
                &state.modified_nested_fields,
            ),
            SettingsScope::Project => (
                &state.project_settings_load_error,
                state.settings_paths.project.clone(),
                &state.modified_project_fields,
                &state.modified_project_nested_fields,
            ),
            _ => return Err(scope.read_only_error()),
        };
        let can_write = load_error.is_none();
        let fields = fields.clone();
        let nested_fields = nested_fields.clone();
        state.publish_scope_edit(scope, snapshot, |snapshot| {
            if can_write {
                self.persist_scoped_settings(
                    scope,
                    snapshot,
                    path.as_deref(),
                    &fields,
                    &nested_fields,
                )
                .map(Some)
            } else {
                Ok(None)
            }
        })
    }

    /// 在存储锁内核对原始字节，只覆盖当前编辑修改的字段，再原子写回。
    fn persist_scoped_settings(
        &self,
        scope: SettingsScope,
        snapshot: &ScopeSnapshot,
        path: Option<&Path>,
        modified_fields: &IndexSet<String>,
        modified_nested_fields: &IndexMap<String, IndexSet<String>>,
    ) -> Result<Vec<u8>, SettingsValueError> {
        let expected = snapshot
            .original_bytes
            .as_deref()
            .map(settings_bytes_sha256);
        let snapshot = serde_json::to_value(&snapshot.typed).map_err(|error| {
            SettingsValueError::new(format!("Failed to serialize settings: {error}"))
        })?;
        let mut written = Vec::new();
        self.storage
            .with_lock_atomic(scope, &mut |current| {
                let current_hash = current
                    .map(|text| {
                        observed_settings_bytes(text, path)
                            .map(|bytes| settings_bytes_sha256(&bytes))
                    })
                    .transpose()?;
                if current_hash != expected {
                    return Err(Box::new(SettingsValueError::new(
                        "settings_conflict: Settings file changed. Reload settings and try again.",
                    )));
                }
                let (current_value, backup) = match current {
                    Some(content) if !content.is_empty() => prepare_settings_for_write(content)?,
                    _ => (Value::Object(serde_json::Map::new()), false),
                };
                let version = settings_version(&current_value)?;
                let current_map = spread_object(current_value);
                let mut merged = current_map.clone();

                let snapshot_object = match &snapshot {
                    Value::Object(object) => object.clone(),
                    _ => serde_json::Map::new(),
                };

                for field in modified_fields {
                    let value = snapshot_object.get(field);
                    let nested_modified = modified_nested_fields.get(field);
                    if field == "shell"
                        && let Some(nested_modified) = nested_modified
                    {
                        // 清除成员后快照可能已省略整个 shell 对象，仍需保留磁盘上的其它成员。
                        let mut shell = current_map
                            .get(field)
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        for key in nested_modified {
                            if let Some(member) = value.and_then(|shell| shell.get(key)) {
                                shell.insert(key.clone(), member.clone());
                            } else {
                                shell.shift_remove(key);
                            }
                        }
                        if shell.is_empty() {
                            merged.shift_remove(field);
                        } else {
                            merged.insert(field.clone(), Value::Object(shell));
                        }
                        continue;
                    }
                    // TS: `typeof value === "object" && value !== null`（数组也算对象）。
                    let nested_object = match value {
                        Some(Value::Object(_)) | Some(Value::Array(_)) => {
                            value.map(|value| spread_object(value.clone()))
                        }
                        _ => None,
                    };
                    if let (Some(nested_modified), Some(in_memory_nested)) =
                        (nested_modified, nested_object)
                    {
                        // `currentFileSettings[field] ?? {}`（对象或数组都用 JS 展开语义）。
                        let base_nested = match current_map.get(field) {
                            Some(value) => spread_object(value.clone()),
                            None => serde_json::Map::new(),
                        };
                        let mut merged_nested = base_nested;
                        for nested_key in nested_modified {
                            match in_memory_nested.get(nested_key) {
                                Some(nested_value) => {
                                    merged_nested.insert(nested_key.clone(), nested_value.clone());
                                }
                                None => {
                                    merged_nested.shift_remove(nested_key);
                                }
                            }
                        }
                        merged.insert(field.clone(), Value::Object(merged_nested));
                    } else {
                        match value {
                            Some(value) => {
                                merged.insert(field.clone(), value.clone());
                            }
                            None => {
                                merged.shift_remove(field);
                            }
                        }
                    }
                }

                if backup {
                    // shell setter 可能已把阻止迁移的非对象值替换掉，这里补做迁移。
                    migrate_shell(&mut merged);
                    self.backup_before_shell_migration(scope);
                }
                let text = stringify_settings_for_write(Value::Object(merged), version, current);
                written = text.as_bytes().to_vec();
                Ok(Some(text))
            })
            .map_err(|error| SettingsValueError::new(error.to_string()))?;
        Ok(written)
    }

    pub(super) fn backup_before_shell_migration(&self, scope: SettingsScope) {
        if let Err(error) = self.storage.backup_before_shell_migration(scope) {
            crate::logging::log(
                crate::logging::LogLevel::Warn,
                "settings",
                &format!("Failed to back up {scope} settings before shell migration: {error}"),
            );
        }
    }
}
