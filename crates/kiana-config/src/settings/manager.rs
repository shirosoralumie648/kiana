//! 装配设置管理器并建立各作用域的初始快照。读取使用合并视图，写入仍需指定目标层。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use indexmap::{IndexMap, IndexSet};

use super::audit::ACTOR_CLI;
use super::defaults::SETTINGS_DEFAULTS;
use super::diagnostics::{DiagnosticKind, SettingsDiagnostic};
use super::env::EnvSnapshot;
use super::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, ConfigLayersError, ConfigPaths, MergedConfig,
};
use super::load_policy::SettingsLoadPolicy;
use super::manager_layers::{
    ConfigPathSettingsStorage, GlobalLayersLoad, ProjectLayersLoad, SettingsPaths,
};
use super::manager_persistence::Shared;
use super::manager_state::{ManagerState, ScopeSnapshot};
use super::manager_types::{
    SettingsError, SettingsManagerCreateOptions, SettingsScope, SettingsValueError,
    SettingsWatchSource,
};
use super::schema::Settings;
use super::storage::{FileSettingsStorage, InMemorySettingsStorage, SettingsStorage};
use super::{managed_mdm, storage, strict};

/// `SettingsManager` 的克隆共享存储和内存快照。写入在发布新快照前完成。
///
/// 只读策略下，返回 `Result` 的持久化方法会报错，其余持久化方法保留当前设置。
#[derive(Clone)]
pub struct SettingsManager {
    pub(super) shared: Arc<Shared>,
}

impl std::fmt::Debug for SettingsManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SettingsManager")
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct ManagerContext {
    audit_actor: Option<&'static str>,
    watch_source: Option<SettingsWatchSource>,
    isolated_cwd: Option<PathBuf>,
}

impl SettingsManager {
    // -- 构造 ---------------------------------------------------------------

    /// `SettingsManager.create(cwd, agentDir)`：从文件加载，项目默认未受信。
    pub fn create(cwd: &str, agent_dir: &str) -> Self {
        Self::create_with_options(cwd, agent_dir, SettingsManagerCreateOptions::default())
    }

    /// `SettingsManager.create(cwd, getAgentDir())`。
    pub fn create_default(cwd: &str) -> Self {
        let agent_dir = kiana_core::config::get_agent_dir();
        Self::create_with_options(
            cwd,
            &agent_dir.to_string_lossy(),
            SettingsManagerCreateOptions::default(),
        )
    }

    /// `SettingsManager.create(cwd, agentDir, options)`。
    ///
    /// `cwd` 与 `agentDir` 按进程当前目录解析。User 从 `<agentDir>/settings.json` 读写，
    /// 管理员文件使用主机标准路径。
    pub fn create_with_options(
        cwd: &str,
        agent_dir: &str,
        options: SettingsManagerCreateOptions,
    ) -> Self {
        Self::create_with_policy_and_options(cwd, agent_dir, SettingsLoadPolicy::default(), options)
    }

    /// Load settings with the selected policy and the default project trust.
    pub fn create_with_policy(cwd: &str, agent_dir: &str, policy: SettingsLoadPolicy) -> Self {
        Self::create_with_policy_and_options(cwd, agent_dir, policy, Default::default())
    }

    /// Load settings with independent source selection and project trust.
    pub fn create_with_policy_and_options(
        cwd: &str,
        agent_dir: &str,
        policy: SettingsLoadPolicy,
        options: SettingsManagerCreateOptions,
    ) -> Self {
        let resolved_cwd = storage::resolve_from_cwd(cwd);
        let resolved_agent_dir = storage::resolve_from_cwd(agent_dir);
        let storage = Arc::new(FileSettingsStorage::new(&resolved_cwd, &resolved_agent_dir));
        let watch_source = SettingsWatchSource {
            cwd: resolved_cwd.clone().into(),
            agent_dir: resolved_agent_dir.clone().into(),
            paths: ConfigPaths {
                user_settings: PathBuf::from(storage.global_settings_path()),
                ..ConfigPaths::default()
            },
        };
        let paths = SettingsPaths::for_files(
            Path::new(&resolved_cwd),
            watch_source.paths.user_settings.clone(),
            PathBuf::from(storage.project_settings_path()),
            &watch_source.paths,
        );
        Self::from_storage_with_paths(
            storage,
            options,
            paths,
            policy,
            resolved_agent_dir.into(),
            ManagerContext {
                audit_actor: Some(ACTOR_CLI),
                watch_source: Some(watch_source),
                isolated_cwd: None,
            },
        )
    }

