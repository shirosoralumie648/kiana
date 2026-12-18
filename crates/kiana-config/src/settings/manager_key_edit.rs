//! 提供按键路径查询、更新和删除设置的入口。通过文件指纹检查读写之间是否有外部修改。

use std::path::Path;

use serde_json::Value;

use super::audit::{AuditAction, AuditResult, ConfigAuditEntry};
use super::layers::{ConfigLayer, ConfigLayerSource, canonical_json};
use super::manager::SettingsManager;
use super::manager_file_loading::{
    has_hook_trust_values, observed_settings_bytes, prepare_settings_for_write,
    preserve_hook_trust_values, read_settings_file_bytes, spread_object,
    stringify_settings_with_version_first, try_load_from_storage,
};
use super::manager_key_validation::{
    audit_rejection_reason, edit_settings_key, settings_value_at, split_settings_key_path,
    validate_settings_key,
};
use super::manager_migration::reject_local_migration_symlink;
use super::manager_state::{EffectiveSettings, ManagerState, ScopeSnapshot};
use super::manager_types::{
    FingerprintConflict, FingerprintExpectation, KeyValueInfo, SetOutcome, SettingsScope,
    SettingsValueError,
};
use super::migrations::migrate_shell;
use super::storage::SettingsStorageError;
use super::versioning::settings_bytes_sha256;
use super::{audit, schema, storage};

impl SettingsManager {
    /// 查询运行期合并值，或只读取显式指定的作用域。单层文件读取失败时返回空值。
    pub fn get_key_info(&self, key_path: &str, scope: Option<SettingsScope>) -> KeyValueInfo {
        let mut info = KeyValueInfo {
            key: key_path.to_owned(),
            value: None,
            origin: None,
            scope,
            file: None,
            fingerprint: None,
        };
        let Some(path) = split_settings_key_path(key_path) else {
            return info;
        };
        if let Some(scope) = scope {
            self.read_scoped_key(&mut info, scope, &path);
            return info;
        }

        let (layers, resolved, _) = self.resolved_with_layers();
        info.value = settings_value_at(resolved.value(), &path).cloned();
        if info.value.is_some() {
            info.origin = resolved.origin(key_path);
            info.file = layers
                .layers()
                .iter()
                .rev()
                .find(|layer| Some(layer.source) == info.origin)
                .and_then(|layer| layer.path.clone());
            info.fingerprint = info
                .file
                .as_deref()
                .and_then(|path| read_settings_file_bytes(path).ok().flatten())
                .map(|bytes| settings_bytes_sha256(&bytes));
        }
        info
    }

    fn read_scoped_key(&self, info: &mut KeyValueInfo, scope: SettingsScope, path: &[String]) {
        let source = scope.layer_source();
        let state = self.read_state();
        let file = state.settings_paths.for_scope(scope).map(Path::to_path_buf);
        if file.is_none() && !matches!(scope, SettingsScope::Global | SettingsScope::Project) {
            if let Some(value) = state
                .layers
                .layers()
                .iter()
                .rev()
                .find(|layer| layer.source == source)
                .and_then(|layer| settings_value_at(&layer.value, path))
            {
                info.value = Some(value.clone());
                info.origin = Some(source);
            }
            return;
        }
        drop(state);

        let (raw, fingerprint) = if matches!(scope, SettingsScope::Global | SettingsScope::Project)
        {
            let Ok(Some(snapshot)) =
                try_load_from_storage(&*self.shared.storage, scope, file.as_deref())
            else {
                return;
            };
            let fingerprint = file.as_ref().and_then(|_| {
                snapshot
                    .original_bytes
                    .as_deref()
                    .map(settings_bytes_sha256)
            });
            (snapshot.raw, fingerprint)
        } else {
            let Some(file) = file.as_deref() else {
                return;
            };
            let Ok(Some(bytes)) = read_settings_file_bytes(file) else {
                return;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return;
            };
            let Ok(layer) = ConfigLayer::parse_settings_file(source, file, text) else {
                return;
            };
            (layer.value, Some(settings_bytes_sha256(&bytes)))
        };
        if let Some(value) = settings_value_at(&raw, path) {
            info.value = Some(value.clone());
            info.origin = Some(source);
            info.file = file;
            info.fingerprint = fingerprint;
        }
    }

