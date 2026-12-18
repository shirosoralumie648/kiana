//! 把设置作用域映射到文件和存储后端，保留用于错误定位的实际配置路径。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::layers::{ConfigLayer, ConfigLayerSource, ConfigPaths, LayerLoadError};
use super::load_policy::SettingsLoadPolicy;
use super::manager_file_loading::try_load_from_storage;
use super::manager_state::ScopeSnapshot;
use super::manager_types::{SettingsError, SettingsScope, SettingsValueError};
use super::storage::{
    FileSettingsStorage, SettingsLockCallback, SettingsStorage, SettingsStorageError,
};
use super::{layers, managed_mdm, storage};

/// 各作用域的文件与诊断路径。
///
/// `create*` 会填入真实路径；`from_storage*` 不知道后端对应哪个文件，两者都是 `None`，
/// 因此这些 manager 记录的错误条目 `SettingsError::path` 也为 `None`。
#[derive(Clone, Default)]
pub(super) struct SettingsPaths {
    pub(super) global: Option<PathBuf>,
    pub(super) project: Option<PathBuf>,
    pub(super) local: Option<PathBuf>,
    policy: Vec<(ConfigLayerSource, PathBuf)>,
    pub(super) mdm_reader: Option<Arc<dyn managed_mdm::MdmPolicyReader>>,
}

impl SettingsPaths {
    pub(super) fn for_files(
        cwd: &Path,
        global: PathBuf,
        project: PathBuf,
        paths: &ConfigPaths,
    ) -> Self {
        Self {
            global: Some(global),
            project: Some(project),
            local: ConfigLayerSource::Local.standard_path_with(paths, cwd),
            mdm_reader: None,
            policy: ConfigLayerSource::ALL
                .into_iter()
                .filter(|source| source.is_policy_source())
                .filter_map(|source| {
                    source.standard_path_with(paths, cwd).map(|path| {
                        let absolute_path = std::path::absolute(&path).unwrap_or(path);
                        (source, absolute_path)
                    })
                })
                .collect(),
        }
    }

    pub(super) fn for_scope(&self, scope: SettingsScope) -> Option<&Path> {
        match scope {
            SettingsScope::Global => self.global.as_deref(),
            SettingsScope::Project => self.project.as_deref(),
            SettingsScope::Local => self.local.as_deref(),
            scope => self
                .policy
                .iter()
                .find(|(source, _)| *source == scope.layer_source())
                .map(|(_, path)| path.as_path()),
        }
    }

    pub(super) fn diagnostic_path(&self, scope: SettingsScope) -> Option<String> {
        self.for_scope(scope).map(|path| path.display().to_string())
    }
}

/// 支持显式注入的 User 文件路径。Project 复用标准后端。
pub(super) struct ConfigPathSettingsStorage {
    pub(super) user_path: PathBuf,
    pub(super) project: FileSettingsStorage,
}

impl SettingsStorage for ConfigPathSettingsStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        match scope {
            SettingsScope::Global => storage::with_lock_file_read(&self.user_path, f),
            _ => self.project.with_lock(scope, f),
        }
    }

    fn with_lock_atomic(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        match scope {
            SettingsScope::Global => storage::with_lock_file_write(&self.user_path, true, f),
            _ => self.project.with_lock_atomic(scope, f),
        }
    }

    fn backup_before_shell_migration(&self, scope: SettingsScope) -> std::io::Result<()> {
        match scope {
            SettingsScope::Global => {
                storage::backup_settings_before_shell_migration(&self.user_path)
            }
            _ => self.project.backup_before_shell_migration(scope),
        }
    }
}

pub(super) type StorageLayerLoad = Result<Option<ScopeSnapshot>, SettingsValueError>;
pub(super) type ReadOnlyLayerLoad = Result<Option<ConfigLayer>, LayerLoadError>;

pub(super) struct GlobalLayersLoad {
    pub(super) policy: Vec<(ConfigLayerSource, PathBuf, layers::PolicyLoad)>,
    pub(super) user: StorageLayerLoad,
}

impl GlobalLayersLoad {
    pub(super) fn read(
        storage: &dyn SettingsStorage,
        paths: &SettingsPaths,
        load_policy: SettingsLoadPolicy,
    ) -> Self {
        let reader = paths
            .mdm_reader
            .as_deref()
            .unwrap_or(&managed_mdm::PlatformMdmPolicyReader);
        let policy = paths
            .policy
            .iter()
            .map(|(source, path)| {
                (
                    *source,
                    path.clone(),
                    layers::PolicyLoad::for_manager(*source, path, reader),
                )
            })
            .collect();
        let user = if load_policy.skip_user_project_local {
            Ok(None)
        } else {
            try_load_from_storage(storage, SettingsScope::Global, paths.global.as_deref())
        };
        Self { policy, user }
    }
}

pub(super) struct ProjectLayersLoad {
    pub(super) project: StorageLayerLoad,
    pub(super) local: ReadOnlyLayerLoad,
}

impl ProjectLayersLoad {
    pub(super) fn untrusted() -> Self {
        Self {
            project: Ok(None),
            local: Ok(None),
        }
    }

    pub(super) fn read(
        storage: &dyn SettingsStorage,
        paths: &SettingsPaths,
        enabled: bool,
        should_read_local: impl FnOnce() -> bool,
    ) -> Self {
        if !enabled {
            return Self::untrusted();
        }
        let project =
            try_load_from_storage(storage, SettingsScope::Project, paths.project.as_deref());
        let local = match paths.local.as_deref().filter(|_| should_read_local()) {
            Some(path) => ConfigLayer::load_settings_file(ConfigLayerSource::Local, path),
            None => Ok(None),
        };
        Self { project, local }
    }
}

pub(super) fn file_layer_settings_error(
    scope: SettingsScope,
    load_error: LayerLoadError,
) -> SettingsError {
    let (path, error) = match load_error {
        LayerLoadError::Io { path, error } => (path, error.to_string()),
        LayerLoadError::Parse(diagnostic) => (diagnostic.file.clone(), diagnostic.to_string()),
    };
    SettingsError {
        scope,
        path: Some(path.display().to_string()),
        error,
    }
}
