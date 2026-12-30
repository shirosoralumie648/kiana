//! 保存各作用域的原始内容、有效设置和诊断。重新读取失败时保留可用快照供后续合并。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use super::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, ConfigLayersError, MergedConfig, ordered_layers,
};
use super::manager::{record_error_locked, record_resolve_error_locked};
use super::manager_layers::{
    GlobalLayersLoad, ProjectLayersLoad, ReadOnlyLayerLoad, SettingsPaths, StorageLayerLoad,
    file_layer_settings_error,
};
use super::manager_types::{
    PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsError, SettingsScope, SettingsValueError,
};
use super::merge::{deserialize_merged, merge_json_value};
use super::profiles::{ProfileCatalog, ProfileError, ProfileSelector, ProfileSelectorOrigin};
use super::schema::Settings;
use super::strict;
use super::versioning::{CURRENT_SETTINGS_VERSION, ensure_supported_version, settings_version};

/// 内存迁移后的原始对象与类型化视图，以及读取时的内容供版本化写回使用。
/// 全局、项目和合并视图各持有一份大设置，装配管理器时只移动指针。
pub(super) struct ScopeSnapshot {
    pub(super) raw: Value,
    pub(super) typed: Box<Settings>,
    pub(super) original_bytes: Option<Arc<[u8]>>,
    pub(super) version: u64,
}

impl Default for ScopeSnapshot {
    fn default() -> Self {
        Self {
            raw: Value::Object(serde_json::Map::new()),
            typed: Box::default(),
            original_bytes: None,
            version: 0,
        }
    }
}

impl ScopeSnapshot {
    pub(super) fn from_raw(
        raw: Value,
        original_bytes: Vec<u8>,
    ) -> Result<Self, SettingsValueError> {
        let version =
            settings_version(&raw).map_err(|error| SettingsValueError::new(error.to_string()))?;
        let typed = serde_json::from_value(raw.clone())
            .map_err(|error| SettingsValueError::new(error.to_string()))?;
        Ok(Self {
            raw,
            typed,
            original_bytes: Some(original_bytes.into()),
            version,
        })
    }

    pub(super) fn check_version(&self) -> Result<(), SettingsValueError> {
        ensure_supported_version(self.version)
            .map_err(|error| SettingsValueError::new(error.to_string()))
    }

    pub(super) fn with_edited_settings<'a>(
        &self,
        typed: Box<Settings>,
        fields: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut raw = self
            .raw
            .as_object()
            .expect("scope snapshots have object roots")
            .clone();
        for field in fields {
            if let Some(value) = typed.raw(field) {
                raw.insert(field.to_string(), value);
            } else {
                raw.shift_remove(field);
            }
        }
        Self {
            raw: Value::Object(raw),
            typed,
            original_bytes: self.original_bytes.clone(),
            version: self.version,
        }
    }
}

/// `RwLock` 保护的完整可变状态。
///
/// 不变量：
/// - `resolved` 来自最近一次成功解析的层栈，类型化视图在首次读取时缓存；
/// - `*_load_error` 非 `None` 表示该作用域最近一次加载失败（读文件、锁、解析或迁移），
///   写盘路径必须跳过它，避免把读不到/损坏的文件覆盖成内存里的空设置；
/// - 四个 modified 集合记录当前编辑修改的 JSON 属性名：顶层集合给出写盘时的字段顺序
///   （TS `Set` 的插入序），嵌套集合给出该字段下要逐键合并的子键。
pub(super) struct ManagerState {
    pub(super) file_layers_revision: u64,
    pub(super) global_settings: ScopeSnapshot,
    pub(super) project_settings: ScopeSnapshot,
    pub(super) layers: ConfigLayers,
    /// 保留解析失败的层栈，使运行时覆盖不能绕过策略版本或 schema 错误。
    pub(super) unresolved_layers: Option<ConfigLayers>,
    pub(super) resolved: Arc<MergedConfig>,
    pub(super) resolve_error: Option<ConfigLayersError>,
    pub(super) profile_selector: Option<ProfileSelector>,
    pub(super) active_profile: Option<(String, ConfigLayerSource)>,
    pub(super) legacy_overrides: bool,
    pub(super) settings: OnceLock<Box<Settings>>,
    pub(super) project_trusted: bool,
    pub(super) pending_project_trust: Option<Arc<()>>,
    /// 本次编辑修改的全局顶层字段（JS `Set` 顺序）。
    pub(super) modified_fields: IndexSet<String>,
    /// 本次编辑修改的全局嵌套字段。
    pub(super) modified_nested_fields: IndexMap<String, IndexSet<String>>,
    /// 本次编辑修改的项目顶层字段。
    pub(super) modified_project_fields: IndexSet<String>,
    /// 本次编辑修改的项目嵌套字段。
    pub(super) modified_project_nested_fields: IndexMap<String, IndexSet<String>>,
    pub(super) global_settings_load_error: Option<String>,
    pub(super) project_settings_load_error: Option<String>,
    /// 管理员和 Local 层最近一次加载的错误，供启动诊断重复读取。
    pub(super) layer_load_diagnostics: BTreeMap<ConfigLayerSource, String>,
    pub(super) errors: Vec<SettingsError>,
    pub(super) settings_paths: SettingsPaths,
}