    /// 查询当前文件原始字节的 SHA-256 摘要。文件缺失时返回 `None`。
    ///
    /// 没有文件路径的 Global 或 Project 后端返回其当前存储内容的摘要。
    pub fn fingerprint_of_file(
        &self,
        scope: SettingsScope,
    ) -> Result<Option<String>, SettingsValueError> {
        let file = self
            .read_state()
            .settings_paths
            .for_scope(scope)
            .map(Path::to_path_buf);
        if let Some(file) = file {
            return read_settings_file_bytes(&file)
                .map(|bytes| bytes.map(|bytes| settings_bytes_sha256(&bytes)))
                .map_err(|error| SettingsValueError::new(error.to_string()));
        }
        if !matches!(scope, SettingsScope::Global | SettingsScope::Project) {
            return Ok(None);
        }
        let mut fingerprint = None;
        self.shared
            .storage
            .with_lock(scope, &mut |current| {
                fingerprint = current.map(|text| settings_bytes_sha256(text.as_bytes()));
                Ok(None)
            })
            .map_err(|error| SettingsValueError::new(error.to_string()))?;
        Ok(fingerprint)
    }

    /// 校验并原子设置对象成员，已有相同值时保留文件字节及修改时间。
    pub fn set_value(
        &self,
        scope: SettingsScope,
        key_path: &str,
        value: Value,
        expected: &FingerprintExpectation,
    ) -> Result<SetOutcome, SettingsValueError> {
        self.edit_value(scope, key_path, Some(value), expected)
    }

    /// 原子移除对象成员。键缺失时返回原指纹，文件缺失时也不会创建设置文件。
    pub fn unset_value(
        &self,
        scope: SettingsScope,
        key_path: &str,
        expected: &FingerprintExpectation,
    ) -> Result<SetOutcome, SettingsValueError> {
        self.edit_value(scope, key_path, None, expected)
    }

    fn edit_value(
        &self,
        scope: SettingsScope,
        key_path: &str,
        value: Option<Value>,
        expected: &FingerprintExpectation,
    ) -> Result<SetOutcome, SettingsValueError> {
        let mut result = self.edit_value_inner(scope, key_path, value.as_ref(), expected);
        let Some(actor) = self.shared.audit_actor else {
            return result.map(|edit| edit.outcome);
        };
        let scope_name = Some(scope.as_str().to_owned());
        let entry = match &result {
            Ok(edit) => {
                let (action, status) = match (edit.outcome.modified, value.is_some()) {
                    (false, _) => (AuditAction::Noop, AuditResult::Noop),
                    (true, true) => (AuditAction::Write, AuditResult::Ok),
                    (true, false) => (AuditAction::Unset, AuditResult::Ok),
                };
                let entry = ConfigAuditEntry::new(actor, action, scope_name, status)
                    .with_hashes(edit.old_hash.clone(), edit.new_hash.clone())
                    .with_fingerprint(edit.outcome.fingerprint.as_deref().map(audit::format_hash));
                if let Some(value) = value.as_ref().filter(|_| edit.outcome.modified) {
                    let (kind, length) = match value {
                        Value::String(string) => ("string", string.chars().count()),
                        Value::Number(_) => ("number", 0),
                        Value::Bool(_) => ("boolean", 0),
                        Value::Array(array) => ("array", array.len()),
                        Value::Object(object) => ("object", object.len()),
                        Value::Null => ("null", 0),
                    };
                    entry.with_detail(serde_json::json!({"valueType": kind, "valueLength": length}))
                } else {
                    entry
                }
            }
            Err(error) => {
                if let Some(actual) = error.conflict_actual_fingerprint() {
                    let expected = match expected {
                        FingerprintExpectation::Sha256(hash) => Some(audit::format_hash(hash)),
                        FingerprintExpectation::Any | FingerprintExpectation::Absent => None,
                    };
                    let actual = actual.map(audit::format_hash);
                    ConfigAuditEntry::new(
                        actor,
                        AuditAction::Conflict,
                        scope_name,
                        AuditResult::Conflict,
                    )
                    .with_hashes(None, value.as_ref().map(audit::hash_value))
                    .with_detail(serde_json::json!({"expected": expected, "actual": actual}))
                    .with_fingerprint(actual)
                } else if let Some(reason) = audit_rejection_reason(error.message()) {
                    ConfigAuditEntry::new(
                        actor,
                        AuditAction::Rejected,
                        scope_name,
                        AuditResult::Rejected,
                    )
                    .with_detail(serde_json::json!({"reason": reason}))
                } else {
                    return result.map(|edit| edit.outcome);
                }
            }
        }
        .with_file(self.read_state().settings_paths.diagnostic_path(scope))
        .with_key(Some(key_path.to_owned()));
        if let Err(error) = audit::append(&self.shared.agent_dir, &entry)
            && let Ok(edit) = &mut result
        {
            edit.outcome.audit_warning =
                Some(format!("配置审计记录未写入（{error}），设置已保存。"));
        }
        result.map(|edit| edit.outcome)
    }