    /// 从注入的 User、管理员文件和 cwd 下的可信项目文件加载设置。
    ///
    /// `paths.user_settings` 是全局读写目标。相对文件路径按进程当前目录解析。
    pub fn create_with_config_paths(
        cwd: &str,
        agent_dir: &str,
        options: SettingsManagerCreateOptions,
        paths: &ConfigPaths,
    ) -> Self {
        Self::create_with_config_paths_and_policy(
            cwd,
            agent_dir,
            options,
            paths,
            SettingsLoadPolicy::default(),
        )
    }

    /// Load settings with injected paths and an explicit source and write policy.
    pub fn create_with_config_paths_and_policy(
        cwd: &str,
        agent_dir: &str,
        options: SettingsManagerCreateOptions,
        paths: &ConfigPaths,
        policy: SettingsLoadPolicy,
    ) -> Self {
        Self::create_with_config_paths_and_mdm(
            cwd,
            agent_dir,
            options,
            paths,
            policy,
            Arc::new(managed_mdm::PlatformMdmPolicyReader),
        )
    }

    /// 使用注入的 MDM 探测器构造文件设置管理器，重载时继续使用该探测器。
    pub fn create_with_config_paths_and_mdm(
        cwd: &str,
        agent_dir: &str,
        options: SettingsManagerCreateOptions,
        paths: &ConfigPaths,
        policy: SettingsLoadPolicy,
        reader: Arc<dyn managed_mdm::MdmPolicyReader>,
    ) -> Self {
        let cwd = storage::resolve_from_cwd(cwd);
        let resolved_agent_dir = storage::resolve_from_cwd(agent_dir);
        let project = FileSettingsStorage::new(&cwd, &resolved_agent_dir);
        let user_path = std::path::absolute(&paths.user_settings)
            .unwrap_or_else(|_| paths.user_settings.clone());
        let mut settings_paths = SettingsPaths::for_files(
            Path::new(&cwd),
            user_path.clone(),
            PathBuf::from(project.project_settings_path()),
            paths,
        );
        settings_paths.mdm_reader = Some(reader);
        let watch_source = SettingsWatchSource {
            cwd: PathBuf::from(&cwd),
            agent_dir: resolved_agent_dir.clone().into(),
            paths: ConfigPaths {
                user_settings: user_path.clone(),
                ..paths.clone()
            },
        };
        let storage: Arc<dyn SettingsStorage> =
            if user_path == Path::new(project.global_settings_path()) {
                Arc::new(project)
            } else {
                Arc::new(ConfigPathSettingsStorage { user_path, project })
            };
        Self::from_storage_with_paths(
            storage,
            options,
            settings_paths,
            policy,
            resolved_agent_dir.into(),
            ManagerContext {
                audit_actor: Some(ACTOR_CLI),
                watch_source: Some(watch_source),
                isolated_cwd: None,
            },
        )
    }

    /// `SettingsManager.fromStorage(storage)`：任意后端，项目默认未受信。
    pub fn from_storage(storage: Arc<dyn SettingsStorage>) -> Self {
        Self::from_storage_with_options(storage, SettingsManagerCreateOptions::default())
    }

    /// `SettingsManager.fromStorage(storage, options)`。
    ///
    /// 不知道后端对应哪个文件，因此错误条目的 `path` 为 `None`（与 TS 的
    /// `fromStorage` 一致）。
    pub fn from_storage_with_options(
        storage: Arc<dyn SettingsStorage>,
        options: SettingsManagerCreateOptions,
    ) -> Self {
        Self::from_storage_with_paths(
            storage,
            options,
            SettingsPaths::default(),
            SettingsLoadPolicy::default(),
            kiana_core::config::get_agent_dir(),
            ManagerContext::default(),
        )
    }