pub(super) struct EffectiveSettings {
    layers: ConfigLayers,
    resolved: MergedConfig,
    active_profile: Option<(String, ConfigLayerSource)>,
    profile_error: Option<ConfigLayersError>,
}

impl ManagerState {
    pub(super) fn settings(&self) -> &Settings {
        self.settings.get_or_init(|| {
            let mut settings = self.resolved.to_settings();
            // Git 的归属和工作树字段用显式 null 清除低层设置。
            if let Some(git) = self.raw_object_setting("git") {
                settings.extra.shift_remove("git");
                settings.git = deserialize_merged(git, "git", &mut settings.extra);
            }
            // A higher layer can explicitly clear an inherited status-line command.
            if let Some(status_line) = &mut settings.status_line
                && self
                    .raw_object_setting("statusLine")
                    .is_some_and(|raw| raw.get("command") == Some(&Value::Null))
            {
                status_line.command = None;
                status_line.extra.insert("command".to_owned(), Value::Null);
            }
            Box::new(settings)
        })
    }

    /// 保留显式的 null，让对象读取方能据此诊断，并按“键是否存在”判断遮蔽。
    pub(super) fn raw_object_setting(&self, key: &str) -> Option<Value> {
        let mut merged = None;
        for layer in ordered_layers(self.layers.layers()) {
            if let Some(value) = layer.value.get(key)
                && layer.field_error_count() == 0
            {
                merged = Some(merge_json_value(merged.as_ref(), value));
            }
        }
        merged
    }

    pub(super) fn rebuild_effective(
        &mut self,
        layers: ConfigLayers,
        before_publish: impl FnOnce() -> Result<(), SettingsValueError>,
    ) -> Result<(), SettingsValueError> {
        let effective = match self.prepare_effective(layers) {
            Ok(effective) => effective,
            Err((layers, error)) => {
                let message = SettingsValueError::new(error.to_string());
                if matches!(
                    error,
                    ConfigLayersError::PolicyVersionTooNew { .. }
                        | ConfigLayersError::UnknownPolicyPlanningKey(_)
                ) {
                    self.unresolved_layers = Some(layers);
                }
                self.resolve_error = Some(error);
                return Err(message);
            }
        };
        before_publish()?;
        self.publish_effective(effective);
        Ok(())
    }