    fn edit_value_inner(
        &self,
        scope: SettingsScope,
        key_path: &str,
        value: Option<&Value>,
        expected: &FingerprintExpectation,
    ) -> Result<EditOutcome, SettingsValueError> {
        self.shared.check_writable()?;
        if !matches!(
            scope,
            SettingsScope::Global | SettingsScope::Project | SettingsScope::Local
        ) {
            return Err(scope.read_only_error());
        }
        let path = split_settings_key_path(key_path).ok_or_else(|| {
            SettingsValueError::new(format!(
                "unknown-field：设置键 `{key_path}` 的路径无效。建议检查键名和转义。"
            ))
        })?;
        if path[0] == "settingsVersion" {
            return Err(SettingsValueError::new(
                "read-only：settingsVersion 由设置迁移机制维护。",
            ));
        }
        if path[0] == "hookTrust" && scope != SettingsScope::Global && value.is_some() {
            return Err(SettingsValueError::new(
                "hook_trust_in_project_layer_ignored: Only user settings can approve hooks.",
            ));
        }
        if path[0] == "workEngagement" && scope != SettingsScope::Global && value.is_some() {
            return Err(SettingsValueError::new(
                "work_engagement_in_project_layer_ignored: Personal PM routing and budget are user settings.",
            ));
        }
        if let Some(value) = value {
            validate_settings_key(&path, value)?;
        }
        let normalized_trust = value
            .filter(|_| path[0] == "hookTrust")
            .and_then(schema::normalized_hook_trust);
        let edit = KeyEdit {
            scope,
            path: &path,
            value: normalized_trust.as_ref().or(value),
            expected,
        };
        if scope == SettingsScope::Local {
            return self.edit_local_value(&edit);
        }

        let mut state = self.write_state();
        state.check_project_write(scope)?;
        state.check_resolve_error()?;
        let file = state.settings_paths.for_scope(scope);
        let mut outcome = EditOutcome {
            outcome: SetOutcome {
                modified: false,
                fingerprint: None,
                audit_warning: None,
            },
            old_hash: None,
            new_hash: None,
        };
        let mut prepared = None;
        self.shared
            .storage
            .with_lock_atomic(scope, &mut |current| {
                let bytes = current
                    .map(|text| observed_settings_bytes(text, file))
                    .transpose()?;
                let (result, next) = edit.prepare(&state, bytes.as_deref())?;
                outcome = result;
                if let Some(next) = next {
                    if next.backup {
                        self.shared.backup_before_shell_migration(scope);
                    }
                    let text = next.text.clone();
                    prepared = Some(next);
                    Ok(Some(text))
                } else {
                    Ok(None)
                }
            })
            .map_err(SettingsValueError::from_edit_storage_error)?;
        if let Some(next) = prepared {
            next.publish(&mut state, scope);
        }
        Ok(outcome)
    }

    fn edit_local_value(&self, edit: &KeyEdit<'_>) -> Result<EditOutcome, SettingsValueError> {
        let path = {
            let state = self.read_state();
            state.check_project_write(SettingsScope::Local)?;
            state
                .settings_paths
                .local
                .clone()
                .ok_or_else(|| SettingsValueError::new("Local 作用域需要文件存储后端。"))?
        };
        reject_local_migration_symlink(&path)
            .map_err(|error| SettingsValueError::new(error.to_string()))?;
        // Local 权限更新先持文件锁，再取状态锁；这里沿用同一顺序，避免锁互相等待。
        storage::with_lock_atomic_file(&path, false, |target, current| {
            let mut state = self.write_state();
            state.check_project_write(SettingsScope::Local)?;
            state.check_resolve_error()?;
            reject_local_migration_symlink(&path)?;
            let (outcome, next) = edit.prepare(&state, current.as_deref())?;
            if let Some(next) = next {
                if next.backup {
                    storage::backup_settings_before_shell_migration(target)?;
                }
                storage::write_settings_atomic(target, next.text.as_bytes())?;
                next.publish(&mut state, SettingsScope::Local);
            }
            Ok(outcome)
        })
        .map_err(SettingsValueError::from_edit_storage_error)
    }
}

struct KeyEdit<'a> {
    scope: SettingsScope,
    path: &'a [String],
    value: Option<&'a Value>,
    expected: &'a FingerprintExpectation,
}

struct EditOutcome {
    outcome: SetOutcome,
    old_hash: Option<String>,
    new_hash: Option<String>,
}

struct PreparedKeyEdit {
    text: String,
    snapshot: ScopeSnapshot,
    effective: EffectiveSettings,
    backup: bool,
}