    /// 所有构造函数的公共路径，按优先级加载并合并设置层，记录初始错误。
    fn from_storage_with_paths(
        storage: Arc<dyn SettingsStorage>,
        options: SettingsManagerCreateOptions,
        settings_paths: SettingsPaths,
        policy: SettingsLoadPolicy,
        agent_dir: PathBuf,
        context: ManagerContext,
    ) -> Self {
        let ManagerContext {
            audit_actor,
            watch_source,
            isolated_cwd,
        } = context;
        let project_trusted = options.project_trusted.unwrap_or(false);
        let global = GlobalLayersLoad::read(&*storage, &settings_paths, policy);
        let project = ProjectLayersLoad::read(
            &*storage,
            &settings_paths,
            project_trusted && !policy.skip_user_project_local,
            || true,
        );
        let empty = ConfigLayers::new()
            .resolve()
            .expect("an empty layer stack has no invalid policy files");
        let isolated = isolated_cwd.is_some();
        let cwd = isolated_cwd.unwrap_or_else(|| {
            watch_source.as_ref().map_or_else(
                || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                |source| source.cwd.clone(),
            )
        });
        let snapshot = if isolated {
            EnvSnapshot::default()
        } else {
            EnvSnapshot::from_process()
        };
        let layers = ConfigLayers::for_settings_manager(cwd, agent_dir.clone())
            .with_layer(ConfigLayer::new(
                ConfigLayerSource::Builtin,
                SETTINGS_DEFAULTS.builtin_value(),
            ))
            .with_env_defaults(&snapshot);
        let mut state = ManagerState {
            global_settings: ScopeSnapshot::default(),
            project_settings: ScopeSnapshot::default(),
            layers,
            unresolved_layers: None,
            resolved: Arc::new(empty),
            resolve_error: None,
            profile_selector: None,
            active_profile: None,
            legacy_overrides: false,
            settings: OnceLock::new(),
            project_trusted,
            pending_project_trust: None,
            file_layers_revision: 0,
            modified_fields: IndexSet::new(),
            modified_nested_fields: IndexMap::new(),
            modified_project_fields: IndexSet::new(),
            modified_project_nested_fields: IndexMap::new(),
            global_settings_load_error: None,
            project_settings_load_error: None,
            layer_load_diagnostics: BTreeMap::new(),
            errors: Vec::new(),
            settings_paths,
        };
        state.apply_file_layers(global, project, false);
        let shared = Arc::new(Shared {
            storage,
            agent_dir,
            watch_source,
            audit_actor,
            state: RwLock::new(state),
            load_policy: policy,
        });
        Self { shared }
    }

    /// `SettingsManager.inMemory(settings)`（无文件 I/O）。
    pub fn in_memory(settings: Settings) -> Self {
        Self::in_memory_with_options(settings, SettingsManagerCreateOptions::default())
    }

    /// `SettingsManager.inMemory(settings, options)`。
    ///
    /// 先将调用方传入的对象填入内存后端，后续沿用文件后端的读取与内存迁移路径。
    pub fn in_memory_with_options(
        settings: Settings,
        options: SettingsManagerCreateOptions,
    ) -> Self {
        let storage = Arc::new(InMemorySettingsStorage::new());
        let value = serde_json::to_value(&settings).expect("Settings must serialize to JSON");
        let text = kiana_json::js_object::stringify_pretty(&value, 2);
        storage
            .with_lock(SettingsScope::Global, &mut |_| Ok(Some(text.clone())))
            .expect("in-memory storage cannot fail");
        Self::from_storage_with_options(
            storage,
            SettingsManagerCreateOptions {
                project_trusted: Some(options.project_trusted.unwrap_or(true)),
            },
        )
    }

    /// Empty in-memory settings with explicit absolute roots and no inherited environment.
    /// Intended for isolated evaluation sessions; it does not read host settings files.
    pub fn in_memory_isolated(cwd: PathBuf, agent_dir: PathBuf) -> Option<Self> {
        if !cwd.is_absolute() || !agent_dir.is_absolute() {
            return None;
        }
        Some(Self::from_storage_with_paths(
            Arc::new(InMemorySettingsStorage::new()),
            SettingsManagerCreateOptions::default(),
            SettingsPaths::default(),
            SettingsLoadPolicy::default(),
            agent_dir,
            ManagerContext {
                isolated_cwd: Some(cwd),
                ..ManagerContext::default()
            },
        ))
    }

    /// 设置管理器自己的 agent dir（配置审计与 watcher 心跳所在目录）。
    pub fn agent_dir(&self) -> PathBuf {
        self.shared.agent_dir.clone()
    }

    // -- 读 ----------------------------------------------------------------

    /// 取状态读锁；锁中毒时继续使用内部值（持锁线程 panic 不应让后续调用全部失败）。
    pub(super) fn read_state(&self) -> RwLockReadGuard<'_, ManagerState> {
        self.shared
            .state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 取状态写锁；中毒处理同 `read_state`。
    pub(super) fn write_state(&self) -> RwLockWriteGuard<'_, ManagerState> {
        self.shared
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 在有效设置快照上执行 `f`（不克隆整份设置）。
    pub(crate) fn with_settings<R>(&self, f: impl FnOnce(&Settings) -> R) -> R {
        f(self.read_state().settings())
    }

    /// 从最近一次成功解析的有效配置生成的类型化设置（深拷贝）。
    pub fn get_settings(&self) -> Settings {
        self.read_state().settings().clone()
    }

    /// `getGlobalSettings()`。
    pub fn get_global_settings(&self) -> Settings {
        self.read_state().global_settings.typed.as_ref().clone()
    }

    /// `getProjectSettings()`。
    pub fn get_project_settings(&self) -> Settings {
        self.read_state().project_settings.typed.as_ref().clone()
    }

    /// 最近一次成功解析的有效配置。克隆句柄后可在读锁外查值、来源和指纹。
    pub fn resolved(&self) -> Arc<MergedConfig> {
        Arc::clone(&self.read_state().resolved)
    }