    pub(super) fn prepare_effective(
        &self,
        mut layers: ConfigLayers,
    ) -> Result<EffectiveSettings, (ConfigLayers, ConfigLayersError)> {
        if self.active_profile.is_some() {
            layers.remove_source(ConfigLayerSource::Profile);
        }
        let mut active_profile = None;
        let mut profile_warning = None;
        let mut profile_error = None;
        if let Some(selector) = &self.profile_selector {
            match ProfileCatalog::from_layers(&layers).resolve_profile(&selector.name) {
                Ok(profile) => {
                    let mut layer = ConfigLayer::new(ConfigLayerSource::Profile, profile.value)
                        .with_label(profile.name.clone())
                        .with_default_tools_start_from_empty(
                            profile.default_tools_start_from_empty,
                        );
                    layer.profile_env_defined_in = profile.env_defined_in;
                    layer.diagnostics.extend(profile.diagnostics);
                    layers.replace_layer(layer);
                    active_profile = Some((profile.name, profile.defined_in));
                }
                Err(error @ ProfileError::UnknownProfile(_))
                    if selector.origin == ProfileSelectorOrigin::Env =>
                {
                    profile_warning = Some(strict::StrictDiagnostic::new(
                        PathBuf::from("<environment>"),
                        "KIANA_PROFILE".to_string(),
                        strict::StrictDiagnosticKind::UnknownProfile,
                        format!("{error} (from KIANA_PROFILE)"),
                    ));
                }
                Err(error) => profile_error = Some(ConfigLayersError::from(error)),
            }
        }
        let mut resolved = match layers.resolve() {
            Ok(resolved) => resolved,
            Err(error) => {
                if active_profile.is_some() {
                    layers.remove_source(ConfigLayerSource::Profile);
                }
                return Err((layers, error));
            }
        };
        if let Some(warning) = profile_warning {
            resolved.push_diagnostic(warning);
        }
        Ok(EffectiveSettings {
            layers,
            resolved,
            active_profile,
            profile_error,
        })
    }

    pub(super) fn publish_effective(&mut self, effective: EffectiveSettings) {
        self.settings = OnceLock::new();
        self.resolved = Arc::new(effective.resolved);
        self.layers = effective.layers;
        self.unresolved_layers = None;
        self.active_profile = effective.active_profile;
        self.resolve_error = effective.profile_error;
    }

    pub(super) fn check_project_write(
        &self,
        scope: SettingsScope,
    ) -> Result<(), SettingsValueError> {
        if matches!(scope, SettingsScope::Project | SettingsScope::Local) && !self.project_trusted {
            return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
        }
        Ok(())
    }

    pub(super) fn check_resolve_error(&self) -> Result<(), SettingsValueError> {
        match &self.resolve_error {
            Some(error) => Err(SettingsValueError::new(error.to_string())),
            None => Ok(()),
        }
    }

    pub(super) fn layers_for_update(&self) -> ConfigLayers {
        self.current_layers().clone()
    }

    pub(super) fn current_layers(&self) -> &ConfigLayers {
        self.unresolved_layers.as_ref().unwrap_or(&self.layers)
    }

    fn set_scope_layer(
        &self,
        layers: &mut ConfigLayers,
        scope: SettingsScope,
        snapshot: &ScopeSnapshot,
    ) {
        let (source, path) = match scope {
            SettingsScope::Global => (ConfigLayerSource::User, &self.settings_paths.global),
            SettingsScope::Project if self.project_trusted => {
                (ConfigLayerSource::Project, &self.settings_paths.project)
            }
            SettingsScope::Project => {
                layers.remove_source(ConfigLayerSource::Project);
                return;
            }
            _ => unreachable!("scope snapshots are only used for Global and Project"),
        };
        let mut layer = ConfigLayer::new(source, snapshot.raw.clone());
        if let Some(path) = path {
            layer = layer.with_path(path);
        }
        layers.replace_layer(layer);
    }

    pub(super) fn apply_file_layers(
        &mut self,
        global: GlobalLayersLoad,
        project: ProjectLayersLoad,
        clear_legacy: bool,
    ) {
        let mut layers = self.layers_for_update();
        let mut load_diagnostics = Vec::new();
        for (source, base, load) in global.policy {
            layers.remove_policy_dropins(source, &base);
            self.apply_read_only_layer(&mut layers, source, SettingsScope::Global, load.base);
            for layer in load.dropins {
                layers.push(layer);
            }
            for diagnostic in &load.diagnostics {
                self.errors.push(SettingsError {
                    scope: SettingsScope::Global,
                    path: Some(diagnostic.file.display().to_string()),
                    error: diagnostic.message.clone(),
                });
            }
            load_diagnostics.extend(
                load.diagnostics
                    .into_iter()
                    .map(|diagnostic| (source, diagnostic)),
            );
        }
        layers.set_policy_diagnostics(load_diagnostics);
        self.apply_storage_layer(&mut layers, SettingsScope::Global, global.user);
        self.apply_project_layers(&mut layers, project);
        self.publish_refreshed_layers(layers, clear_legacy);
    }

