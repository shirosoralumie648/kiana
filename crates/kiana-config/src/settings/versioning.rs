//! 设置文件的格式版本及逐版本内存迁移。

use std::path::PathBuf;

use serde_json::{Map, Value};

use super::{SettingsStorageError, layers::ConfigLayerSource, migrations::migrate_legacy_fields};

/// 当前支持的最高设置文件版本。
pub const CURRENT_SETTINGS_VERSION: u64 = 1;

/// 纯内存迁移的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationOutcome {
    Unchanged,
    Migrated { from: u64, to: u64 },
}

/// 设置文件声明了无法迁移的版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VersioningError {
    #[error("settingsVersion must be a non-negative integer")]
    InvalidVersion,
    #[error("settings_version_too_new: found version {found}, supported version {supported}")]
    TooNew { found: u64, supported: u64 },
}

/// 一份设置文件的显式迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub scope: ConfigLayerSource,
    pub path: PathBuf,
    pub outcome: MigrationFileOutcome,
}

/// 文件已迁移，或因版本过新被跳过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationFileOutcome {
    Migrated { from: u64, to: u64, backup: PathBuf },
    SkippedTooNew { found: u64, supported: u64 },
}

/// 显式迁移设置文件时遇到的错误。
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("settings migration cancelled")]
    Cancelled,
    #[error("settings migration failed for {path}: {source}")]
    File {
        path: PathBuf,
        #[source]
        source: SettingsStorageError,
    },
    #[error(transparent)]
    ReadOnly(#[from] super::SettingsValueError),
}

pub(super) fn settings_version(value: &Value) -> Result<u64, VersioningError> {
    let Some(version) = value.get("settingsVersion") else {
        return Ok(0);
    };
    version
        .as_u64()
        .or_else(|| {
            let number = version.as_f64()?;
            // JSON 解析器可能用浮点表示大整数。超出 u64 的版本按其上界报告，仍拒绝改写。
            (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
        })
        .ok_or(VersioningError::InvalidVersion)
}

pub(super) fn ensure_supported_version(found: u64) -> Result<(), VersioningError> {
    if found > CURRENT_SETTINGS_VERSION {
        return Err(VersioningError::TooNew {
            found,
            supported: CURRENT_SETTINGS_VERSION,
        });
    }
    Ok(())
}

/// 将对象原地迁移到当前版本。非对象、当前版本及出错的输入保持原样。
pub fn migrate_to_current(value: &mut Value) -> Result<MigrationOutcome, VersioningError> {
    if !value.is_object() {
        return Ok(MigrationOutcome::Unchanged);
    }
    let from = settings_version(value)?;
    ensure_supported_version(from)?;
    if from == CURRENT_SETTINGS_VERSION {
        return Ok(MigrationOutcome::Unchanged);
    }
    let object = value.as_object_mut().expect("checked object");
    migrate_legacy_fields(object);
    let mut stamped = Map::new();
    stamped.insert(
        "settingsVersion".to_string(),
        CURRENT_SETTINGS_VERSION.into(),
    );
    stamped.extend(
        std::mem::take(object)
            .into_iter()
            .filter(|(key, value)| key != "settingsVersion" && !value.is_null()),
    );
    *object = stamped;
    Ok(MigrationOutcome::Migrated {
        from,
        to: CURRENT_SETTINGS_VERSION,
    })
}