    /// 克隆当前配置层栈，保留各层的原始值和合并模式。
    pub fn config_layers(&self) -> ConfigLayers {
        self.read_state().layers.clone()
    }

    /// 在同一读锁内获取配置层栈、有效配置和选中 profile 的来源。
    pub fn resolved_with_layers(
        &self,
    ) -> (
        ConfigLayers,
        Arc<MergedConfig>,
        Option<(String, ConfigLayerSource)>,
    ) {
        let state = self.read_state();
        (
            state.layers.clone(),
            Arc::clone(&state.resolved),
            state.active_profile.clone(),
        )
    }

    /// 返回当前管理员和 Local 文件加载诊断，保留错误队列供其他消费者读取。
    ///
    /// 托管片段与 MDM 诊断已随 [`MergedConfig::diagnostics`] 与 [`Self::policy_source_diagnostics`]
    /// 暴露，此处不再重复拼接，避免下游同时消费两者时重复输出。
    pub fn layer_load_diagnostics(&self) -> Vec<String> {
        let state = self.read_state();
        state.layer_load_diagnostics.values().cloned().collect()
    }

    /// 返回当前管理员片段及 MDM 探测诊断。
    pub fn policy_source_diagnostics(&self) -> Vec<SettingsDiagnostic> {
        self.read_state()
            .current_layers()
            .supplemental_policy_diagnostics()
            .map(|diagnostic| SettingsDiagnostic {
                kind: match diagnostic.severity {
                    strict::Severity::Warning => DiagnosticKind::Warning,
                    strict::Severity::Error => DiagnosticKind::Error,
                },
                message: diagnostic.to_string(),
            })
            .collect()
    }

    /// Source selection and write access for this manager and its clones.
    pub fn load_policy(&self) -> SettingsLoadPolicy {
        self.shared.load_policy
    }

    /// 等待正在执行的设置写入完成。
    pub async fn flush(&self) {
        drop(self.read_state());
    }

    /// 检查最近一次 User 设置加载是否失败。读取诊断列表后仍可检查该错误。
    pub fn check_user_settings_loaded(&self) -> Result<(), SettingsError> {
        let state = self.read_state();
        match &state.global_settings_load_error {
            Some(error) => Err(SettingsError {
                scope: SettingsScope::Global,
                path: state.settings_paths.diagnostic_path(SettingsScope::Global),
                error: error.clone(),
            }),
            None => Ok(()),
        }
    }

    /// `drainErrors()`：返回并清空错误列表（保持顺序）。
    pub fn drain_errors(&self) -> Vec<SettingsError> {
        let mut state = self.write_state();
        std::mem::take(&mut state.errors)
    }
}

/// 追加一条错误（保持产生顺序）；路径取构造时记录的诊断路径（`fromStorage` 为 `None`）。
pub(super) fn record_error_locked(state: &mut ManagerState, scope: SettingsScope, message: &str) {
    let path = state.settings_paths.diagnostic_path(scope);
    state.errors.push(SettingsError {
        scope,
        path,
        error: message.to_string(),
    });
}

pub(super) fn record_resolve_error_locked(state: &mut ManagerState, message: &str) {
    let path = state.resolve_error.as_ref().and_then(|error| match error {
        ConfigLayersError::PolicyVersionTooNew { path, .. } => Some(path.display().to_string()),
        ConfigLayersError::UnknownPolicyPlanningKey(diagnostic) => {
            Some(diagnostic.file.display().to_string())
        }
        ConfigLayersError::Profile(_) => None,
    });
    state.errors.push(SettingsError {
        scope: SettingsScope::Global,
        path,
        error: message.to_string(),
    });
}

pub(super) fn record_global_edit_error_locked(
    state: &mut ManagerState,
    error: &SettingsValueError,
) {
    if state.global_settings.check_version().is_ok() && state.resolve_error.is_some() {
        record_resolve_error_locked(state, error.message());
    } else {
        record_error_locked(state, SettingsScope::Global, error.message());
    }
}

/// 记录「本会话改过这个全局字段」；嵌套 setter 额外记录具体子键。
///
/// 顶层集合用 `IndexSet`，因为写盘时新增键按它的插入顺序追加（对应 TS `Set` 的迭代序）。
pub(super) fn mark_modified(state: &mut ManagerState, field: &str, nested_key: Option<&str>) {
    state.modified_fields.insert(field.to_string());
    if let Some(nested_key) = nested_key {
        state
            .modified_nested_fields
            .entry(field.to_string())
            .or_default()
            .insert(nested_key.to_string());
    }
}

pub(super) fn invalid_setting_error(setting_name: &str, value: &str) -> SettingsValueError {
    SettingsValueError::new(format!("Invalid {setting_name} setting: {value}"))
}