    pub(super) fn apply_storage_layer(
        &mut self,
        layers: &mut ConfigLayers,
        scope: SettingsScope,
        load: StorageLayerLoad,
    ) {
        let (source, snapshot, load_error) = match scope {
            SettingsScope::Global => (
                ConfigLayerSource::User,
                &mut self.global_settings,
                &mut self.global_settings_load_error,
            ),
            SettingsScope::Project => (
                ConfigLayerSource::Project,
                &mut self.project_settings,
                &mut self.project_settings_load_error,
            ),
            _ => unreachable!("storage snapshots are only used for Global and Project"),
        };
        match load {
            Ok(Some(settings)) => {
                *snapshot = settings;
                *load_error = None;
                let snapshot = match scope {
                    SettingsScope::Global => &self.global_settings,
                    _ => &self.project_settings,
                };
                self.set_scope_layer(layers, scope, snapshot);
            }
            Ok(None) => {
                *snapshot = ScopeSnapshot::default();
                *load_error = None;
                layers.remove_source(source);
            }
            Err(error) => {
                *load_error = Some(error.message().to_string());
                record_error_locked(self, scope, error.message());
            }
        }
    }

    fn apply_project_layers(&mut self, layers: &mut ConfigLayers, project: ProjectLayersLoad) {
        self.apply_storage_layer(layers, SettingsScope::Project, project.project);
        self.apply_read_only_layer(
            layers,
            ConfigLayerSource::Local,
            SettingsScope::Project,
            project.local,
        );
    }

    pub(super) fn apply_project_trust(&mut self, trusted: bool, project: ProjectLayersLoad) {
        self.project_trusted = trusted;
        self.modified_project_fields.clear();
        self.modified_project_nested_fields.clear();
        let mut layers = self.layers_for_update();
        self.apply_project_layers(&mut layers, project);
        self.publish_refreshed_layers(layers, true);
    }

    pub(super) fn has_pending_project_trust(&self, request: &Arc<()>) -> bool {
        self.pending_project_trust
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, request))
    }

    pub(super) fn apply_read_only_layer(
        &mut self,
        layers: &mut ConfigLayers,
        source: ConfigLayerSource,
        scope: SettingsScope,
        load: ReadOnlyLayerLoad,
    ) {
        self.layer_load_diagnostics.remove(&source);
        match load {
            Ok(Some(layer)) => layers.replace_layer(layer),
            Ok(None) => layers.remove_source(source),
            Err(error) => {
                self.layer_load_diagnostics
                    .insert(source, error.to_string());
                self.errors.push(file_layer_settings_error(scope, error));
            }
        }
    }

    pub(super) fn publish_refreshed_layers(
        &mut self,
        mut layers: ConfigLayers,
        clear_legacy: bool,
    ) {
        self.file_layers_revision += 1;
        if clear_legacy && self.legacy_overrides {
            layers.remove_source(ConfigLayerSource::CliFlag);
        }
        match self.rebuild_effective(layers, || Ok(())) {
            Ok(()) if clear_legacy => self.legacy_overrides = false,
            Ok(()) => {}
            Err(error) => record_resolve_error_locked(self, error.message()),
        }
    }

    pub(super) fn publish_scope_edit(
        &mut self,
        scope: SettingsScope,
        mut snapshot: ScopeSnapshot,
        before_publish: impl FnOnce(&ScopeSnapshot) -> Result<Option<Vec<u8>>, SettingsValueError>,
    ) -> Result<(), SettingsValueError> {
        let mut layers = self.layers_for_update();
        self.set_scope_layer(&mut layers, scope, &snapshot);
        if self.legacy_overrides {
            layers.remove_source(ConfigLayerSource::CliFlag);
        }
        let mut written = None;
        self.rebuild_effective(layers, || {
            written = before_publish(&snapshot)?;
            Ok(())
        })?;
        if let Some(bytes) = written {
            snapshot.original_bytes = Some(bytes.into());
            snapshot.version = CURRENT_SETTINGS_VERSION;
        }
        self.legacy_overrides = false;
        match scope {
            SettingsScope::Global => self.global_settings = snapshot,
            SettingsScope::Project => self.project_settings = snapshot,
            _ => unreachable!("scope snapshots are only used for Global and Project"),
        }
        self.file_layers_revision += 1;
        Ok(())
    }
}