impl KeyEdit<'_> {
    /// 在存储锁内核对期望指纹，从当前磁盘内容构建候选快照。
    fn prepare(
        &self,
        state: &ManagerState,
        current: Option<&[u8]>,
    ) -> Result<(EditOutcome, Option<PreparedKeyEdit>), SettingsStorageError> {
        let fingerprint = current.map(settings_bytes_sha256);
        match self.expected {
            FingerprintExpectation::Any => {}
            FingerprintExpectation::Absent if fingerprint.is_none() => {}
            FingerprintExpectation::Sha256(expected)
                if fingerprint
                    .as_deref()
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(expected)) => {}
            expected => {
                let expected = match expected {
                    FingerprintExpectation::Any | FingerprintExpectation::Absent => "无文件",
                    FingerprintExpectation::Sha256(hash) => hash,
                };
                let actual = fingerprint.as_deref().unwrap_or("无文件");
                return Err(SettingsValueError {
                    message: format!(
                        "config_conflict：设置文件指纹不匹配（期望 {expected}，实际 {actual}）。"
                    ),
                    conflict: Some(FingerprintConflict {
                        actual: fingerprint,
                    }),
                }
                .into());
            }
        }
        let file = state.settings_paths.for_scope(self.scope);
        if let Some(file) = file {
            storage::settings_write_permissions(file, self.scope == SettingsScope::Global)?;
        }

        let current = current.map(String::from_utf8_lossy);
        let (raw, backup) = match current.as_deref() {
            Some(text) if !text.trim().is_empty() => prepare_settings_for_write(text)?,
            _ => (Value::Object(serde_json::Map::new()), false),
        };
        let mut root = Value::Object(spread_object(raw));
        let previous = settings_value_at(&root, self.path);
        let unchanged = match (previous, self.value) {
            (Some(previous), Some(value)) => canonical_json(previous) == canonical_json(value),
            (None, None) => true,
            _ => false,
        };
        let old_hash = previous.map(audit::hash_value);
        if unchanged {
            return Ok((
                EditOutcome {
                    outcome: SetOutcome {
                        modified: false,
                        fingerprint,
                        audit_warning: None,
                    },
                    old_hash: old_hash.clone(),
                    new_hash: old_hash,
                },
                None,
            ));
        }
        edit_settings_key(&mut root, self.path, self.value)?;
        if backup {
            migrate_shell(root.as_object_mut().expect("settings root is an object"));
        }
        // 单键 API 写回时总是将版本字段置于首位。
        let preserve_trust = has_hook_trust_values(&root);
        let mut text = stringify_settings_with_version_first(root);
        if preserve_trust && let Some(current) = current.as_deref() {
            preserve_hook_trust_values(current, &mut text);
        }
        let bytes = text.as_bytes().to_vec();
        let fingerprint = Some(settings_bytes_sha256(&bytes));
        let snapshot = ScopeSnapshot::from_raw(kiana_json::parse(&text)?, bytes)?;
        let mut layers = state.layers_for_update();
        let mut layer = ConfigLayer::new(self.scope.layer_source(), snapshot.raw.clone());
        if let Some(path) = file {
            layer = layer.with_path(path);
        }
        layers.replace_layer(layer);
        if state.legacy_overrides {
            layers.remove_source(ConfigLayerSource::CliFlag);
        }
        let effective = state
            .prepare_effective(layers)
            .map_err(|(_, error)| SettingsValueError::new(error.to_string()))?;
        Ok((
            EditOutcome {
                outcome: SetOutcome {
                    modified: true,
                    fingerprint,
                    audit_warning: None,
                },
                old_hash,
                new_hash: self.value.map(audit::hash_value),
            },
            Some(PreparedKeyEdit {
                text,
                snapshot,
                effective,
                backup,
            }),
        ))
    }
}

impl PreparedKeyEdit {
    fn publish(self, state: &mut ManagerState, scope: SettingsScope) {
        state.publish_effective(self.effective);
        state.legacy_overrides = false;
        match scope {
            SettingsScope::Global => {
                state.global_settings = self.snapshot;
                state.global_settings_load_error = None;
                state.modified_fields.clear();
                state.modified_nested_fields.clear();
            }
            SettingsScope::Project => {
                state.project_settings = self.snapshot;
                state.project_settings_load_error = None;
                state.modified_project_fields.clear();
                state.modified_project_nested_fields.clear();
            }
            SettingsScope::Local => {
                state
                    .layer_load_diagnostics
                    .remove(&ConfigLayerSource::Local);
            }
            _ => unreachable!("only writable scopes can publish a key edit"),
        }
        state.file_layers_revision += 1;
    }
}
