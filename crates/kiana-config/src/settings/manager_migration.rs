//! Explicit settings-file migrations with backup, audit, and snapshot refresh.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use kiana_core::text::strip_bom;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::audit::{AuditAction, AuditResult, ConfigAuditEntry};
use super::layers::{ConfigLayer, ConfigLayerSource};
use super::manager_file_loading::stringify_settings_for_write;
use super::manager_state::ScopeSnapshot;
use super::migrations::migrate_settings_for_load;
use super::versioning::{ensure_supported_version, settings_version};
use super::{
    CURRENT_SETTINGS_VERSION, MigrationError, MigrationFileOutcome, MigrationOutcome,
    MigrationReport, SettingsManager, SettingsScope, SettingsStorageError, SettingsValueError,
    VersioningError, audit, migrate_to_current, storage, versioning,
};

impl SettingsManager {
    /// 显式迁移 User 和受信项目的 Local 设置文件，生成备份与审计记录。
    ///
    /// Project 设置文件通常随仓库提交，留待后续的显式命令处理，避免启动时产生无关改动。
    /// 每个文件独立提交。缺失或已是当前版本的文件不产生报告。
    pub fn migrate_files(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<MigrationReport>, MigrationError> {
        let paths = self.read_state().settings_paths.clone();
        let mut reports = Vec::new();
        for (scope, path) in [
            (ConfigLayerSource::User, paths.global),
            (ConfigLayerSource::Local, paths.local),
        ] {
            versioning::check_migration_cancelled(cancel)?;
            if self.load_policy().skip_user_project_local
                || (scope == ConfigLayerSource::Local && !self.is_project_trusted())
            {
                continue;
            }
            let Some(path) = path else {
                continue;
            };
            self.shared.check_writable()?;
            let report = self
                .migrate_file(scope, &path, cancel)
                .map_err(|source| MigrationError::from_storage(&path, source))?;
            if let Some(report) = report {
                reports.push(report);
            }
        }
        Ok(reports)
    }

    fn migrate_file(
        &self,
        scope: ConfigLayerSource,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<MigrationReport>, SettingsStorageError> {
        match fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let audit = audit::audit_path(&self.shared.agent_dir);
        let actor = self.shared.audit_actor;
        if scope == ConfigLayerSource::User {
            // 与权限提交保持相同的锁顺序，并保留已入队的内存编辑。
            let mut state = self.write_state();
            versioning::check_migration_cancelled(cancel)?;
            storage::with_lock_atomic_file(path, true, |target, current| {
                versioning::check_migration_cancelled(cancel)?;
                migrate_file_contents(
                    path,
                    target,
                    current,
                    scope,
                    &audit,
                    actor,
                    cancel,
                    |mut raw, bytes| {
                        if settings_version(&raw)
                            .is_ok_and(|version| version <= CURRENT_SETTINGS_VERSION)
                            && let Some(object) = raw.as_object_mut()
                        {
                            for field in &state.modified_fields {
                                if let Some(value) = state.global_settings.typed.raw(field) {
                                    object.insert(field.clone(), value);
                                } else {
                                    object.shift_remove(field);
                                }
                            }
                        }
                        let load = ScopeSnapshot::from_raw(raw, bytes).map(Some);
                        let mut layers = state.layers_for_update();
                        state.apply_storage_layer(&mut layers, SettingsScope::Global, load);
                        state.publish_refreshed_layers(layers, false);
                    },
                )
            })
        } else {
            reject_local_migration_symlink(path)?;
            versioning::check_migration_cancelled(cancel)?;
            storage::with_lock_atomic_file(path, false, |target, current| {
                // Local 权限编辑也会先取得文件锁，再取得状态锁。
                let mut state = self.write_state();
                versioning::check_migration_cancelled(cancel)?;
                if !state.project_trusted {
                    return Ok(None);
                }
                reject_local_migration_symlink(path)?;
                migrate_file_contents(
                    path,
                    target,
                    current,
                    scope,
                    &audit,
                    actor,
                    cancel,
                    |_, _| {
                        let local = ConfigLayer::load_settings_file(ConfigLayerSource::Local, path);
                        let mut layers = state.layers_for_update();
                        state.apply_read_only_layer(
                            &mut layers,
                            ConfigLayerSource::Local,
                            SettingsScope::Project,
                            local,
                        );
                        state.publish_refreshed_layers(layers, false);
                    },
                )
            })
        }
    }
}

/// 在设置文件的锁内完成迁移，并刷新已替换或版本过新的快照。
#[allow(clippy::too_many_arguments)]
fn migrate_file_contents(
    path: &Path,
    target: &Path,
    current: Option<Vec<u8>>,
    scope: ConfigLayerSource,
    audit: &Path,
    actor: Option<&'static str>,
    cancel: &CancellationToken,
    refresh: impl FnOnce(Value, Vec<u8>),
) -> Result<Option<MigrationReport>, SettingsStorageError> {
    let Some(current) = current else {
        return Ok(None);
    };
    let content =
        std::str::from_utf8(&current).map_err(|error| MigrationError::parse(path, error))?;
    let mut value = kiana_json::js_parse::parse(&strip_bom(content))
        .map_err(|error| MigrationError::parse(path, error))?;
    if !value.is_object() {
        migrate_settings_for_load(&mut value)
            .map_err(|error| MigrationError::parse(path, error))?;
    }
    let outcome = migrate_to_current(&mut value).map_err(|error| match error {
        VersioningError::TooNew { found, supported } => MigrationError::VersionTooNew {
            path: path.to_path_buf(),
            found,
            supported,
        },
        error => MigrationError::parse(path, error),
    });
    let (from, to) = match outcome {
        Ok(MigrationOutcome::Unchanged) => return Ok(None),
        Ok(MigrationOutcome::Migrated { from, to }) => (from, to),
        Err(MigrationError::VersionTooNew {
            found, supported, ..
        }) => {
            refresh(value, current);
            return Ok(Some(MigrationReport {
                scope,
                path: path.to_path_buf(),
                outcome: MigrationFileOutcome::SkippedTooNew { found, supported },
            }));
        }
        Err(error) => return Err(error.into()),
    };
    if actor.is_some()
        && let Ok(audit_target) = fs::canonicalize(audit)
        && fs::canonicalize(target)? == audit_target
    {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "settings and migration audit must use distinct files",
        )
        .into());
    }
    let mut text = stringify_settings_for_write(value.clone(), from, None);
    text.push('\n');
    let entry = actor.map(|actor| {
        ConfigAuditEntry::new(
            actor,
            AuditAction::Migrate,
            Some(scope.as_str().to_owned()),
            AuditResult::Ok,
        )
    });
    // 备份名与审计沿用同一个时间戳，避免写备份跨过毫秒边界时出现差异。
    let ts = match &entry {
        Some(entry) => entry.ts.parse()?,
        None => chrono::Utc::now(),
    };
    versioning::check_migration_cancelled(cancel)?;
    let backup = storage::backup_settings_version(path, from, ts, &current)?;
    let entry = entry.map(|entry| {
        let new_hash = audit::hash_bytes(text.as_bytes());
        entry
            .with_file(Some(path.display().to_string()))
            .with_hashes(Some(audit::hash_bytes(&current)), Some(new_hash.clone()))
            .with_fingerprint(Some(new_hash))
            .with_detail(serde_json::json!({
                "fromVersion": from,
                "toVersion": to,
                "backup": backup.to_string_lossy(),
            }))
    });
    versioning::commit_settings_change(
        target,
        Some(&current),
        text.as_bytes(),
        Some(&backup),
        audit,
        entry.as_ref(),
        cancel,
    )?;
    refresh(value, text.into_bytes());
    storage::retain_settings_version_backups(path)?;
    Ok(Some(MigrationReport {
        scope,
        path: path.to_path_buf(),
        outcome: MigrationFileOutcome::Migrated { from, to, backup },
    }))
}

pub(super) fn reject_local_migration_symlink(path: &Path) -> std::io::Result<()> {
    if path.parent().is_some_and(Path::is_symlink) {
        return Err(std::io::Error::new(
            ErrorKind::PermissionDenied,
            "Local settings directory must not be a symlink",
        ));
    }
    Ok(())
}

pub(super) fn check_writable_version(value: &Value) -> Result<(), SettingsValueError> {
    settings_version(value)
        .and_then(ensure_supported_version)
        .map_err(|error| SettingsValueError::new(error.to_string()))
}
