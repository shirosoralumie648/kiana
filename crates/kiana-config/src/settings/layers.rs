//! 分层配置：来源、递归合并、`origins()`、`fingerprint()` 与 managed policy。
//!
//! 本模块按优先级合并内置默认值、文件和内存覆盖层，并
//! 回答三个问题：
//!
//! 1. 这个值最终从哪一层来？—— [`MergedConfig::origins`]；
//! 2. 配置指纹是什么？—— [`MergedConfig::fingerprint`]，对每层 canonical JSON 做
//!    SHA256 再汇总，键序不敏感、改任一有效值都会变；
//! 3. 管理员策略有没有被下层覆盖？—— [`ManagedPolicy`] 在合并后强制生效。
//!
//! # 层的顺序
//!
//! [`ConfigLayerSource::ALL`] 按**低 → 高**排列：
//!
//! `Builtin < EnvDefault < System < Managed < Enterprise < User < Project < Local < Profile < CliFlag < Session`
//!
//! 同一 key 出现在多层时高层的非 null 值胜，`planning`、`sandbox` 和已知的 `http.*` 字段保留显式 null；对象递归合并；数组由
//! [`array_merge_mode`] 的 key 表决定 `concat + 去重` 还是整体替换。默认替换：
//! 只有明确列出的“集合型”键才跨层累加，避免无意把 `npmCommand` 之类的顺序敏感
//! 配置拼在一起。`defaultTools` 按专用规则合并工具名单与修饰符。
//!
//! `SettingsV0` 模式下，合并表中的 `planning`、`permissions.*`、`hooks.*` 和
//! `allowedMcpServers` / `deniedMcpServers` 数组跨层累加，以保持管理器与会话的
//! 合并语义一致。这是与 v0 的 `deep_merge_settings` 有意保留的差异。
//! 除上述键与专用处理的 `defaultTools` 外，数组整体替换。
//!
//! # managed policy
//!
//! [`ManagedPolicy`] 只从管理员可控的层（[`ConfigLayerSource::is_policy_source`]：
//! System / Managed / Enterprise）读取，支持：
//!
//! - `allow_managed_permission_rules_only`：`allow`/`ask` 规则只采信管理员层；
//!   `deny` 规则仍然从所有层合并（拒绝只会收窄权限，不能被人为丢弃）；
//! - `allow_managed_hooks_only`：`hooks` 只采信管理员层；
//! - `disable_bypass_permissions_mode`：强制有效配置里的
//!   `permissions.disableBypassPermissionsMode = true`，项目层写 `false` 也盖不掉；
//! - `allowed_mcp_servers` / `denied_mcp_servers`：deny 永远合并，allow 在管理员层
//!   给出时只读管理员层；同一服务器同时出现在 allow 与 deny → deny 胜（冲突拒绝）。
//!
//! 键名同时接受 camelCase 与 snake_case；policy 值也接受放在 `permissions` 对象里，
//! 方便与现有 `permissions` settings 共存。
//!
//! # 严格诊断
//!
//! 标准文件层会收集 schema 诊断。用户层的警告不阻止合并，策略层的字段错误会拒绝
//! 整层。被拒层中的权限和 MCP 限制仍参与策略计算。
//!
//! # 与 `SettingsManager` 的关系
//!
//! `SettingsManager` 将内置默认值、文件层与临时覆盖交给 [`ConfigLayers::resolve`]。
//! User 和 Project 的读写继续由作用域存储负责。会话仍有自己的权限与钩子装配入口。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use kiana_permissions::PermissionMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::settings::diagnostics::{
    HOOK_TRUST_IN_PROJECT_LAYER_IGNORED, PLANNING_DIRECTORY_OUTSIDE_WORKSPACE,
    PLANNING_INVALID_VALUE, PLANNING_MANAGED_LOCKED, PLANNING_UNKNOWN_KEY,
};
use crate::settings::env::EnvSnapshot;
use crate::settings::env_registry::{EnvAliasResolver, EnvClass, env_registry};
use crate::settings::key_path::{child_key_path, index_key_path};
use crate::settings::managed_files;
use crate::settings::managed_mdm::{self, MdmPolicyReader, PlatformMdmPolicyReader};
use crate::settings::migrate_scope_value;
use crate::settings::planning::{PlanMode, resolve_plans_directory};
use crate::settings::profiles::ProfileError;
use crate::settings::schema::{
    CredentialsSettings, FieldTypeSchema, HttpSettings, Settings, normalized_hook_trust,
};
use crate::settings::strict::{
    APPLY_PATCH_FREEFORM_UNSUPPORTED, FieldSchema, SettingsRecord, Severity, StrictDiagnostic,
    StrictDiagnosticKind, TextPosition, TextRange, is_hook_trust_path, is_settings_record_path,
    parse_strict_settings, strict_settings_schema, validate_hook_trust,
    validate_model_and_tool_settings, validate_planning_settings, validate_settings_records,
    validate_strict_settings,
};
use crate::settings::tools::{is_tool_modifier_value, merge_default_tools_raw};
use crate::settings::versioning::{CURRENT_SETTINGS_VERSION, settings_version};
use crate::settings::{SettingsManager, SettingsScope};

/// 可注入的主机与用户配置路径。项目文件从调用方提供的 cwd 解析。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    /// 主机配置目录，其中的 `settings.json` 是 System 层。
    pub system_dir: PathBuf,
    /// Managed 层文件。
    pub managed_settings: PathBuf,
    /// Enterprise 层文件。
    pub enterprise_settings: PathBuf,
    /// User 层文件。
    pub user_settings: PathBuf,
}

impl Default for ConfigPaths {
    fn default() -> Self {
        let system_dir = system_config_dir();
        Self {
            managed_settings: system_dir.join("managed-settings.json"),
            enterprise_settings: system_dir.join("enterprise-settings.json"),
            system_dir,
            user_settings: kiana_core::config::get_settings_path(),
        }
    }
}

/// 配置来源（按优先级从低到高）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigLayerSource {
    /// 程序内置默认值（`SettingsDefaults`）。
    Builtin,
    /// 环境变量提供的默认值。
    EnvDefault,
    /// 主机级配置（Unix `/etc/kiana`，Windows `%ProgramData%\kiana`）。
    System,
    /// 管理员下发的托管配置（`managed-settings.json`）。
    Managed,
    /// 企业云/策略包下发的配置。
    Enterprise,
    /// 用户配置（默认 `~/.kiana/agent/settings.json`）。
    User,
    /// 项目配置（`<cwd>/.kiana/settings.json`）。
    Project,
    /// 项目本地配置（`<cwd>/.kiana/settings.local.json`）。
    Local,
    /// 本次运行选中的 profile。
    Profile,
    /// 命令行 flag（`--permission-mode`、`--allow` 等）。
    CliFlag,
    /// 当前会话内覆盖。
    Session,
}

impl ConfigLayerSource {
    /// 全部来源，按优先级从低到高。
    pub const ALL: [Self; 11] = [
        Self::Builtin,
        Self::EnvDefault,
        Self::System,
        Self::Managed,
        Self::Enterprise,
        Self::User,
        Self::Project,
        Self::Local,
        Self::Profile,
        Self::CliFlag,
        Self::Session,
    ];

    /// 优先级数值（越大越优先）。数值留出间隔，便于以后插入新层。
    pub fn precedence(self) -> i16 {
        match self {
            Self::Builtin => 0,
            Self::EnvDefault => 5,
            Self::System => 10,
            Self::Managed => 20,
            Self::Enterprise => 30,
            Self::User => 40,
            Self::Project => 50,
            Self::Local => 60,
            Self::Profile => 65,
            Self::CliFlag => 70,
            Self::Session => 80,
        }
    }

    /// 稳定字符串（事件/日志/`origins` 展示用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::EnvDefault => "env-default",
            Self::System => "system",
            Self::Managed => "managed",
            Self::Enterprise => "enterprise",
            Self::User => "user",
            Self::Project => "project",
            Self::Local => "local",
            Self::Profile => "profile",
            Self::CliFlag => "cli-flag",
            Self::Session => "session",
        }
    }

    /// 是否为管理员可控层（managed policy 只从这些层读取）。
    pub fn is_policy_source(self) -> bool {
        matches!(self, Self::System | Self::Managed | Self::Enterprise)
    }

    /// 是否默认启用严格 schema 诊断。
    ///
    /// 旧用户/项目 settings 是宽松格式：管理员文件写错不能静默失效，而用户文件里的
    /// 自定义键不应让整份配置报错。
    pub fn is_strict_by_default(self) -> bool {
        self.is_policy_source()
    }

    /// 该层对应的标准文件路径。内存层没有标准文件。
    ///
    /// User 层用 `kiana_core::config::get_settings_path()`（默认
    /// `~/.kiana/agent/settings.json`，可被 `KIANA_CODING_AGENT_DIR` 覆盖）；
    /// Project / Local 用 `cwd/.kiana/...`。System / Managed / Enterprise 在 Unix 用
    /// `/etc/kiana/...`，Windows 用 `%ProgramData%\kiana\...`。
    pub fn standard_path(self, cwd: &Path) -> Option<PathBuf> {
        self.standard_path_with(&ConfigPaths::default(), cwd)
    }

    /// 使用显式路径计算文件层的位置。内存层返回 `None`。
    pub fn standard_path_with(self, paths: &ConfigPaths, cwd: &Path) -> Option<PathBuf> {
        match self {
            Self::Builtin | Self::EnvDefault | Self::Profile | Self::CliFlag | Self::Session => {
                None
            }
            Self::User => Some(paths.user_settings.clone()),
            Self::Project => Some(crate::settings::permissions::project_settings_path(cwd)),
            Self::Local => Some(crate::settings::permissions::local_settings_path(cwd)),
            Self::System => Some(paths.system_dir.join("settings.json")),
            Self::Managed => Some(paths.managed_settings.clone()),
            Self::Enterprise => Some(paths.enterprise_settings.clone()),
        }
    }
}

impl std::fmt::Display for ConfigLayerSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 系统级配置目录。
fn system_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(program_data) = std::env::var_os("ProgramData") {
            return PathBuf::from(program_data).join("kiana");
        }
        return PathBuf::from(r"C:\ProgramData\kiana");
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/kiana")
    }
}

/// 数组合并策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayMergeMode {
    /// 高层数组整体替换低层数组（默认）。
    Replace,
    /// 低层在前、高层在后拼接，按 canonical JSON 去重。
    ConcatDedup,
}

/// 按 dotted key path 决定数组合并策略。
///
/// 表驱动的理由：每类 key 的语义不同。权限规则、deny/allow 列表、hooks 事件、
/// 扩展/技能包列表是“集合”，跨层应当累加；而 `npmCommand` 这类命令行顺序敏感，
/// `modelThinkingLevels` 这类对象由对象合并处理，都不应 concat。默认 [`Replace`]，
/// 只有本函数明确列出的路径才 concat，新增设置项时需要逐项评审。
pub fn array_merge_mode(path: &str) -> ArrayMergeMode {
    match path {
        "planning.readOnlyShell.allow" | "planning.readOnlyShell.deny" => {
            ArrayMergeMode::ConcatDedup
        }
        "sandbox.filesystem.writableRoots" | "sandbox.filesystem.readOnlySubpaths" => {
            ArrayMergeMode::ConcatDedup
        }
        // 权限规则与目录：跨层累加，否则项目层会把用户层的 deny 覆盖掉。
        "permissions.rules"
        | "permissions.allow"
        | "permissions.deny"
        | "permissions.ask"
        | "permissions.addDirs"
        | "permissions.additionalDirectories"
        | "permissions.workspaceRoots"
        | "permissions.enabledMcpjsonServers"
        | "permissions.disabledMcpjsonServers"
        | "permissions.allowedMcpServers"
        | "permissions.allowed_mcp_servers"
        | "permissions.deniedMcpServers"
        | "permissions.denied_mcp_servers" => ArrayMergeMode::ConcatDedup,
        // managed policy 的 MCP allow/deny（顶层或 `permissions` 里）：deny 必须
        // 跨层累加；allow 的“只读 managed”在 policy 应用阶段处理，但这里仍用
        // concat 保留所有层的输入，否则无法在 `origins` 里看到被策略丢弃的来源。
        "allowedMcpServers" | "allowed_mcp_servers" | "deniedMcpServers" | "denied_mcp_servers" => {
            ArrayMergeMode::ConcatDedup
        }
        // 资源/扩展类列表：用户装一份、项目再装一份是常见需求。
        "extensions" | "prompts" | "themes" | "packages" | "skills" | "enabledModels" => {
            ArrayMergeMode::ConcatDedup
        }
        // hooks 的事件名是开放的（PreToolUse/PostToolUse/...），所有事件数组都累加。
        path if path.starts_with("hooks.") => ArrayMergeMode::ConcatDedup,
        _ => ArrayMergeMode::Replace,
    }
}

/// 层文件的解析模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerLoadMode {
    /// 宽松：保留旧 settings.json，校验设置记录与计划配置。
    Lenient,
    /// 严格：未知字段/类型错误带文件、行列与 key path。
    Strict,
}

impl LayerLoadMode {
    /// 该来源的默认模式。
    pub fn default_for(source: ConfigLayerSource) -> Self {
        if source.is_strict_by_default() {
            Self::Strict
        } else {
            Self::Lenient
        }
    }
}

/// 层加载失败（只有 IO 或 JSON 语法错误；字段级问题是诊断，不是失败）。
#[derive(Debug)]
pub enum LayerLoadError {
    /// 读文件失败。
    Io {
        /// 文件。
        path: PathBuf,
        /// 底层错误。
        error: std::io::Error,
    },
    /// JSON 语法错误（带 1-based 行列）。
    Parse(Box<StrictDiagnostic>),
}

impl std::fmt::Display for LayerLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(formatter, "{}: {error}", path.display()),
            Self::Parse(diagnostic) => write!(formatter, "{diagnostic}"),
        }
    }
}

impl std::error::Error for LayerLoadError {}

/// 一层配置。
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigLayer {
    /// 来源。
    pub source: ConfigLayerSource,
    /// 区分同一来源的配置，例如选中的 profile 名称。
    pub label: Option<String>,
    /// 文件路径（内存层为 `None`）。
    pub path: Option<PathBuf>,
    /// 解析后的 JSON 对象。非对象输入会被规范化为空对象并记录诊断。
    pub value: Value,
    /// Schema 诊断。宽松加载仍会检查 `env`、`profiles` 和 `planning`。
    pub diagnostics: Vec<StrictDiagnostic>,
    // Preserve which profile definitions can control each flattened environment entry.
    pub(super) profile_env_defined_in: HashMap<String, ConfigLayerSource>,
    // A flattened profile can carry a defaultTools base used when no lower list exists.
    default_tools_start_from_empty: bool,
    supplemental_policy: bool,
}

enum FileLoadPurpose<'a> {
    Layer,
    SettingsManager,
    Standard,
    Validation(&'a mut Sha256),
}

impl<'a> FileLoadPurpose<'a> {
    fn for_policy(for_manager: bool, aggregate: Option<&'a mut Sha256>) -> Self {
        match (aggregate, for_manager) {
            (Some(aggregate), _) => Self::Validation(aggregate),
            (None, true) => Self::SettingsManager,
            (None, false) => Self::Standard,
        }
    }
}

impl ConfigLayer {
    /// 从内存 JSON 值构造。非对象根会被规范化为 `{}`。
    pub fn new(source: ConfigLayerSource, value: Value) -> Self {
        let (mut value, mut diagnostics) =
            normalize_root(None, value, source.is_strict_by_default());
        diagnostics.extend(validate_settings_records(Path::new("<memory>"), "", &value));
        let mode = LayerLoadMode::default_for(source);
        diagnostics.extend(
            validate_planning_settings(Path::new("<memory>"), "", &value)
                .into_iter()
                .map(|mut diagnostic| {
                    set_field_severity(source, mode, &mut diagnostic);
                    diagnostic
                }),
        );
        let file = Path::new("<memory>");
        diagnostics.extend(
            validate_model_and_tool_settings(file, "", &value)
                .into_iter()
                .map(|mut diagnostic| {
                    set_field_severity(source, mode, &mut diagnostic);
                    diagnostic
                }),
        );
        if source == ConfigLayerSource::User {
            diagnostics.extend(validate_hook_trust(file, "", &value));
        }
        normalize_layer_hook_trust(source, file, &mut value, &mut diagnostics);
        Self {
            source,
            label: None,
            path: None,
            value,
            diagnostics,
            profile_env_defined_in: HashMap::new(),
            default_tools_start_from_empty: false,
            supplemental_policy: false,
        }
    }

    /// 设置参与指纹计算的标签。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub(super) fn with_default_tools_start_from_empty(mut self, enabled: bool) -> Self {
        self.default_tools_start_from_empty = enabled;
        self
    }

    /// 带文件路径的内存层。
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        for diagnostic in &mut self.diagnostics {
            if is_settings_record_path(&diagnostic.key_path)
                || is_planning_path(&diagnostic.key_path)
                || is_hook_trust_path(&diagnostic.key_path)
            {
                diagnostic.file = path.clone();
            }
        }
        self.path = Some(path);
        self
    }

    /// [`Self::new`] 的别名。
    pub fn from_value(source: ConfigLayerSource, value: Value) -> Self {
        Self::new(source, value)
    }

    /// 该层是否为“空层”（没有文件内容）。
    pub fn is_empty(&self) -> bool {
        self.value.as_object().is_none_or(Map::is_empty)
    }

    fn is_empty_for_policy(&self) -> bool {
        self.value.as_object().is_none_or(|object| {
            object
                .keys()
                .all(|key| matches!(key.as_str(), "$schema" | "settingsVersion"))
        })
    }

    /// 对本层 JSON 内容与可选标签生成 SHA-256 指纹。
    pub fn fingerprint(&self) -> String {
        layer_fingerprint(self)
    }

    /// 从文件加载。
    ///
    /// 文件不存在返回 `Ok(None)`（调用方跳过该层）；IO 错误与 JSON 语法错误返回
    /// `Err`。严格模式的字段级问题放在 [`ConfigLayer::diagnostics`] 中，由
    /// [`ConfigLayers::resolve`] 决定该层能否参与合并。
    pub fn load_file(
        source: ConfigLayerSource,
        path: &Path,
        mode: LayerLoadMode,
    ) -> Result<Option<Self>, LayerLoadError> {
        Self::load_file_inner(source, path, mode, FileLoadPurpose::Layer)
    }

    pub(super) fn load_settings_file(
        source: ConfigLayerSource,
        path: &Path,
    ) -> Result<Option<Self>, LayerLoadError> {
        Self::load_file_inner(
            source,
            path,
            LayerLoadMode::default_for(source),
            FileLoadPurpose::SettingsManager,
        )
    }

    fn load_file_inner(
        source: ConfigLayerSource,
        path: &Path,
        mode: LayerLoadMode,
        purpose: FileLoadPurpose<'_>,
    ) -> Result<Option<Self>, LayerLoadError> {
        let io_error = |error| LayerLoadError::Io {
            path: path.to_path_buf(),
            error,
        };
        let Some(mut file) = super::storage::open_settings_file(path).map_err(io_error)? else {
            return Ok(None);
        };
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(io_error)?;
        Self::parse_file_text(source, path, &text, mode, purpose).map(Some)
    }

    /// 用已读出的设置文本加载该层，使单键查询的值和指纹来自同一次读取。
    pub(super) fn parse_settings_file(
        source: ConfigLayerSource,
        path: &Path,
        text: &str,
    ) -> Result<Self, LayerLoadError> {
        Self::parse_file_text(
            source,
            path,
            text,
            LayerLoadMode::default_for(source),
            FileLoadPurpose::SettingsManager,
        )
    }

    fn parse_file_text(
        source: ConfigLayerSource,
        path: &Path,
        text: &str,
        mode: LayerLoadMode,
        purpose: FileLoadPurpose<'_>,
    ) -> Result<Self, LayerLoadError> {
        let migrate = matches!(purpose, FileLoadPurpose::SettingsManager);
        let (mut value, mut diagnostics) = match (migrate, mode) {
            _ if text
                .strip_prefix('\u{feff}')
                .unwrap_or(text)
                .trim()
                .is_empty() =>
            {
                (Value::Object(Map::new()), Vec::new())
            }
            (true, LayerLoadMode::Lenient) => {
                let text = text.strip_prefix('\u{feff}').unwrap_or(text);
                (parse_manager_layer(source, path, text)?, Vec::new())
            }
            (false, LayerLoadMode::Lenient) => {
                let text = text.strip_prefix('\u{feff}').unwrap_or(text);
                let value = serde_json::from_str(text).map_err(|error| {
                    layer_parse_error(
                        source,
                        path,
                        error.line().max(1),
                        error.column().max(1),
                        format!("invalid JSON: {error}"),
                    )
                })?;
                (value, Vec::new())
            }
            (_, LayerLoadMode::Strict) => {
                parse_strict_settings(path, text, resolved_layer_schema()).map_err(
                    |mut diagnostic| {
                        diagnostic.severity = severity_for_source(source, diagnostic.kind);
                        LayerLoadError::Parse(diagnostic)
                    },
                )?
            }
        };
        if mode == LayerLoadMode::Lenient && !text.trim().is_empty() {
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            diagnostics = if matches!(purpose, FileLoadPurpose::Layer) {
                let mut diagnostics = validate_settings_records(path, text, &value);
                diagnostics.extend(validate_planning_settings(path, text, &value));
                diagnostics.extend(validate_hook_trust(path, text, &value));
                diagnostics.extend(validate_model_and_tool_settings(path, text, &value));
                diagnostics
            } else {
                validate_strict_settings(path, text, &value, resolved_layer_schema())
            };
        }
        // 从文件加载时就确定严重性，直接读取层诊断和读取合并诊断的调用方看到相同结果。
        for diagnostic in &mut diagnostics {
            if !is_settings_record_path(&diagnostic.key_path) {
                set_field_severity(source, mode, diagnostic);
            }
        }
        if migrate && (mode == LayerLoadMode::Lenient || value.is_object()) {
            value = migrate_scope_value(value)
                .map_err(|error| layer_parse_error(source, path, 1, 1, error.to_string()))?;
        }
        if let FileLoadPurpose::Validation(aggregate) = purpose {
            hash_validation_layer(aggregate, source, &value);
        }
        let (mut value, _) = normalize_root(Some(path), value, false);
        normalize_layer_hook_trust(source, path, &mut value, &mut diagnostics);
        Ok(Self {
            source,
            label: None,
            path: Some(path.to_path_buf()),
            value,
            diagnostics,
            profile_env_defined_in: HashMap::new(),
            default_tools_start_from_empty: false,
            supplemental_policy: false,
        })
    }

    fn into_supplemental_policy(mut self) -> Self {
        self.supplemental_policy = true;
        if let Ok(found) = settings_version(&self.value)
            && found > CURRENT_SETTINGS_VERSION
        {
            self.diagnostics.push(diagnostic_for_source(
                self.source,
                StrictDiagnostic::new(
                    self.path.clone().expect("supplemental policy has a source path"),
                    "settingsVersion".into(),
                    StrictDiagnosticKind::InvalidValue,
                    format!("Policy settings use version {found}; supported version is {CURRENT_SETTINGS_VERSION}"),
                ),
            ));
        }
        self
    }

    pub(super) fn field_error_count(&self) -> usize {
        if !self.source.is_policy_source() {
            return 0;
        }
        self.diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity == Severity::Error
                    && matches!(
                        diagnostic.kind,
                        StrictDiagnosticKind::InvalidType
                            | StrictDiagnosticKind::InvalidValue
                            | StrictDiagnosticKind::UnknownField
                    )
            })
            .count()
            + usize::from(has_invalid_permission_deny(self))
    }

    /// 是否因策略层字段错误而未参与普通合并。
    pub fn is_rejected(&self) -> bool {
        self.field_error_count() != 0
    }

    fn rejected_restrictions(&self) -> Self {
        let project = |fields: &Map<String, Value>, parent: &str| {
            fields
                .iter()
                .filter(|(key, _)| {
                    let mcp_key = matches!(
                        key.as_str(),
                        "allowedMcpServers"
                            | "allowed_mcp_servers"
                            | "deniedMcpServers"
                            | "denied_mcp_servers"
                    );
                    // MCP 的坏名单已有 fail-closed 语义，保留给策略解析器处理。
                    mcp_key
                        || (matches!(
                            key.as_str(),
                            "allowManagedPermissionRulesOnly"
                                | "allow_managed_permission_rules_only"
                                | "allowManagedHooksOnly"
                                | "allow_managed_hooks_only"
                                | "disableBypassPermissionsMode"
                                | "disable_bypass_permissions_mode"
                        ) || (parent == "permissions"
                            && matches!(key.as_str(), "deny" | "ask")))
                            && !self.has_field_error(&child_key_path(parent, key))
                })
                .map(|(key, value)| {
                    let mut value = value.clone();
                    if parent == "permissions"
                        && matches!(key.as_str(), "deny" | "ask")
                        && let Some(rules) = value.as_array_mut()
                    {
                        add_rejected_command_prefixes(rules);
                    }
                    (key.clone(), value)
                })
                .collect::<Map<_, _>>()
        };
        let mut restrictions = self
            .value
            .as_object()
            .map(|fields| project(fields, ""))
            .unwrap_or_default();
        if self.value["disableAllHooks"] == true {
            restrictions.insert("disableAllHooks".to_owned(), Value::Bool(true));
        }
        if let Some(fields) = self.value.get("permissions").and_then(Value::as_object) {
            let permissions = project(fields, "permissions");
            if !permissions.is_empty() {
                restrictions.insert("permissions".to_string(), Value::Object(permissions));
            }
        }
        Self::new(self.source, Value::Object(restrictions))
    }

    fn has_field_error(&self, path: &str) -> bool {
        self.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == Severity::Error
                && (diagnostic.key_path == path
                    || diagnostic
                        .key_path
                        .strip_prefix(path)
                        .is_some_and(|suffix| suffix.starts_with('.')))
        })
    }
}

fn normalize_layer_hook_trust(
    source: ConfigLayerSource,
    file: &Path,
    value: &mut Value,
    diagnostics: &mut Vec<StrictDiagnostic>,
) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let Some(raw) = object.get_mut("hookTrust") else {
        return;
    };
    if source == ConfigLayerSource::User {
        for diagnostic in diagnostics
            .iter_mut()
            .filter(|diagnostic| is_hook_trust_path(&diagnostic.key_path))
        {
            diagnostic.message = format!("{source} layer: {}", diagnostic.message);
        }
        if let Some(hashes) = normalized_hook_trust(raw) {
            *raw = hashes;
        } else {
            object.shift_remove("hookTrust");
        }
        return;
    }
    object.shift_remove("hookTrust");
    diagnostics.retain(|diagnostic| !is_hook_trust_path(&diagnostic.key_path));
    if matches!(
        source,
        ConfigLayerSource::Project | ConfigLayerSource::Local
    ) {
        let mut diagnostic = StrictDiagnostic::new(
            file.to_path_buf(),
            "hookTrust".to_owned(),
            StrictDiagnosticKind::InvalidValue,
            format!(
                "hookTrust from the {source} layer is ignored; only user settings can approve hooks"
            ),
        );
        diagnostic.code = HOOK_TRUST_IN_PROJECT_LAYER_IGNORED;
        diagnostics.push(diagnostic);
    }
}

impl SettingsManager {
    /// Project a scope into a session layer, preserving explicit settings for validation.
    pub fn scoped_config_layer_value(&self, scope: SettingsScope) -> Value {
        let state = self.read_state();
        let snapshot = match scope {
            SettingsScope::Global => &state.global_settings,
            SettingsScope::Project => &state.project_settings,
            scope => {
                return state
                    .layers
                    .layers()
                    .iter()
                    .rev()
                    .find(|layer| layer.source == scope.layer_source())
                    .map_or_else(|| Value::Object(Map::new()), |layer| layer.value.clone());
            }
        };
        let mut value = serde_json::to_value(&snapshot.typed).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            for key in ["env", "profiles", "sandbox"] {
                if let Some(raw) = snapshot.raw.get(key) {
                    object.insert(key.to_owned(), raw.clone());
                }
            }
        }
        value
    }
}

fn resolved_layer_schema() -> &'static FieldSchema {
    static SCHEMA: OnceLock<FieldSchema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        let mut schema = strict_settings_schema();
        // The response language is a raw setting and must also work in policy files.
        schema
            .fields
            .insert("output_language".to_string(), FieldSchema::string());
        schema
    })
}

fn severity_for_source(source: ConfigLayerSource, kind: StrictDiagnosticKind) -> Severity {
    if source.is_policy_source() && kind != StrictDiagnosticKind::DeprecatedKey {
        Severity::Error
    } else {
        Severity::Warning
    }
}

fn set_field_severity(
    source: ConfigLayerSource,
    mode: LayerLoadMode,
    diagnostic: &mut StrictDiagnostic,
) {
    diagnostic.severity = match diagnostic.code {
        PLANNING_INVALID_VALUE | APPLY_PATCH_FREEFORM_UNSUPPORTED => Severity::Warning,
        _ if diagnostic.key_path == "fallbackModels"
            || diagnostic.key_path.starts_with("fallbackModels.") =>
        {
            Severity::Warning
        }
        PLANNING_UNKNOWN_KEY if mode == LayerLoadMode::Lenient => Severity::Warning,
        _ => severity_for_source(source, diagnostic.kind),
    };
}

fn diagnostic_for_source(
    source: ConfigLayerSource,
    mut diagnostic: StrictDiagnostic,
) -> StrictDiagnostic {
    diagnostic.severity = severity_for_source(source, diagnostic.kind);
    diagnostic
}

fn parse_manager_layer(
    source: ConfigLayerSource,
    path: &Path,
    text: &str,
) -> Result<Value, LayerLoadError> {
    kiana_json::js_parse::parse(text).map_err(|error| {
        // 某些 V8 错误模板不附带坐标。再取一次语法诊断的行列，保留原始错误文案。
        let (line, column) = error.position.unwrap_or_else(|| {
            serde_json::from_str::<Value>(text)
                .err()
                .map_or((1, 1), |error| (error.line().max(1), error.column().max(1)))
        });
        layer_parse_error(source, path, line, column, format!("invalid JSON: {error}"))
    })
}

fn layer_parse_error(
    source: ConfigLayerSource,
    path: &Path,
    line: usize,
    column: usize,
    message: String,
) -> LayerLoadError {
    let mut diagnostic = StrictDiagnostic::new(
        path.to_path_buf(),
        String::new(),
        StrictDiagnosticKind::ParseError,
        message,
    );
    let position = TextPosition { line, column };
    diagnostic.line = line;
    diagnostic.column = column;
    diagnostic.range = Some(TextRange {
        start: position,
        end: position,
    });
    LayerLoadError::Parse(Box::new(diagnostic_for_source(source, diagnostic)))
}

/// 非对象根（数组/标量）按空对象处理；`emit_diagnostic` 为真时补一条诊断。
fn normalize_root(
    path: Option<&Path>,
    value: Value,
    emit_diagnostic: bool,
) -> (Value, Vec<StrictDiagnostic>) {
    if value.is_object() {
        return (value, Vec::new());
    }
    let mut diagnostic = StrictDiagnostic::new(
        path.unwrap_or_else(|| Path::new("<memory>")).to_path_buf(),
        String::new(),
        StrictDiagnosticKind::InvalidType,
        format!(
            "expected object at the top level, found {}",
            describe_value(&value)
        ),
    );
    diagnostic.severity = Severity::Error;
    let diagnostics = if emit_diagnostic {
        vec![diagnostic]
    } else {
        Vec::new()
    };
    (Value::Object(Map::new()), diagnostics)
}

fn describe_value(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(super) struct PolicyLoad {
    pub base: Result<Option<ConfigLayer>, LayerLoadError>,
    pub dropins: Vec<ConfigLayer>,
    pub diagnostics: Vec<StrictDiagnostic>,
}

impl PolicyLoad {
    pub(super) fn for_manager(
        source: ConfigLayerSource,
        path: &Path,
        reader: &dyn MdmPolicyReader,
    ) -> Self {
        Self::read(source, path, reader, true, None)
    }

    fn read(
        source: ConfigLayerSource,
        path: &Path,
        reader: &dyn MdmPolicyReader,
        for_manager: bool,
        mut aggregate: Option<&mut Sha256>,
    ) -> Self {
        let mode = LayerLoadMode::default_for(source);
        let mut load = Self {
            base: Ok(None),
            dropins: Vec::new(),
            diagnostics: Vec::new(),
        };
        let probe = |source_kind, deadline, diagnostics: &mut Vec<StrictDiagnostic>| {
            let path = managed_mdm::MdmSourceKind::path(&source_kind);
            let result = managed_mdm::read_payload(reader, &source_kind, deadline);
            match result {
                Ok(Some(text)) => {
                    let payload = text.strip_prefix('\u{feff}').unwrap_or(&text);
                    let parsed = ConfigLayer::parse_file_text(
                        source,
                        &path,
                        &text,
                        mode,
                        FileLoadPurpose::for_policy(for_manager, None),
                    );
                    match parsed.map(ConfigLayer::into_supplemental_policy) {
                        Ok(layer)
                            if !payload.trim().is_empty()
                                && !layer.is_rejected()
                                && !layer.is_empty_for_policy() =>
                        {
                            Some(layer)
                        }
                        Ok(layer) if !layer.diagnostics.is_empty() => {
                            diagnostics.extend(layer.diagnostics.into_iter().map(
                                |mut diagnostic| {
                                    diagnostic.severity = Severity::Warning;
                                    diagnostic
                                },
                            ));
                            None
                        }
                        Ok(_) => {
                            diagnostics.push(policy_warning(
                                &path,
                                "invalid_mdm_payload",
                                "MDM policy is empty or invalid".into(),
                            ));
                            None
                        }
                        Err(LayerLoadError::Parse(mut diagnostic)) => {
                            diagnostic.severity = Severity::Warning;
                            diagnostics.push(*diagnostic);
                            None
                        }
                        Err(error) => {
                            diagnostics.push(policy_warning(
                                &path,
                                "invalid_mdm_payload",
                                error.to_string(),
                            ));
                            None
                        }
                    }
                }
                Ok(None) => None,
                Err(error) => {
                    let code = if error.kind() == std::io::ErrorKind::TimedOut {
                        "probe_timeout"
                    } else {
                        "probe_failed"
                    };
                    diagnostics.push(policy_warning(&path, code, error.to_string()));
                    None
                }
            }
        };
        let deadline = std::time::Instant::now()
            + reader.timeout().min(std::time::Duration::from_millis(
                managed_mdm::MDM_PROBE_TIMEOUT_MS,
            ));
        if source == ConfigLayerSource::Managed
            && let Some(layer) = reader
                .primary_sources()
                .into_iter()
                .find_map(|kind| probe(kind, deadline, &mut load.diagnostics))
        {
            if let Some(aggregate) = aggregate {
                hash_validation_layer(aggregate, source, &layer.value);
            }
            load.base = Ok(Some(layer));
            return load;
        }
        let base_purpose = FileLoadPurpose::for_policy(for_manager, aggregate.as_deref_mut());
        load.base = ConfigLayer::load_file_inner(source, path, mode, base_purpose);
        for directory in managed_files::directories(source, path) {
            managed_files::read(&directory, |path, result| {
                let purpose = FileLoadPurpose::for_policy(for_manager, aggregate.as_deref_mut());
                let result = result
                    .map_err(|error| LayerLoadError::Io {
                        path: path.into(),
                        error,
                    })
                    .and_then(|text| {
                        ConfigLayer::parse_file_text(source, path, &text, mode, purpose)
                    });
                match result {
                    Ok(layer) => load.dropins.push(layer.into_supplemental_policy()),
                    Err(LayerLoadError::Parse(diagnostic)) => load.diagnostics.push(*diagnostic),
                    Err(LayerLoadError::Io { error, .. }) => {
                        let code = if error.kind() == std::io::ErrorKind::PermissionDenied {
                            "permission_denied"
                        } else {
                            "dropin_read_failed"
                        };
                        load.diagnostics
                            .push(policy_warning(path, code, error.to_string()));
                    }
                }
            });
        }
        // 只在本机与文件来源均无策略且无加载/解析错误时尝试 Windows 用户来源，
        // 避免高权限机器策略损坏时静默回退到低权限 HKCU。
        if source == ConfigLayerSource::Managed
            && load.diagnostics.is_empty()
            && load
                .base
                .as_ref()
                .is_ok_and(|layer| layer.as_ref().is_none_or(ConfigLayer::is_empty_for_policy))
            && load.dropins.iter().all(ConfigLayer::is_empty_for_policy)
            && let Some(kind) = reader.fallback_source()
            && let Some(layer) = probe(kind, deadline, &mut load.diagnostics)
        {
            let had_base_file = matches!(&load.base, Ok(Some(_)));
            if let Some(aggregate) = aggregate
                && !had_base_file
            {
                hash_validation_layer(aggregate, source, &layer.value);
            }
            load.dropins.clear();
            load.base = Ok(Some(layer));
        }
        load
    }
}

fn policy_warning(path: &Path, code: &'static str, message: String) -> StrictDiagnostic {
    let mut diagnostic = StrictDiagnostic::new(
        path.to_path_buf(),
        String::new(),
        StrictDiagnosticKind::LayerRejected,
        format!("{code}: {message}"),
    );
    diagnostic.code = code;
    diagnostic
}

fn hash_validation_layer(aggregate: &mut Sha256, source: ConfigLayerSource, value: &Value) {
    aggregate.update(source.as_str().as_bytes());
    aggregate.update([0u8]);
    aggregate.update(Sha256::digest(canonical_json(value).as_bytes()));
}

/// 会阻止发布有效配置的层栈错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigLayersError {
    /// 选中的 profile 无法解析。
    #[error(transparent)]
    Profile(#[from] ProfileError),
    /// 严格策略层含有未知的计划设置键。
    #[error("{0}")]
    UnknownPolicyPlanningKey(Box<StrictDiagnostic>),
    /// 策略文件由更高版本的设置格式生成。
    #[error("Policy settings file {path} uses version {found}; supported version is {supported}")]
    PolicyVersionTooNew {
        /// 出错的策略文件。
        path: PathBuf,
        /// 文件声明的版本。
        found: u64,
        /// 支持的最高版本。
        supported: u64,
    },
}

#[derive(Debug, Clone, Copy, Default)]
enum MergeMode {
    #[default]
    Layered,
    SettingsV0,
    CliOverlay,
}

/// 多层配置集合。
#[derive(Debug, Clone, Default)]
pub struct ConfigLayers {
    layers: Arc<Vec<ConfigLayer>>,
    mode: MergeMode,
    planning_paths: Option<Arc<PlanningPaths>>,
    policy_diagnostics: Arc<Vec<(ConfigLayerSource, StrictDiagnostic)>>,
}

#[derive(Debug)]
struct PlanningPaths {
    cwd: PathBuf,
    agent_dir: PathBuf,
}

impl ConfigLayers {
    /// 空集合。
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn for_settings_manager(cwd: PathBuf, agent_dir: PathBuf) -> Self {
        Self {
            mode: MergeMode::SettingsV0,
            planning_paths: Some(Arc::new(PlanningPaths { cwd, agent_dir })),
            ..Self::default()
        }
    }

    /// Add the defaults supplied by an explicit environment snapshot.
    pub fn with_env_defaults(mut self, snapshot: &EnvSnapshot) -> Self {
        let mut values = Map::new();
        let mut diagnostics = Vec::new();
        let mut aliases = EnvAliasResolver::default();
        for spec in env_registry()
            .iter()
            .filter(|spec| spec.class == EnvClass::A && spec.wired)
        {
            let Some(key) = spec.settings_key else {
                continue;
            };
            let names = std::iter::once(spec.name).chain(spec.aliases.iter().copied());
            let Some((name, value)) = names
                .filter_map(|name| snapshot.get(name).map(|value| (name, value)))
                .find(|(_, value)| !value.trim().is_empty())
            else {
                continue;
            };
            if let (_, Some(warning)) = aliases.resolve(name) {
                diagnostics.push(StrictDiagnostic::new(
                    PathBuf::from("<environment>"),
                    key.to_string(),
                    StrictDiagnosticKind::DeprecatedKey,
                    warning,
                ));
            }
            values.insert(key.to_string(), Value::String(value.to_string()));
        }
        if values.is_empty() {
            self.remove_source(ConfigLayerSource::EnvDefault);
        } else {
            let mut layer = ConfigLayer::new(ConfigLayerSource::EnvDefault, Value::Object(values));
            layer.diagnostics.extend(diagnostics);
            self.replace_layer(layer);
        }
        self
    }

    pub(super) fn replace_layer(&mut self, layer: ConfigLayer) {
        let layers = Arc::make_mut(&mut self.layers);
        if let Some(existing) = layers.iter_mut().find(|item| item.source == layer.source) {
            *existing = layer;
        } else {
            let index = layers
                .iter()
                .position(|item| item.source.precedence() > layer.source.precedence())
                .unwrap_or(layers.len());
            layers.insert(index, layer);
        }
    }

    pub(super) fn remove_source(&mut self, source: ConfigLayerSource) {
        Arc::make_mut(&mut self.layers).retain(|layer| layer.source != source);
    }

    /// 返回替换指定来源后的层栈，保留原来的合并模式。
    pub fn with_replaced_source(&self, layer: ConfigLayer) -> Self {
        let mut layers = self.clone();
        layers.remove_source(layer.source);
        layers.replace_layer(layer);
        layers
    }

    pub(super) fn set_policy_diagnostics(
        &mut self,
        diagnostics: Vec<(ConfigLayerSource, StrictDiagnostic)>,
    ) {
        self.policy_diagnostics = Arc::new(diagnostics);
    }

    pub(super) fn policy_load_diagnostics(&self) -> &[(ConfigLayerSource, StrictDiagnostic)] {
        &self.policy_diagnostics
    }

    pub(super) fn supplemental_policy_diagnostics(
        &self,
    ) -> impl Iterator<Item = Cow<'_, StrictDiagnostic>> {
        self.policy_diagnostics
            .iter()
            .map(|(_, diagnostic)| Cow::Borrowed(diagnostic))
            .chain(
                self.layers
                    .iter()
                    .filter(|layer| layer.supplemental_policy)
                    .flat_map(|layer| {
                        layer
                            .diagnostics
                            .iter()
                            .map(Cow::Borrowed)
                            .chain(invalid_permission_deny(layer).map(Cow::Owned))
                    }),
            )
    }

    pub(super) fn remove_policy_dropins(&mut self, source: ConfigLayerSource, base: &Path) {
        Arc::make_mut(&mut self.layers)
            .retain(|layer| layer.source != source || layer.path.as_deref() == Some(base));
    }

    /// 追加一层。同一来源可以出现多次，按追加顺序合并（后追加的更高）。
    pub fn push(&mut self, layer: ConfigLayer) -> &mut Self {
        Arc::make_mut(&mut self.layers).push(layer);
        self
    }

    /// 链式追加。
    pub fn with_layer(mut self, layer: ConfigLayer) -> Self {
        self.push(layer);
        self
    }

    /// [`Self::push`] 的别名。
    pub fn add_layer(&mut self, layer: ConfigLayer) -> &mut Self {
        self.push(layer)
    }

    /// 已追加的层。
    pub fn layers(&self) -> &[ConfigLayer] {
        &self.layers
    }

    /// 按标准路径加载所有存在的层。
    ///
    /// 只加载实际存在的文件；不存在的层跳过（返回 `None`）。IO/语法错误收集到
    /// `errors`，不阻止其它层参与合并。
    pub fn load_standard(cwd: &Path) -> (Self, Vec<LayerLoadError>) {
        Self::load_standard_filtered(cwd, |_| true)
    }

    /// 按注入路径加载存在的文件层，逐层返回加载错误。
    pub fn with_paths(cwd: &Path, paths: &ConfigPaths) -> (Self, Vec<LayerLoadError>) {
        Self::with_paths_and_mdm(cwd, paths, &PlatformMdmPolicyReader)
    }

    /// 使用注入的 MDM 探测器加载标准配置层。
    pub fn with_paths_and_mdm(
        cwd: &Path,
        paths: &ConfigPaths,
        reader: &dyn MdmPolicyReader,
    ) -> (Self, Vec<LayerLoadError>) {
        Self::load_filtered_with_paths(cwd, paths, |_| true, None, reader)
    }

    /// 同 [`Self::load_standard`]，但按来源过滤（例如项目未受信时跳过
    /// Project/Local 层）。
    pub fn load_standard_filtered(
        cwd: &Path,
        include: impl Fn(ConfigLayerSource) -> bool,
    ) -> (Self, Vec<LayerLoadError>) {
        Self::load_filtered_with_paths(
            cwd,
            &ConfigPaths::default(),
            include,
            None,
            &PlatformMdmPolicyReader,
        )
    }

    /// 加载文件层及其诊断，同时计算归一化之前的原始层聚合指纹。
    ///
    /// 聚合按优先级写入来源名、NUL 与层内容 canonical JSON 的 32 字节 SHA-256；
    /// 缺失或解析失败的文件不参与聚合。
    pub fn load_for_validation(
        cwd: &Path,
        paths: &ConfigPaths,
        include: impl Fn(ConfigLayerSource) -> bool,
    ) -> (Self, Vec<LayerLoadError>, String) {
        let mut aggregate = Sha256::new();
        let (layers, errors) = Self::load_filtered_with_paths(
            cwd,
            paths,
            |source| source != ConfigLayerSource::EnvDefault && include(source),
            Some(&mut aggregate),
            &PlatformMdmPolicyReader,
        );
        (layers, errors, finish_fingerprint(aggregate))
    }

    fn load_filtered_with_paths(
        cwd: &Path,
        paths: &ConfigPaths,
        include: impl Fn(ConfigLayerSource) -> bool,
        mut aggregate: Option<&mut Sha256>,
        reader: &dyn MdmPolicyReader,
    ) -> (Self, Vec<LayerLoadError>) {
        let mut errors = Vec::new();
        let mut layers = Self {
            planning_paths: Some(Arc::new(PlanningPaths {
                cwd: cwd.to_path_buf(),
                agent_dir: kiana_core::config::get_agent_dir(),
            })),
            ..Self::default()
        };
        for source in ConfigLayerSource::ALL {
            if !include(source) {
                continue;
            }
            if source == ConfigLayerSource::EnvDefault {
                layers = layers.with_env_defaults(&EnvSnapshot::from_process());
                continue;
            }
            let Some(path) = source.standard_path_with(paths, cwd) else {
                continue;
            };
            if source.is_policy_source() {
                let load = PolicyLoad::read(source, &path, reader, false, aggregate.as_deref_mut());
                match load.base {
                    Ok(Some(layer)) => {
                        layers.push(layer);
                    }
                    Ok(None) => {}
                    Err(error) => errors.push(error),
                }
                for layer in load.dropins {
                    layers.push(layer);
                }
                Arc::make_mut(&mut layers.policy_diagnostics).extend(
                    load.diagnostics
                        .into_iter()
                        .map(|diagnostic| (source, diagnostic)),
                );
                continue;
            }
            let mode = LayerLoadMode::default_for(source);
            let purpose = aggregate
                .as_deref_mut()
                .map_or(FileLoadPurpose::Standard, FileLoadPurpose::Validation);
            match ConfigLayer::load_file_inner(source, &path, mode, purpose) {
                Ok(Some(layer)) => {
                    layers.push(layer);
                }
                Ok(None) => {}
                Err(error) => errors.push(error),
            }
        }
        (layers, errors)
    }

    /// 合并所有层，应用 managed policy，产出有效配置。
    ///
    /// 层按 [`ConfigLayerSource::precedence`] 排序（同优先级保持追加顺序），
    /// 低层先、高层后。普通容器 key（例如 `permissions`）由
    /// [`MergedConfig::origin`] 汇总其后代里优先级最高的来源。
    pub fn resolve(&self) -> Result<MergedConfig, ConfigLayersError> {
        let ordered = ordered_layers(&self.layers);

        let mut value = Value::Object(Map::new());
        let mut merge = MergeState::default();
        let mut diagnostics: Vec<_> = self
            .policy_diagnostics
            .iter()
            .map(|(_, diagnostic)| diagnostic.clone())
            .collect();
        let mut planning_validation_keys = HashSet::new();
        let mut managed_plan_mode = None;
        let mut restrictions = Vec::with_capacity(ordered.len());
        let mut applied = Vec::with_capacity(ordered.len());
        for layer in ordered {
            if layer.source.is_policy_source()
                && !layer.supplemental_policy
                && let Ok(found) = settings_version(&layer.value)
                && found > CURRENT_SETTINGS_VERSION
            {
                return Err(ConfigLayersError::PolicyVersionTooNew {
                    path: layer
                        .path
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("<memory>")),
                    found,
                    supported: CURRENT_SETTINGS_VERSION,
                });
            }
            for diagnostic in &layer.diagnostics {
                if !layer.supplemental_policy
                    && diagnostic.code == PLANNING_UNKNOWN_KEY
                    && diagnostic.severity == Severity::Error
                {
                    return Err(ConfigLayersError::UnknownPolicyPlanningKey(Box::new(
                        diagnostic.clone(),
                    )));
                }
                if layer.supplemental_policy
                    || !matches!(
                        diagnostic.code,
                        PLANNING_UNKNOWN_KEY | PLANNING_INVALID_VALUE
                    )
                    || planning_validation_keys.insert(diagnostic.key_path.clone())
                {
                    diagnostics.push(diagnostic.clone());
                }
            }
            diagnostics.extend(invalid_permission_deny(layer));
            let errors = layer.field_error_count();
            applied.push(errors == 0);
            if errors != 0 {
                diagnostics.push(diagnostic_for_source(
                    layer.source,
                    StrictDiagnostic::new(
                        layer
                            .path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from("<memory>")),
                        String::new(),
                        StrictDiagnosticKind::LayerRejected,
                        format!(
                            "{} layer rejected due to {errors} field diagnostics",
                            layer.source
                        ),
                    ),
                ));
                restrictions.push(Cow::Owned(layer.rejected_restrictions()));
                continue;
            }
            if let Some(mode) = layer
                .value
                .get("planning")
                .and_then(|planning| planning.get("planMode"))
            {
                if layer.source == ConfigLayerSource::Managed {
                    managed_plan_mode = mode
                        .as_str()
                        .filter(|mode| PlanMode::allowed_values().contains(mode));
                } else if layer.source > ConfigLayerSource::Managed && managed_plan_mode.is_some() {
                    let mut diagnostic = StrictDiagnostic::new(
                        layer
                            .path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from("<memory>")),
                        "planning.planMode".to_owned(),
                        StrictDiagnosticKind::InvalidValue,
                        format!(
                            "planning.planMode from the {} layer is ignored because the managed layer locks it",
                            layer.source
                        ),
                    );
                    diagnostic.code = PLANNING_MANAGED_LOCKED;
                    diagnostics.push(diagnostic);
                }
            }
            restrictions.push(Cow::Borrowed(layer));
            merge.merge_layer(
                &mut value,
                &layer.value,
                layer.source,
                self.mode,
                layer.default_tools_start_from_empty,
            );
        }
        let MergeState {
            mut origins,
            default_tools_start_from_empty,
        } = merge;

        let policy_layers: Vec<_> = restrictions.iter().map(Cow::as_ref).collect();
        let rejected: Vec<_> = restrictions
            .iter()
            .filter_map(|layer| match layer {
                Cow::Owned(layer) => Some(layer),
                Cow::Borrowed(_) => None,
            })
            .collect();
        let mut policy = ManagedPolicy::from_layers(&policy_layers);
        if !rejected.is_empty() {
            let accepted_allowlist = restrictions.iter().rev().find_map(|layer| match layer {
                Cow::Borrowed(layer) if layer.source.is_policy_source() => {
                    ManagedPolicy::from_value(&layer.value).allowed_mcp_servers
                }
                _ => None,
            });
            if let Some(allowlist) = accepted_allowlist {
                policy.allowed_mcp_servers = Some(allowlist);
            }
        }
        for layer in &rejected {
            policy.retain_rejected_mcp_limits(&layer.value);
        }
        policy.apply(&mut value, &mut origins, &policy_layers, &rejected);
        let policy_conflicts = policy.conflicts();
        resolve_disable_all_hooks(&mut value, &mut origins, &policy_layers);
        if let Some(mode) = managed_plan_mode {
            if !value["planning"].is_object() {
                value["planning"] = Value::Object(Map::new());
                clear_descendant_origins(&mut origins, "planning");
            }
            value["planning"]["planMode"] = Value::String(mode.to_owned());
            origins.insert("planning.planMode".to_owned(), ConfigLayerSource::Managed);
        }
        normalize_legacy_plan_mode(&mut value, &origins, &policy_layers, &mut diagnostics);
        let plans_directory =
            self.resolve_plans_directory(&value, &origins, &policy_layers, &mut diagnostics);

        Ok(MergedConfig {
            value,
            origins,
            plans_directory,
            default_tools_start_from_empty,
            fingerprints: ConfigFingerprints {
                layers: Arc::clone(&self.layers),
                applied,
                computed: OnceLock::new(),
            },
            diagnostics,
            policy,
            policy_conflicts,
        })
    }

    fn resolve_plans_directory(
        &self,
        value: &Value,
        origins: &BTreeMap<String, ConfigLayerSource>,
        layers: &[&ConfigLayer],
        diagnostics: &mut Vec<StrictDiagnostic>,
    ) -> Option<PathBuf> {
        let directory = value.get("planning")?.get("plansDirectory")?.as_str()?;
        let fallback_paths;
        let paths = if let Some(paths) = &self.planning_paths {
            paths
        } else {
            fallback_paths = PlanningPaths {
                cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                agent_dir: kiana_core::config::get_agent_dir(),
            };
            &fallback_paths
        };
        if let Some(path) = resolve_plans_directory(
            directory,
            &paths.cwd,
            &paths.agent_dir,
            value.get("permissions"),
        ) {
            return Some(path);
        }
        let key = "planning.plansDirectory";
        if !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.key_path == key)
        {
            let mut diagnostic = StrictDiagnostic::new(
                diagnostic_file_for_origin(origins.get(key), layers, "planning", "plansDirectory"),
                key.to_owned(),
                StrictDiagnosticKind::InvalidValue,
                format!("{key} must be inside a workspace root or the agent directory"),
            );
            diagnostic.code = PLANNING_DIRECTORY_OUTSIDE_WORKSPACE;
            diagnostics.push(diagnostic);
        }
        None
    }
}

fn resolve_disable_all_hooks(
    value: &mut Value,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    layers: &[&ConfigLayer],
) {
    const KEY: &str = "disableAllHooks";
    let explicit_values = || {
        layers
            .iter()
            .rev()
            .filter_map(|layer| Some((layer.source, layer.value.get(KEY)?.as_bool()?)))
    };
    // 任何策略层都可全禁，普通设置的开关按 User → Project → Local 覆盖。
    let selected = explicit_values()
        .find(|(source, disabled)| source.is_policy_source() && *disabled)
        .or_else(|| {
            explicit_values().find(|(source, _)| {
                matches!(
                    source,
                    ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
                )
            })
        })
        .or_else(|| explicit_values().find(|(source, _)| source.is_policy_source()));
    clear_descendant_origins(origins, KEY);
    if let Some((source, disabled)) = selected {
        value[KEY] = Value::Bool(disabled);
        origins.insert(KEY.to_owned(), source);
    } else if let Some(object) = value.as_object_mut() {
        object.shift_remove(KEY);
    }
}

fn diagnostic_file_for_origin(
    source: Option<&ConfigLayerSource>,
    layers: &[&ConfigLayer],
    parent: &str,
    key: &str,
) -> PathBuf {
    layers
        .iter()
        .rev()
        .find(|layer| {
            Some(&layer.source) == source
                && layer
                    .value
                    .get(parent)
                    .and_then(|value| value.get(key))
                    .is_some()
        })
        .and_then(|layer| layer.path.clone())
        .unwrap_or_else(|| PathBuf::from("<memory>"))
}

fn normalize_legacy_plan_mode(
    value: &mut Value,
    origins: &BTreeMap<String, ConfigLayerSource>,
    layers: &[&ConfigLayer],
    diagnostics: &mut Vec<StrictDiagnostic>,
) {
    let Some(mode) = value
        .get_mut("permissions")
        .and_then(|value| value.get_mut("mode"))
    else {
        return;
    };
    if mode
        .as_str()
        .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("plan"))
    {
        *mode = Value::String(
            kiana_permissions::PermissionMode::ReadOnly
                .as_str()
                .to_owned(),
        );
        let key = "permissions.mode";
        diagnostics.push(StrictDiagnostic::new(
            diagnostic_file_for_origin(origins.get(key), layers, "permissions", "mode"),
            key.to_owned(),
            StrictDiagnosticKind::DeprecatedKey,
            r#"warning: permissions.mode "plan" is deprecated; use planning.planMode"#.to_owned(),
        ));
    }
}

pub(crate) fn ordered_layers(layers: &[ConfigLayer]) -> Vec<&ConfigLayer> {
    let mut ordered: Vec<_> = layers.iter().collect();
    // 稳定排序使同来源的层保留追加顺序。
    ordered.sort_by_key(|layer| layer.source.precedence());
    ordered
}

/// 单层的指纹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerFingerprint {
    /// 来源。
    pub source: ConfigLayerSource,
    /// 参与指纹计算的可选标签。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// 文件（内存层为 `None`）。
    pub path: Option<PathBuf>,
    /// `sha256:<hex>`。
    pub fingerprint: String,
    /// 是否参与普通配置合并。
    pub applied: bool,
}

/// setter 发布配置时保留层输入，读取指纹时再做 canonical JSON 序列化和哈希。
#[derive(Debug, Clone)]
struct ConfigFingerprints {
    layers: Arc<Vec<ConfigLayer>>,
    applied: Vec<bool>,
    computed: OnceLock<(Vec<LayerFingerprint>, String)>,
}

impl ConfigFingerprints {
    fn get(&self) -> &(Vec<LayerFingerprint>, String) {
        self.computed.get_or_init(|| {
            let ordered = ordered_layers(&self.layers);
            let per_layer = ordered
                .iter()
                .zip(&self.applied)
                .map(|(layer, &applied)| LayerFingerprint {
                    source: layer.source,
                    label: layer.label.clone(),
                    path: layer.path.clone(),
                    fingerprint: layer.fingerprint(),
                    applied,
                })
                .collect();
            (per_layer, aggregate_fingerprint(&ordered))
        })
    }
}

impl PartialEq for ConfigFingerprints {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.layers, &other.layers) || self.get() == other.get()
    }
}

/// 合并后的有效配置。
#[derive(Debug, Clone, PartialEq)]
pub struct MergedConfig {
    value: Value,
    origins: BTreeMap<String, ConfigLayerSource>,
    plans_directory: Option<PathBuf>,
    default_tools_start_from_empty: bool,
    fingerprints: ConfigFingerprints,
    diagnostics: Vec<StrictDiagnostic>,
    policy: ManagedPolicy,
    policy_conflicts: Vec<ManagedPolicyConflict>,
}

impl MergedConfig {
    /// 从有效 JSON 对象构造宽松的类型化设置视图。
    pub fn to_settings(&self) -> Settings {
        serde_json::from_value(self.value.clone())
            .expect("the effective configuration is a JSON object with permissive settings fields")
    }

    /// 合并后的有效 JSON 对象。
    pub fn value(&self) -> &Value {
        &self.value
    }

    pub(super) fn plans_directory(&self) -> Option<&Path> {
        self.plans_directory.as_deref()
    }

    pub(super) fn default_tools_start_from_empty(&self) -> bool {
        self.default_tools_start_from_empty
    }

    /// 逐 key path 的胜出来源（叶子、数组下标与 `defaultTools` 的最后声明层）。
    pub fn origins(&self) -> &BTreeMap<String, ConfigLayerSource> {
        &self.origins
    }

    /// Look up a top-level environment default before explicit layers override it.
    pub fn env_default_value(&self, key: &str) -> Option<&Value> {
        self.fingerprints
            .layers
            .iter()
            .rev()
            .filter(|layer| layer.source == ConfigLayerSource::EnvDefault)
            .find_map(|layer| layer.value.get(key))
    }

    /// 某个 key path 的胜出来源。
    ///
    /// 查询路径遵循 `child_key_path` 的转义规则，键内的 `.` 和 `\` 分别写为
    /// `\.` 和 `\\`。
    /// 叶子/数组下标直接命中；容器 key（例如 `permissions`）返回其后代里优先级最高的
    /// 来源，便于 UI 回答“这个对象整体上是谁配的”。
    pub fn origin(&self, key_path: &str) -> Option<ConfigLayerSource> {
        if let Some(source) = self.origins.get(key_path) {
            return Some(*source);
        }
        let prefix = if key_path.is_empty() {
            String::new()
        } else {
            format!("{key_path}.")
        };
        self.origins
            .iter()
            .filter(|(candidate, _)| candidate.starts_with(&prefix))
            .map(|(_, source)| *source)
            .max()
    }

    /// 每层 canonical JSON 的 SHA256（按优先级从低到高）。
    pub fn layer_fingerprints(&self) -> &[LayerFingerprint] {
        &self.fingerprints.get().0
    }

    /// 整体指纹：`sha256:<hex>`，对键序不敏感，改任一有效值都会变。
    pub fn fingerprint(&self) -> &str {
        &self.fingerprints.get().1
    }

    /// 各层严格诊断与权限 deny 类型诊断（按优先级从低到高）。
    pub fn diagnostics(&self) -> &[StrictDiagnostic] {
        &self.diagnostics
    }

    pub(super) fn push_diagnostic(&mut self, diagnostic: StrictDiagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// 生效的 managed policy。
    pub fn policy(&self) -> &ManagedPolicy {
        &self.policy
    }

    /// managed allowlist 与各层 deny 规则同时命中的服务器。
    pub fn policy_conflicts(&self) -> &[ManagedPolicyConflict] {
        &self.policy_conflicts
    }
}

// ---------------------------------------------------------------------------
// 合并
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MergeState {
    origins: BTreeMap<String, ConfigLayerSource>,
    default_tools_start_from_empty: bool,
}

impl MergeState {
    fn merge_layer(
        &mut self,
        base: &mut Value,
        overlay: &Value,
        source: ConfigLayerSource,
        mode: MergeMode,
        overlay_starts_from_empty: bool,
    ) {
        let use_overlay_base =
            overlay_starts_from_empty && !base.get("defaultTools").is_some_and(Value::is_array);
        merge_value_into(base, overlay, "", source, self, mode);
        self.default_tools_start_from_empty |= use_overlay_base;
    }
}

/// Merge an object into the CLI layer while it is still being assembled.
pub(super) fn merge_cli_overlay(base: &mut Value, overlay: &Value) {
    merge_value_into(
        base,
        overlay,
        "",
        ConfigLayerSource::CliFlag,
        &mut MergeState::default(),
        MergeMode::CliOverlay,
    );
}

pub(super) fn merge_profile_overlay(
    base: &mut Value,
    overlay: &Value,
    base_starts_from_empty: &mut bool,
    overlay_starts_from_empty: bool,
) {
    let mut merge = MergeState {
        default_tools_start_from_empty: *base_starts_from_empty,
        ..MergeState::default()
    };
    merge.merge_layer(
        base,
        overlay,
        ConfigLayerSource::Profile,
        MergeMode::Layered,
        overlay_starts_from_empty,
    );
    *base_starts_from_empty = merge.default_tools_start_from_empty;
}

fn merge_value_into(
    base: &mut Value,
    overlay: &Value,
    path: &str,
    source: ConfigLayerSource,
    merge: &mut MergeState,
    mode: MergeMode,
) {
    let preserve_raw = matches!(mode, MergeMode::CliOverlay);
    let clone_value = if preserve_raw {
        Value::clone
    } else {
        clone_without_null_keys
    };
    let mut pending = vec![(base, overlay, path.to_string(), 0)];
    while let Some((base, overlay, path, depth)) = pending.pop() {
        let preserve_explicit_fields = is_planning_path(&path) || is_sandbox_path(&path);
        let known_fields = match path.as_str() {
            "http" => Some(HttpSettings::known_keys()),
            "credentials" => Some(CredentialsSettings::known_keys()),
            _ => None,
        };
        let preserve_null = preserve_explicit_fields
            || path
                .strip_prefix("http.")
                .is_some_and(|key| HttpSettings::known_keys().contains(&key))
            || path == "credentials.store";
        if overlay.is_null() && !preserve_null {
            if preserve_raw {
                *base = Value::Null;
            }
            continue;
        }
        if depth == 1 && path == "defaultTools" {
            merge_default_tools_into(base, overlay, source, merge);
            continue;
        }
        if !preserve_raw
            && depth == 1
            && let Some(record) = SettingsRecord::from_key(&path)
        {
            if let Some(entries) = record.normalize(overlay.clone()) {
                merge_settings_record_into(base, entries, &path, source, &mut merge.origins);
            }
            continue;
        }
        if preserve_explicit_fields || known_fields.is_some() {
            // 逐字段合并首个对象，保留显式 null，并按路径策略对首个数组去重。
            if overlay.is_object() && !base.is_object() {
                clear_descendant_origins(&mut merge.origins, &path);
                *base = Value::Object(Map::new());
            } else if overlay.is_array() && !base.is_array() && concat_layer_arrays(&path, mode) {
                clear_descendant_origins(&mut merge.origins, &path);
                *base = Value::Array(Vec::new());
            }
        }
        match (base, overlay) {
            (Value::Object(base_object), Value::Object(overlay_object)) => {
                // 先按高层键顺序追加新键，再借用子值放入遍历栈。
                for (key, value) in overlay_object {
                    if depth == 0 && key == "hookTrust" && source != ConfigLayerSource::User {
                        continue;
                    }
                    let is_metadata = depth == 0
                        && path.is_empty()
                        && matches!(key.as_str(), "$schema" | "settingsVersion");
                    let invalid_record =
                        depth == 0 && !value.is_object() && SettingsRecord::from_key(key).is_some();
                    if preserve_raw
                        || preserve_explicit_fields
                        || (depth == 0 && matches!(key.as_str(), "planning" | "sandbox"))
                        || known_fields.is_some_and(|fields| fields.contains(&key.as_str()))
                        || (!value.is_null() && !is_metadata && !invalid_record)
                    {
                        base_object.entry(key.clone()).or_insert(Value::Null);
                    }
                }
                pending.extend(base_object.iter_mut().filter_map(|(key, base_value)| {
                    if depth == 0 && key == "hookTrust" && source != ConfigLayerSource::User {
                        return None;
                    }
                    let overlay_value = overlay_object.get(key)?;
                    Some((
                        base_value,
                        overlay_value,
                        child_key_path(&path, key),
                        depth + 1,
                    ))
                }));
            }
            (Value::Array(base_items), Value::Array(overlay_items))
                if concat_layer_arrays(&path, mode) =>
            {
                let mut indices = HashMap::new();
                for (index, item) in base_items.iter().enumerate() {
                    indices.entry(canonical_json(item)).or_insert(index);
                }
                for overlay_item in overlay_items {
                    let item = clone_value(overlay_item);
                    let index = *indices.entry(canonical_json(&item)).or_insert_with(|| {
                        let index = base_items.len();
                        base_items.push(item);
                        index
                    });
                    // 去重时，高层重复声明同一个元素也会更新胜出来源。
                    record_tree_origins(
                        &mut merge.origins,
                        &index_key_path(&path, index),
                        &base_items[index],
                        source,
                    );
                }
            }
            (base, overlay) => {
                if preserve_null || !base.is_null() {
                    clear_descendant_origins(&mut merge.origins, &path);
                }
                *base = clone_value(overlay);
                record_tree_origins(&mut merge.origins, &path, base, source);
            }
        }
    }
}

fn is_planning_path(path: &str) -> bool {
    path == "planning" || path.starts_with("planning.")
}

fn is_sandbox_path(path: &str) -> bool {
    path == "sandbox" || path.starts_with("sandbox.")
}

fn merge_settings_record_into(
    base: &mut Value,
    entries: Map<String, Value>,
    path: &str,
    source: ConfigLayerSource,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
) {
    if !base.is_object() {
        *base = Value::Object(Map::new());
    }
    if let Value::Object(base) = base {
        for (key, entry) in entries {
            let path = child_key_path(path, &key);
            if base.contains_key(&key) {
                clear_descendant_origins(origins, &path);
            }
            record_tree_origins(origins, &path, &entry, source);
            origins.insert(path, source);
            base.insert(key, entry);
        }
    }
}

fn concat_layer_arrays(path: &str, mode: MergeMode) -> bool {
    array_merge_mode(path) == ArrayMergeMode::ConcatDedup
        && (matches!(mode, MergeMode::Layered | MergeMode::CliOverlay)
            || is_planning_path(path)
            || is_sandbox_path(path)
            || path.starts_with("permissions.")
            || path.starts_with("hooks.")
            || matches!(
                path,
                "allowedMcpServers"
                    | "allowed_mcp_servers"
                    | "deniedMcpServers"
                    | "denied_mcp_servers"
            ))
}

fn merge_default_tools_into(
    base: &mut Value,
    overlay: &Value,
    source: ConfigLayerSource,
    merge: &mut MergeState,
) {
    const PATH: &str = "defaultTools";
    let merged = merge_default_tools_raw(Some(base), Some(overlay))
        .expect("defaultTools overlay is present");
    // The raw helper appends the overlay unchanged when it inherits an earlier list.
    let inherited_len = merged
        .as_array()
        .zip(overlay.as_array())
        .map_or(0, |(merged, overlay)| merged.len() - overlay.len());
    let origins = &mut merge.origins;
    if inherited_len == 0 {
        // An explicit empty lower list and an absent lower list can produce the same raw
        // expression but start from different tool selections.
        merge.default_tools_start_from_empty = base.as_array().is_some_and(Vec::is_empty)
            && merged
                .as_array()
                .is_some_and(|items| items.iter().all(is_tool_modifier_value));
        clear_descendant_origins(origins, PATH);
        record_tree_origins(origins, PATH, &merged, source);
    } else if let Some(items) = merged.as_array() {
        for (index, item) in items.iter().enumerate().skip(inherited_len) {
            record_tree_origins(origins, &index_key_path(PATH, index), item, source);
        }
    }
    origins.insert(PATH.to_string(), source);
    *base = merged;
}

fn clone_without_null_keys(value: &Value) -> Value {
    let mut value = value.clone();
    if !value.is_object() && !value.is_array() {
        return value;
    }
    let mut pending = vec![&mut value];
    while let Some(node) = pending.pop() {
        match node {
            Value::Object(object) => {
                object.retain(|_, value| !value.is_null());
                pending.extend(object.values_mut());
            }
            Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
    value
}

fn record_tree_origins(
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    path: &str,
    value: &Value,
    source: ConfigLayerSource,
) {
    let mut pending = vec![(path.to_string(), value)];
    while let Some((path, value)) = pending.pop() {
        match value {
            Value::Object(object) => {
                pending.extend(
                    object
                        .iter()
                        .map(|(key, child)| (child_key_path(&path, key), child)),
                );
            }
            // An explicit empty fallback list clears inherited candidates.
            Value::Array(items) if items.is_empty() && path == "fallbackModels" => {
                origins.insert(path, source);
            }
            Value::Array(items) => {
                pending.extend(
                    items
                        .iter()
                        .enumerate()
                        .map(|(index, item)| (index_key_path(&path, index), item)),
                );
            }
            _ if !path.is_empty() => {
                origins.insert(path, source);
            }
            _ => {}
        }
    }
}

fn clear_descendant_origins(origins: &mut BTreeMap<String, ConfigLayerSource>, path: &str) {
    if path.is_empty() {
        origins.clear();
        return;
    }
    let prefix = format!("{path}.");
    origins.retain(|candidate, _| candidate != path && !candidate.starts_with(&prefix));
}

// ---------------------------------------------------------------------------
// 指纹
// ---------------------------------------------------------------------------

/// canonical JSON：递归按 key 排序后序列化（数组顺序保留）。
///
/// `serde_json` 开启了 `preserve_order`，直接 `to_string` 会保留输入键序；指纹必须
/// 对键序不敏感，所以这里重建对象。
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            let mut output = String::from("{");
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&kiana_json::js_string::js_quote(key));
                output.push(':');
                output.push_str(&canonical_json(&object[key]));
            }
            output.push('}');
            output
        }
        Value::Array(items) => {
            let mut output = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&canonical_json(item));
            }
            output.push(']');
            output
        }
        other => kiana_json::js_object::stringify(other),
    }
}

fn finish_fingerprint(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut output = String::with_capacity(7 + digest.len() * 2);
    output.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn layer_fingerprint(layer: &ConfigLayer) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical_json(&layer.value).as_bytes());
    if let Some(label) = &layer.label {
        hasher.update([0u8]);
        hash_label(&mut hasher, label, layer.default_tools_start_from_empty);
    }
    finish_fingerprint(hasher)
}

// Labeled layers append a tagged, NUL-delimited JSON string. A profile that carries an
// explicit empty tools base appends a tag to distinguish identical lists of modifiers.
fn hash_label(hasher: &mut Sha256, label: &str, default_tools_start_from_empty: bool) {
    hasher.update(b"label\0");
    hasher.update(kiana_json::js_object::stringify(&Value::String(label.to_string())).as_bytes());
    hasher.update([0u8]);
    if default_tools_start_from_empty {
        hasher.update(b"default-tools-start-from-empty\0");
    }
}

fn aggregate_fingerprint(layers: &[&ConfigLayer]) -> String {
    let mut hasher = Sha256::new();
    for layer in layers {
        hasher.update(layer.source.as_str().as_bytes());
        hasher.update([0u8]);
        hasher.update(canonical_json(&layer.value).as_bytes());
        hasher.update([0u8]);
        if let Some(label) = &layer.label {
            hash_label(&mut hasher, label, layer.default_tools_start_from_empty);
        }
    }
    finish_fingerprint(hasher)
}

// ---------------------------------------------------------------------------
// managed policy
// ---------------------------------------------------------------------------

/// managed policy 的一台 MCP 服务器规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRule {
    /// 按服务器名精确匹配。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// 按启动命令数组精确匹配（stdio server）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_command: Option<Vec<String>>,
    /// 按 URL 通配匹配（含 `*`，例如 `https://*.example.com/*`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
}

impl McpServerRule {
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            // 字符串简写按服务器名处理。
            Value::String(name) => Some(Self {
                server_name: Some(name.clone()),
                server_command: None,
                server_url: None,
            }),
            Value::Object(object) => {
                let server_name = object
                    .get("serverName")
                    .or_else(|| object.get("server_name"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let server_command = object
                    .get("serverCommand")
                    .or_else(|| object.get("server_command"))
                    .and_then(command_rule_value);
                let server_url = object
                    .get("serverUrl")
                    .or_else(|| object.get("server_url"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if server_name.is_none() && server_command.is_none() && server_url.is_none() {
                    return None;
                }
                Some(Self {
                    server_name,
                    server_command,
                    server_url,
                })
            }
            _ => None,
        }
    }

    /// 规则是否命中一台服务器。
    pub fn matches(
        &self,
        server_name: &str,
        server_command: Option<&[String]>,
        server_url: Option<&str>,
    ) -> bool {
        if let Some(name) = &self.server_name
            && name != server_name
        {
            return false;
        }
        if let Some(command) = &self.server_command {
            let Some(actual) = server_command else {
                return false;
            };
            if command.as_slice() != actual {
                return false;
            }
        }
        if let Some(pattern) = &self.server_url {
            let Some(actual) = server_url else {
                return false;
            };
            if !wildcard_match(pattern, actual) {
                return false;
            }
        }
        self.server_name.is_some() || self.server_command.is_some() || self.server_url.is_some()
    }

    /// 供冲突报告使用的可读标签。
    pub fn label(&self) -> String {
        if let Some(name) = &self.server_name {
            return name.clone();
        }
        if let Some(command) = &self.server_command {
            return command.join(" ");
        }
        self.server_url
            .clone()
            .unwrap_or_else(|| "<empty>".to_string())
    }
}

fn command_rule_value(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(text) => Some(text.split_whitespace().map(str::to_string).collect()),
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    }
}

/// MCP 服务器被策略判定后的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServerDecision {
    /// 策略明确允许。
    Allowed,
    /// 策略明确拒绝（deny 命中、空 allowlist、或 allow/deny 冲突）。
    Denied,
    /// 策略没有配置 allowlist；调用方沿用普通权限规则。
    Unspecified,
}

/// Why an MCP policy allowed or denied a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerDecisionReason {
    /// Label of the matching allow or deny rule.
    Rule(String),
    /// An explicitly configured allowlist contains no usable rules.
    EmptyAllowlist,
    /// A deny list or one of its entries could not be parsed.
    UnparsableDenyList,
    /// No rule in a required allowlist matched the server.
    NotInAllowlist,
}

impl McpServerDecisionReason {
    /// Stable label for the `blockedBy` field when policy denies a server.
    pub fn as_blocked_by(&self) -> &str {
        match self {
            Self::Rule(label) => label,
            Self::EmptyAllowlist => "allowedMcpServers (empty)",
            Self::UnparsableDenyList => "deniedMcpServers (unparsable)",
            Self::NotInAllowlist => "allowedMcpServers (no match)",
        }
    }
}

impl std::fmt::Display for McpServerDecisionReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_blocked_by())
    }
}

/// allow 与 deny 同时命中同一服务器时的冲突。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedPolicyConflict {
    /// 服务器名或规则标签。
    pub server: String,
    /// 固定说明。
    pub message: String,
}

/// 管理员策略。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManagedPolicy {
    /// `allowManagedPermissionRulesOnly`。
    pub allow_managed_permission_rules_only: bool,
    /// `allowManagedHooksOnly`。
    pub allow_managed_hooks_only: bool,
    /// `disableBypassPermissionsMode`。
    pub disable_bypass_permissions_mode: bool,
    /// `allowedMcpServers`；`None` 表示策略未配置 allowlist。
    pub allowed_mcp_servers: Option<Vec<McpServerRule>>,
    /// `deniedMcpServers`。`from_layers` 先收集管理员层；`apply` 再把有效配置里
    /// 所有层（含用户/项目）的 deny 条目并进来，所以 resolve 之后的策略判定满足
    /// “deny 永远合并”。
    pub denied_mcp_servers: Vec<McpServerRule>,
    /// deny 配置存在却无法解析（不是数组，或数组里有坏条目）时为 `true`：无法证明
    /// 某台服务器被允许，按“全部拒绝”fail-closed，而不是把限制当成没写。
    pub deny_all_mcp_servers: bool,
    /// Each rejected allowlist can only further restrict the ordinary policy decision.
    rejected_mcp_allowlists: Vec<Vec<McpServerRule>>,
}

impl ManagedPolicy {
    /// 从管理员层收集策略。层顺序应为低 → 高。
    pub fn from_layers(layers: &[&ConfigLayer]) -> Self {
        let mut policy = Self::default();
        for layer in layers
            .iter()
            .copied()
            .filter(|layer| layer.source.is_policy_source())
        {
            let next = Self::from_value(&layer.value);
            policy.allow_managed_permission_rules_only |= next.allow_managed_permission_rules_only;
            policy.allow_managed_hooks_only |= next.allow_managed_hooks_only;
            policy.disable_bypass_permissions_mode |= next.disable_bypass_permissions_mode;
            policy.deny_all_mcp_servers |= next.deny_all_mcp_servers;
            if next.allowed_mcp_servers.is_some() {
                policy.allowed_mcp_servers = next.allowed_mcp_servers;
            }
            for rule in next.denied_mcp_servers {
                push_unique(&mut policy.denied_mcp_servers, rule);
            }
        }
        policy
    }

    /// 从一层 JSON 解析策略值。MCP 名单解析失败时保留拒绝限制。
    pub fn from_value(value: &Value) -> Self {
        let Some(object) = value.as_object() else {
            return Self::default();
        };
        let bool_key = |names: &[&str]| policy_field(object, names).is_some_and(is_true_or_disable);
        let mut policy = Self {
            allow_managed_permission_rules_only: bool_key(&[
                "allowManagedPermissionRulesOnly",
                "allow_managed_permission_rules_only",
            ]),
            allow_managed_hooks_only: bool_key(&[
                "allowManagedHooksOnly",
                "allow_managed_hooks_only",
            ]),
            disable_bypass_permissions_mode: bool_key(&[
                "disableBypassPermissionsMode",
                "disable_bypass_permissions_mode",
            ]),
            allowed_mcp_servers: match mcp_rules_key(
                object,
                &["allowedMcpServers", "allowed_mcp_servers"],
            ) {
                None => None,
                // 值是数组以外的东西：作者显然想限制，但无法解析出任何规则，
                // 按空 allowlist（全部拒绝）处理。
                Some(rules) if rules.shape_invalid => Some(Vec::new()),
                Some(rules) => Some(rules.rules),
            },
            ..Self::default()
        };
        policy.collect_mcp_denies(value);
        policy
    }

    fn retain_rejected_mcp_limits(&mut self, value: &Value) {
        if let Some(allowed) = Self::from_value(value).allowed_mcp_servers {
            self.rejected_mcp_allowlists.push(allowed);
        }
        self.collect_mcp_denies(value);
    }

    // Read each spelling and nesting before merge can hide a malformed deny list.
    fn collect_mcp_denies(&mut self, value: &Value) {
        for fields in [Some(value), value.get("permissions")]
            .into_iter()
            .flatten()
        {
            let Some(fields) = fields.as_object() else {
                continue;
            };
            for key in ["deniedMcpServers", "denied_mcp_servers"] {
                if let Some(value) = fields.get(key).filter(|value| !value.is_null()) {
                    let denied = mcp_rules_value(value);
                    self.deny_all_mcp_servers |= denied.shape_invalid || denied.invalid_entries;
                    for rule in denied.rules {
                        push_unique(&mut self.denied_mcp_servers, rule);
                    }
                }
            }
        }
    }

    /// 策略是否启用了任意一项“只读 managed”限制。
    pub fn restricts_sources(&self) -> bool {
        self.allow_managed_permission_rules_only || self.allow_managed_hooks_only
    }

    /// 判定一台 MCP 服务器。
    ///
    /// 顺序：deny → allowlist。空 allowlist 表示“全部拒绝”（与 Claude Code 一致），
    /// allow 与 deny 冲突时 deny 胜。
    pub fn mcp_server_decision(
        &self,
        server_name: &str,
        server_command: Option<&[String]>,
        server_url: Option<&str>,
    ) -> McpServerDecision {
        self.mcp_server_decision_with_reason(server_name, server_command, server_url)
            .0
    }

    /// Evaluate the same policy and return the rule or restriction behind its decision.
    pub fn mcp_server_decision_with_reason(
        &self,
        server_name: &str,
        server_command: Option<&[String]>,
        server_url: Option<&str>,
    ) -> (McpServerDecision, Option<McpServerDecisionReason>) {
        use McpServerDecisionReason::{EmptyAllowlist, NotInAllowlist, Rule, UnparsableDenyList};

        let matches = |rule: &&McpServerRule| rule.matches(server_name, server_command, server_url);
        if self.deny_all_mcp_servers {
            return (McpServerDecision::Denied, Some(UnparsableDenyList));
        }
        if let Some(rule) = self.denied_mcp_servers.iter().find(matches) {
            return (McpServerDecision::Denied, Some(Rule(rule.label())));
        }
        let allowlists = self
            .allowed_mcp_servers
            .iter()
            .chain(&self.rejected_mcp_allowlists);
        if allowlists.clone().any(Vec::is_empty) {
            return (McpServerDecision::Denied, Some(EmptyAllowlist));
        }
        let mut allowed_by = None;
        for rules in allowlists {
            let Some(rule) = rules.iter().find(matches) else {
                return (McpServerDecision::Denied, Some(NotInAllowlist));
            };
            allowed_by.get_or_insert(rule);
        }
        match (&self.allowed_mcp_servers, allowed_by) {
            (Some(_), Some(rule)) => (McpServerDecision::Allowed, Some(Rule(rule.label()))),
            _ => (McpServerDecision::Unspecified, None),
        }
    }

    /// 找出 allow 与 deny 同时命中的规则（用于冲突拒绝与诊断）。
    pub fn conflicts(&self) -> Vec<ManagedPolicyConflict> {
        let mut conflicts = Vec::new();
        for allowed in self
            .allowed_mcp_servers
            .iter()
            .chain(&self.rejected_mcp_allowlists)
        {
            for allow in allowed {
                if self
                    .denied_mcp_servers
                    .iter()
                    .any(|deny| rules_overlap(allow, deny))
                {
                    push_unique(&mut conflicts, ManagedPolicyConflict {
                        server: allow.label(),
                        message: "server is present in both allowedMcpServers and deniedMcpServers; deniedMcpServers wins".to_string(),
                    });
                }
            }
        }
        conflicts
    }

    /// 把策略应用到合并后的有效配置。
    ///
    /// 会就地更新 `denied_mcp_servers`：决策用的 deny 集合包含**所有层**的条目，
    /// 而不只是管理员层。`policy_conflicts()` 在调用本方法之后计算。
    fn apply(
        &mut self,
        value: &mut Value,
        origins: &mut BTreeMap<String, ConfigLayerSource>,
        layers: &[&ConfigLayer],
        rejected: &[&ConfigLayer],
    ) {
        let Some(object) = value.as_object_mut() else {
            return;
        };
        let canonical_source = layers
            .iter()
            .rev()
            .find(|layer| layer.source.is_policy_source())
            .map(|layer| layer.source);

        if self.disable_bypass_permissions_mode {
            let permissions = object
                .entry("permissions".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !permissions.is_object() {
                *permissions = Value::Object(Map::new());
            }
            if let Some(permissions) = permissions.as_object_mut() {
                permissions.insert(
                    "disableBypassPermissionsMode".to_string(),
                    Value::Bool(true),
                );
                if let Some(source) = canonical_source {
                    origins.insert(
                        "permissions.disableBypassPermissionsMode".to_string(),
                        source,
                    );
                }
                enforce_non_bypass_mode(permissions, origins, layers);
            }
        }

        self.restrict_permission_rules(object, origins, layers, rejected);

        if self.allow_managed_hooks_only {
            let managed_hooks = merge_policy_subtree(layers, "hooks");
            match managed_hooks {
                Some(hooks) => {
                    object.insert("hooks".to_string(), hooks.clone());
                    clear_descendant_origins(origins, "hooks");
                    if let Some(source) = canonical_source {
                        record_tree_origins(origins, "hooks", &hooks, source);
                    }
                }
                None => {
                    object.remove("hooks");
                    clear_descendant_origins(origins, "hooks");
                }
            }
        }

        // denied 永远合并：把 camel/snake 两种拼写从**所有层**收集到 snake_case 的
        // 规范键。随后让策略决策使用合并后的 deny 集合，这样用户/项目层写下的 deny
        // 也能否决管理员 allowlist，而不是只有管理员自己的 deny 生效。
        let mut denied = Vec::new();
        for key in ["deniedMcpServers", "denied_mcp_servers"] {
            if let Some(value) = object.get(key)
                && !value.is_null()
            {
                match value.as_array() {
                    Some(items) => {
                        for item in items {
                            push_unique(&mut denied, item.clone());
                        }
                    }
                    // 键存在但不是数组：语义不可知，fail-closed。
                    None => self.deny_all_mcp_servers = true,
                }
            }
            object.remove(key);
        }
        // 兼容写法：policy 键也可以放在 `permissions` 对象里（不删除原键，只并进
        // 规范键，避免破坏调用方对 permissions 子树的其它读取）。
        if let Some(permissions) = object.get("permissions").and_then(Value::as_object) {
            for key in ["deniedMcpServers", "denied_mcp_servers"] {
                if let Some(value) = permissions.get(key)
                    && !value.is_null()
                {
                    match value.as_array() {
                        Some(items) => {
                            for item in items {
                                push_unique(&mut denied, item.clone());
                            }
                        }
                        None => self.deny_all_mcp_servers = true,
                    }
                }
            }
        }
        for item in &denied {
            match McpServerRule::from_value(item) {
                Some(rule) => push_unique(&mut self.denied_mcp_servers, rule),
                // 某层写了无法理解的 deny 条目：不能当它不存在。
                None => self.deny_all_mcp_servers = true,
            }
        }
        clear_descendant_origins(origins, "deniedMcpServers");
        clear_descendant_origins(origins, "denied_mcp_servers");
        if !denied.is_empty() {
            let denied_value = Value::Array(denied);
            if let Some(source) = canonical_source {
                record_tree_origins(origins, "denied_mcp_servers", &denied_value, source);
            }
            object.insert("denied_mcp_servers".to_string(), denied_value);
        }

        // allowlist 只采信管理员层；deny 用上面合并后的**全层**集合过滤，保证
        // 有效 allowlist 与 `mcp_server_decision` 的 deny-first 结果一致。
        if self.allowed_mcp_servers.is_some() {
            let managed_allowed =
                merge_policy_mcp_list(layers, &["allowedMcpServers", "allowed_mcp_servers"]);
            // 冲突拒绝：allow 与 deny 同时命中的条目从有效 allowlist 中移除。
            let mut filtered =
                filter_conflicting_allowed(&managed_allowed, &self.denied_mcp_servers);
            if !self.rejected_mcp_allowlists.is_empty()
                && let Some(items) = filtered.as_array_mut()
            {
                // The flat JSON list can represent identical rules across restrictions.
                // The policy decision also handles intersections between different matchers.
                items.retain(|item| {
                    !self.deny_all_mcp_servers
                        && McpServerRule::from_value(item).is_some_and(|rule| {
                            self.allowed_mcp_servers
                                .as_ref()
                                .is_some_and(|allowed| allowed.contains(&rule))
                                && self
                                    .rejected_mcp_allowlists
                                    .iter()
                                    .all(|allowed| allowed.contains(&rule))
                        })
                });
            }
            object.insert("allowed_mcp_servers".to_string(), filtered.clone());
            object.remove("allowedMcpServers");
            clear_descendant_origins(origins, "allowed_mcp_servers");
            clear_descendant_origins(origins, "allowedMcpServers");
            if let Some(source) = canonical_source {
                record_tree_origins(origins, "allowed_mcp_servers", &filtered, source);
            }
        }

        // policy 布尔标志也不能被 project 层写回 false：生效值里的规范键强制为 true，
        // 存在 snake_case 别名时同步，避免两种拼写互相矛盾。
        for (canonical, snake, enabled) in [
            (
                "allowManagedPermissionRulesOnly",
                "allow_managed_permission_rules_only",
                self.allow_managed_permission_rules_only,
            ),
            (
                "allowManagedHooksOnly",
                "allow_managed_hooks_only",
                self.allow_managed_hooks_only,
            ),
        ] {
            if !enabled {
                continue;
            }
            object.insert(canonical.to_string(), Value::Bool(true));
            if object.contains_key(snake) {
                object.insert(snake.to_string(), Value::Bool(true));
            }
            if let Some(source) = canonical_source {
                origins.insert(canonical.to_string(), source);
                if object.contains_key(snake) {
                    origins.insert(snake.to_string(), source);
                }
            }
        }
    }

    fn restrict_permission_rules(
        &self,
        object: &mut Map<String, Value>,
        origins: &mut BTreeMap<String, ConfigLayerSource>,
        layers: &[&ConfigLayer],
        rejected: &[&ConfigLayer],
    ) {
        // 从原始层收集 deny，避免非数组覆盖较低层的有效规则。
        let (deny, deny_origins) =
            merge_permission_array(layers.iter().copied(), PERMISSION_DENY_PATH, |_, _| true);
        let rejected_ask = rejected.iter().any(|layer| {
            nested_value(&layer.value, PERMISSION_ASK_PATH)
                .and_then(Value::as_array)
                .is_some_and(|rules| !rules.is_empty())
        });
        if deny.is_none() && !self.allow_managed_permission_rules_only && !rejected_ask {
            if let Some(permissions) = object.get_mut("permissions").and_then(Value::as_object_mut)
                && permissions.remove("deny").is_some()
            {
                clear_descendant_origins(origins, PERMISSION_DENY_PATH);
            }
            return;
        }

        let permissions = object
            .entry("permissions".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !permissions.is_object() {
            *permissions = Value::Object(Map::new());
            clear_descendant_origins(origins, "permissions");
        }
        let Some(permissions) = permissions.as_object_mut() else {
            return;
        };
        clear_descendant_origins(origins, PERMISSION_DENY_PATH);
        if let Some(deny) = deny {
            permissions.insert("deny".to_string(), deny);
        } else if self.allow_managed_permission_rules_only {
            permissions.insert("deny".to_string(), Value::Array(Vec::new()));
        } else {
            permissions.remove("deny");
        }
        origins.extend(deny_origins);

        let managed = || {
            layers
                .iter()
                .copied()
                .filter(|layer| layer.source.is_policy_source())
        };
        if self.allow_managed_permission_rules_only || rejected_ask {
            let (ask, ask_origins) = if self.allow_managed_permission_rules_only {
                merge_permission_array(managed(), PERMISSION_ASK_PATH, |_, _| true)
            } else {
                merge_permission_array(layers.iter().copied(), PERMISSION_ASK_PATH, |_, _| true)
            };
            clear_descendant_origins(origins, PERMISSION_ASK_PATH);
            if let Some(ask) = ask {
                permissions.insert("ask".to_string(), ask);
                origins.extend(ask_origins);
            } else {
                permissions.remove("ask");
            }
        }

        // The permission engine's legacy off mode skips all rules. Keep the engine active
        // if a rejected policy contributed deny/ask rules.
        if permissions
            .get("mode")
            .and_then(Value::as_str)
            .or_else(|| permissions.get("defaultMode").and_then(Value::as_str))
            .is_some_and(|mode| {
                matches!(
                    mode.trim().to_ascii_lowercase().as_str(),
                    "off" | "disabled" | "none" | "false" | "0"
                )
            })
            && let Some(source) = rejected.iter().rev().find_map(|layer| {
                [PERMISSION_DENY_PATH, PERMISSION_ASK_PATH]
                    .iter()
                    .any(|path| {
                        nested_value(&layer.value, path)
                            .and_then(Value::as_array)
                            .is_some_and(|rules| !rules.is_empty())
                    })
                    .then_some(layer.source)
            })
        {
            permissions.insert("mode".to_string(), Value::String("default".to_string()));
            origins.insert("permissions.mode".to_string(), source);
        }

        if !self.allow_managed_permission_rules_only {
            return;
        }

        let (allow, allow_origins) =
            merge_permission_array(managed(), "permissions.allow", |_, _| true);
        clear_descendant_origins(origins, "permissions.allow");
        if let Some(allow) = allow {
            permissions.insert("allow".to_string(), allow);
            origins.extend(allow_origins);
        } else {
            permissions.remove("allow");
        }

        // rules：先收集管理员层的全部规则，再收集其它层的 deny 规则。
        let other_layers = layers
            .iter()
            .copied()
            .filter(|layer| !layer.source.is_policy_source());
        let (rules, rule_origins) = merge_permission_array(
            managed().chain(other_layers),
            "permissions.rules",
            |layer, rule| {
                layer.source.is_policy_source()
                    || rule
                        .get("decision")
                        .and_then(Value::as_str)
                        .is_some_and(|decision| decision.trim().eq_ignore_ascii_case("deny"))
            },
        );
        permissions.insert(
            "rules".to_string(),
            rules.unwrap_or_else(|| Value::Array(Vec::new())),
        );
        clear_descendant_origins(origins, "permissions.rules");
        origins.extend(rule_origins);
    }
}

const PERMISSION_DENY_PATH: &str = "permissions.deny";
const PERMISSION_ASK_PATH: &str = "permissions.ask";

fn add_rejected_command_prefixes(rules: &mut Vec<Value>) {
    // Keep the original rule. Also feed simple Bash(command:*) rules to Kiana's
    // command matcher so a retained restriction is enforced on the bash tool.
    let prefixes: Vec<_> = rules
        .iter()
        .filter_map(|rule| rule.as_str()?.strip_prefix("Bash(")?.strip_suffix(":*)"))
        .filter(|prefix| {
            !prefix.is_empty()
                && prefix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b" /_-.".contains(&byte))
                && !prefix.trim().is_empty()
        })
        .map(|prefix| Value::String(format!("command:{}", prefix.trim())))
        .collect();
    for rule in prefixes {
        push_unique(rules, rule);
    }
}

fn has_invalid_permission_deny(layer: &ConfigLayer) -> bool {
    nested_value(&layer.value, PERMISSION_DENY_PATH)
        .is_some_and(|value| !value.is_null() && !value.is_array())
        && !layer.diagnostics.iter().any(|diagnostic| {
            diagnostic.key_path == PERMISSION_DENY_PATH
                && diagnostic.kind == StrictDiagnosticKind::InvalidType
        })
}

fn invalid_permission_deny(layer: &ConfigLayer) -> Option<StrictDiagnostic> {
    if !has_invalid_permission_deny(layer) {
        return None;
    }
    let value = nested_value(&layer.value, PERMISSION_DENY_PATH)?;
    let diagnostic = StrictDiagnostic::new(
        layer
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("<memory>")),
        PERMISSION_DENY_PATH.to_string(),
        StrictDiagnosticKind::InvalidType,
        format!("expected array, but received {}", describe_value(value)),
    );
    Some(diagnostic_for_source(layer.source, diagnostic))
}

fn merge_permission_array<'a>(
    layers: impl Iterator<Item = &'a ConfigLayer>,
    path: &str,
    keep: impl Fn(&ConfigLayer, &Value) -> bool,
) -> (Option<Value>, BTreeMap<String, ConfigLayerSource>) {
    let mut items = Vec::new();
    let mut indices = HashMap::new();
    let mut declared = false;
    for layer in layers {
        let Some(array) = nested_value(&layer.value, path).and_then(Value::as_array) else {
            continue;
        };
        declared = true;
        for item in array.iter().filter(|item| keep(layer, item)) {
            let item = clone_without_null_keys(item);
            let index = *indices.entry(canonical_json(&item)).or_insert_with(|| {
                let index = items.len();
                items.push((item, layer.source));
                index
            });
            let (_, source) = &mut items[index];
            *source = (*source).max(layer.source);
        }
    }
    let mut origins = BTreeMap::new();
    let items = items
        .into_iter()
        .enumerate()
        .map(|(index, (item, source))| {
            record_tree_origins(&mut origins, &index_key_path(path, index), &item, source);
            item
        })
        .collect();
    (declared.then_some(Value::Array(items)), origins)
}

/// 合并管理员层里的某个子树（不存在时返回 `None`）。
fn merge_policy_subtree(layers: &[&ConfigLayer], key: &str) -> Option<Value> {
    let mut value = Value::Null;
    let mut any = false;
    for layer in layers
        .iter()
        .copied()
        .filter(|layer| layer.source.is_policy_source())
    {
        if let Some(field) = nested_value(&layer.value, key).filter(|value| !value.is_null()) {
            any = true;
            merge_value_into(
                &mut value,
                field,
                key,
                layer.source,
                &mut MergeState::default(),
                MergeMode::Layered,
            );
        }
    }
    any.then_some(value)
}

/// 按 dotted path 取嵌套值（只用于本模块的固定 key，不做转义）。
fn nested_value<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |current, key| current.get(key))
}

/// 合并管理员层的 MCP allowlist；接受 camelCase 与 snake_case 两种键。
fn merge_policy_mcp_list(layers: &[&ConfigLayer], keys: &[&str]) -> Value {
    let mut items = Vec::new();
    for layer in layers
        .iter()
        .copied()
        .filter(|layer| layer.source.is_policy_source())
    {
        // 与 `ManagedPolicy::from_value` 一致：顶层键优先，其次接受放在
        // `permissions` 对象里的兼容写法。
        let Some(list) = layer
            .value
            .as_object()
            .and_then(|object| policy_field(object, keys))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in list {
            push_unique(&mut items, clone_without_null_keys(item));
        }
    }
    Value::Array(items)
}

fn push_unique<T: PartialEq>(items: &mut Vec<T>, item: T) {
    if !items.contains(&item) {
        items.push(item);
    }
}

fn is_true_or_disable(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::String(text) => {
            text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("disable")
        }
        _ => false,
    }
}

/// 解析出来的 MCP 规则列表，附带失败信息（供调用方决定 fail-closed 的方式）。
#[derive(Debug, Default)]
struct McpRules {
    rules: Vec<McpServerRule>,
    /// 值存在但不是数组：作者意图无法解析。
    shape_invalid: bool,
    /// 数组里有无法解析的条目。
    invalid_entries: bool,
}

fn mcp_rules_key(object: &Map<String, Value>, names: &[&str]) -> Option<McpRules> {
    policy_field(object, names).map(mcp_rules_value)
}

fn mcp_rules_value(value: &Value) -> McpRules {
    let Some(items) = value.as_array() else {
        return McpRules {
            shape_invalid: true,
            ..McpRules::default()
        };
    };
    let mut rules = McpRules::default();
    for item in items {
        match McpServerRule::from_value(&clone_without_null_keys(item)) {
            Some(rule) => rules.rules.push(rule),
            None => rules.invalid_entries = true,
        }
    }
    rules
}

fn permissions_mode(permissions: &Map<String, Value>) -> Option<&str> {
    permissions
        .get("mode")
        .and_then(Value::as_str)
        .or_else(|| permissions.get("defaultMode").and_then(Value::as_str))
}

fn enforce_non_bypass_mode(
    permissions: &mut Map<String, Value>,
    origins: &mut BTreeMap<String, ConfigLayerSource>,
    layers: &[&ConfigLayer],
) {
    if !permissions_mode(permissions).is_some_and(|mode| {
        PermissionMode::parse(mode).is_some_and(PermissionMode::is_bypass)
            || matches!(
                mode.trim().to_ascii_lowercase().as_str(),
                "off" | "disabled" | "none" | "false" | "0"
            )
    }) {
        return;
    }

    let policy_layers = || {
        layers
            .iter()
            .rev()
            .filter(|layer| layer.source.is_policy_source())
    };
    let managed_mode = policy_layers().find_map(|layer| {
        let mode = permissions_mode(layer.value.get("permissions")?.as_object()?)?;
        let parsed = PermissionMode::parse(mode)?;
        (!parsed.is_bypass()).then_some((mode, layer.source))
    });
    let fallback = || {
        policy_layers().find_map(|layer| {
            let fields = layer.value.as_object()?;
            policy_field(
                fields,
                &[
                    "disableBypassPermissionsMode",
                    "disable_bypass_permissions_mode",
                ],
            )
            .is_some_and(is_true_or_disable)
            .then_some((PermissionMode::Default.as_str(), layer.source))
        })
    };
    if let Some((mode, source)) = managed_mode.or_else(fallback) {
        permissions.insert("mode".to_string(), Value::String(mode.to_string()));
        clear_descendant_origins(origins, "permissions.mode");
        origins.insert("permissions.mode".to_string(), source);
    }
}

fn policy_field<'a>(object: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    let get = |fields: &'a Map<String, Value>| {
        names
            .iter()
            .filter_map(|name| fields.get(*name))
            .find(|value| !value.is_null())
    };
    get(object).or_else(|| {
        object
            .get("permissions")
            .and_then(Value::as_object)
            .and_then(get)
    })
}

fn rules_overlap(allowed: &McpServerRule, denied: &McpServerRule) -> bool {
    // 冲突只在两侧约束同一维度时可判定；不同维度（name vs command）无法证明是
    // 同一台服务器，不记为冲突。实际判定仍由 deny 规则逐条匹配完成。
    if let (Some(left), Some(right)) = (&allowed.server_name, &denied.server_name) {
        return left == right;
    }
    if let (Some(left), Some(right)) = (&allowed.server_command, &denied.server_command) {
        return left == right;
    }
    if let (Some(left), Some(right)) = (&allowed.server_url, &denied.server_url) {
        return wildcard_match(left, right) || wildcard_match(right, left);
    }
    false
}

/// 从 allowlist 里移除与 deny 冲突的条目。
fn filter_conflicting_allowed(allowed: &Value, denied: &[McpServerRule]) -> Value {
    let Value::Array(items) = allowed else {
        return allowed.clone();
    };
    Value::Array(
        items
            .iter()
            .filter(|item| {
                let Some(rule) = McpServerRule::from_value(item) else {
                    return true;
                };
                !denied.iter().any(|deny| rules_overlap(&rule, deny))
            })
            .cloned()
            .collect(),
    )
}

/// 线性时间的 `*` 通配匹配（`*` 匹配任意字符序列，含空串）。
///
/// 不用正则，避免多通配符模式的灾难性回溯。
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_text = t;
            p += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            star_text += 1;
            t = star_text;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn layer(source: ConfigLayerSource, value: Value) -> ConfigLayer {
        ConfigLayer::new(source, value)
    }

    #[test]
    fn cli_overlay_preserves_metadata_and_nulls_until_resolution() {
        let mut cli = json!({});
        merge_cli_overlay(
            &mut cli,
            &json!({
                "$schema": "settings.schema.json",
                "settingsVersion": 1,
                "profiles": {"ci": {"theme": "dark"}},
                "theme": "dark",
                "compaction": {"enabled": false},
                "permissions": {"rules": [{"tool": "read", "reason": null}]},
            }),
        );
        merge_cli_overlay(
            &mut cli,
            &json!({
                "profiles": {"ci": {"theme": null, "defaultModel": "model-b"}},
                "theme": null,
                "compaction": {"enabled": null, "reserveTokens": null},
                "permissions": {"rules": [{"tool": "read", "reason": null}]},
            }),
        );
        assert_eq!(
            cli,
            json!({
                "$schema": "settings.schema.json",
                "settingsVersion": 1,
                "profiles": {"ci": {"theme": null, "defaultModel": "model-b"}},
                "theme": null,
                "compaction": {"enabled": null, "reserveTokens": null},
                "permissions": {"rules": [{"tool": "read", "reason": null}]},
            })
        );

        let resolved = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"theme": "light", "compaction": {"enabled": true}}),
            ))
            .with_layer(layer(ConfigLayerSource::CliFlag, cli))
            .resolve()
            .unwrap();
        assert_eq!(resolved.value()["theme"], "light");
        assert_eq!(resolved.origin("theme"), Some(ConfigLayerSource::User));
        assert_eq!(resolved.value()["compaction"], json!({"enabled": true}));
        assert_eq!(
            resolved.value()["permissions"]["rules"],
            json!([{"tool": "read"}])
        );
        assert_eq!(
            resolved.value()["profiles"],
            json!({"ci": {"theme": null, "defaultModel": "model-b"}})
        );
        for key in ["$schema", "settingsVersion"] {
            assert!(resolved.value().get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn higher_layer_wins_across_all_sources() {
        let mut layers = ConfigLayers::new();
        for source in ConfigLayerSource::ALL {
            layers.push(layer(
                source,
                json!({"theme": source.as_str(), "nested": {"value": source.as_str()}}),
            ));
        }
        let merged = layers.resolve().unwrap();
        assert_eq!(merged.value()["theme"], json!("session"));
        assert_eq!(merged.value()["nested"]["value"], json!("session"));
        assert_eq!(merged.origin("theme"), Some(ConfigLayerSource::Session));
        assert_eq!(
            merged.origin("nested.value"),
            Some(ConfigLayerSource::Session)
        );
        assert_eq!(merged.origin("nested"), Some(ConfigLayerSource::Session));
    }

    #[test]
    fn objects_merge_recursively_and_scalars_override() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"permissions": {"mode": "default", "allow": ["read"]}, "theme": "dark"}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"permissions": {"mode": "read-only"}}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(merged.value()["permissions"]["mode"], json!("read-only"));
        assert_eq!(merged.value()["permissions"]["allow"], json!(["read"]));
        assert_eq!(merged.value()["theme"], json!("dark"));
        assert_eq!(
            merged.origin("permissions.mode"),
            Some(ConfigLayerSource::Project)
        );
        assert_eq!(
            merged.origin("permissions.allow"),
            Some(ConfigLayerSource::User)
        );
        assert_eq!(merged.origin("theme"), Some(ConfigLayerSource::User));
    }

    #[test]
    fn arrays_use_the_key_table() {
        assert_eq!(
            array_merge_mode("permissions.deny"),
            ArrayMergeMode::ConcatDedup
        );
        assert_eq!(
            array_merge_mode("permissions.rules"),
            ArrayMergeMode::ConcatDedup
        );
        assert_eq!(array_merge_mode("npmCommand"), ArrayMergeMode::Replace);
        assert_eq!(
            array_merge_mode("hooks.PreToolUse"),
            ArrayMergeMode::ConcatDedup
        );
        // 嵌套 `permissions` 里的 MCP 键也必须跨层累加，否则项目层会把 managed
        // deny 整体覆盖掉。
        for key in [
            "permissions.allowedMcpServers",
            "permissions.allowed_mcp_servers",
            "permissions.deniedMcpServers",
            "permissions.denied_mcp_servers",
        ] {
            assert_eq!(array_merge_mode(key), ArrayMergeMode::ConcatDedup, "{key}");
        }
        assert_eq!(array_merge_mode("extensions"), ArrayMergeMode::ConcatDedup);
        assert_eq!(
            array_merge_mode("modelThinkingLevels"),
            ArrayMergeMode::Replace
        );
    }

    #[test]
    fn hooks_deduplicate_js_equivalent_timeouts() {
        let user_group = json!({"hooks": [{"command": "check", "timeout": 600}]});
        let local_group = json!({"hooks": [{"command": "check", "timeout": 600.0}]});
        let merged = ConfigLayers::for_settings_manager(
            PathBuf::from("/workspace"),
            PathBuf::from("/agent"),
        )
        .with_layer(layer(
            ConfigLayerSource::User,
            json!({"hooks": {"PreToolUse": [user_group.clone()]}}),
        ))
        .with_layer(layer(
            ConfigLayerSource::Local,
            json!({"hooks": {"PreToolUse": [local_group]}}),
        ))
        .resolve()
        .unwrap();

        assert_eq!(merged.value()["hooks"]["PreToolUse"], json!([user_group]));
        assert_eq!(
            merged.origin("hooks.PreToolUse.0.hooks.0.timeout"),
            Some(ConfigLayerSource::Local)
        );
    }

    #[test]
    fn concat_arrays_deduplicate_and_keep_order() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"permissions": {"deny": ["a", "b"], "addDirs": ["/one"]}}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"permissions": {"deny": ["b", "c"], "addDirs": ["/two"]}}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.value()["permissions"]["deny"],
            json!(["a", "b", "c"])
        );
        assert_eq!(
            merged.value()["permissions"]["addDirs"],
            json!(["/one", "/two"])
        );
        // 重复元素 b 由高层重新声明，origin 指向 Project。
        assert_eq!(
            merged.origin("permissions.deny.1"),
            Some(ConfigLayerSource::Project)
        );
        assert_eq!(
            merged.origin("permissions.deny.0"),
            Some(ConfigLayerSource::User)
        );
    }

    #[test]
    fn replace_arrays_do_not_concatenate() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"npmCommand": ["npm", "install"]}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"npmCommand": ["pnpm", "install"]}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(merged.value()["npmCommand"], json!(["pnpm", "install"]));
        assert_eq!(
            merged.origin("npmCommand"),
            Some(ConfigLayerSource::Project)
        );
    }

    #[test]
    fn fingerprint_is_key_order_insensitive_and_value_sensitive() {
        let first = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"a": 1, "b": {"c": 2, "d": 3}}),
            ))
            .resolve()
            .unwrap();
        let second = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"b": {"d": 3, "c": 2}, "a": 1}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        let changed = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"a": 1, "b": {"c": 99, "d": 3}}),
            ))
            .resolve()
            .unwrap();
        assert_ne!(first.fingerprint(), changed.fingerprint());
        assert_eq!(first.layer_fingerprints().len(), 1);
        assert!(first.fingerprint().starts_with("sha256:"));
    }

    #[test]
    fn managed_policy_keys_are_not_overridden_by_project() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowManagedPermissionRulesOnly": true,
                    "allowManagedHooksOnly": true,
                    "disableBypassPermissionsMode": true,
                    "allowedMcpServers": [{"serverName": "docs"}],
                    "deniedMcpServers": [{"serverName": "evil"}]
                }),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({
                    "allowManagedPermissionRulesOnly": false,
                    "allowManagedHooksOnly": false,
                    "disableBypassPermissionsMode": false,
                    "permissions": {"disableBypassPermissionsMode": false},
                    "allowedMcpServers": [{"serverName": "user"}],
                    "deniedMcpServers": [{"serverName": "user-denied"}]
                }),
            ))
            .resolve()
            .unwrap();
        let policy = merged.policy();
        assert!(policy.allow_managed_permission_rules_only);
        assert!(policy.allow_managed_hooks_only);
        assert!(policy.disable_bypass_permissions_mode);
        assert_eq!(
            merged.value()["permissions"]["disableBypassPermissionsMode"],
            json!(true)
        );
        // policy 布尔标志在生效值里也不能被 project 写回 false。
        assert_eq!(
            merged.value()["allowManagedPermissionRulesOnly"],
            json!(true)
        );
        assert_eq!(merged.value()["allowManagedHooksOnly"], json!(true));
        assert_eq!(
            merged.value()["allowed_mcp_servers"],
            json!([{"serverName": "docs"}])
        );
        // deny 永远合并：项目层新增的 deny 保留。
        assert_eq!(
            merged.value()["denied_mcp_servers"],
            json!([{"serverName": "evil"}, {"serverName": "user-denied"}])
        );
        // 合并后的 deny 也进入策略判定：用户/项目 deny 可以否决管理员 allowlist。
        assert_eq!(
            policy.mcp_server_decision("docs", None, None),
            McpServerDecision::Allowed
        );
        assert_eq!(
            policy.mcp_server_decision("user-denied", None, None),
            McpServerDecision::Denied
        );
    }

    #[test]
    fn non_managed_mcp_deny_wins_over_managed_allowlist() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowedMcpServers": [
                        {"serverName": "docs"},
                        {"serverName": "shared"}
                    ]
                }),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"deniedMcpServers": [{"serverName": "shared"}]}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Allowed
        );
        assert_eq!(
            merged.policy().mcp_server_decision("shared", None, None),
            McpServerDecision::Denied,
            "project deny 必须能否决 managed allowlist（deny 永远合并）"
        );
        // 有效 allowlist 同步剔除冲突条目，避免 value() 与决策打架。
        assert_eq!(
            merged.value()["allowed_mcp_servers"],
            json!([{"serverName": "docs"}])
        );
        assert_eq!(
            merged.value()["denied_mcp_servers"],
            json!([{"serverName": "shared"}])
        );
    }

    #[test]
    fn nested_permission_mcp_policy_keys_are_applied() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "permissions": {
                        "allowedMcpServers": [{"serverName": "docs"}],
                        "deniedMcpServers": [{"serverName": "evil"}]
                    }
                }),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Allowed
        );
        assert_eq!(
            merged.policy().mcp_server_decision("evil", None, None),
            McpServerDecision::Denied
        );
        // 规范键是顶层 snake_case；嵌套写法不应导致空 allowlist（拒绝全部）。
        assert_eq!(
            merged.value()["allowed_mcp_servers"],
            json!([{"serverName": "docs"}])
        );
    }

    #[test]
    fn non_array_mcp_allowlist_denies_every_server() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                // 类型错误：作者显然想限制 MCP，不能退化成「没有配置」。
                json!({"allowedMcpServers": {"serverName": "docs"}}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Denied
        );
        assert_eq!(
            merged.policy().mcp_server_decision("anything", None, None),
            McpServerDecision::Denied
        );
    }

    #[test]
    fn null_mcp_lists_are_treated_as_absent() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowedMcpServers": null,
                    "deniedMcpServers": null
                }),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Unspecified,
            "null 是「未配置」，不能变成「拒绝全部」"
        );
        assert!(!merged.policy().deny_all_mcp_servers);
    }

    #[test]
    fn unparsable_mcp_deny_entries_deny_every_server() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"deniedMcpServers": [42]}),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Denied,
            "无法解析的 deny 条目必须 fail-closed，而不是被忽略"
        );
    }

    #[test]
    fn managed_permission_rules_only_keeps_deny_from_all_layers() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"permissions": {
                    "rules": [
                        {"tool": "read", "decision": "allow"},
                        {"command": ["curl"], "decision": "deny"}
                    ],
                    "allow": ["read"],
                    "deny": ["curl"]
                }}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowManagedPermissionRulesOnly": true,
                    "permissions": {
                        "rules": [{"tool": "bash", "decision": "allow"}],
                        "allow": ["bash"],
                        "ask": ["write"]
                    }
                }),
            ))
            .resolve()
            .unwrap();
        let permissions = &merged.value()["permissions"];
        // allow/ask 只来自 managed。
        assert_eq!(permissions["allow"], json!(["bash"]));
        assert_eq!(permissions["ask"], json!(["write"]));
        // rules：managed 全部 + 非 managed 的 deny。
        let rules = permissions["rules"].as_array().expect("rules");
        assert_eq!(rules.len(), 2);
        assert!(rules.iter().any(|rule| rule["tool"] == json!("bash")));
        assert!(rules.iter().any(|rule| rule["command"] == json!(["curl"])));
        // deny 仍然合并所有层。
        assert_eq!(permissions["deny"], json!(["curl"]));
        assert_eq!(
            merged.origin("permissions.allow"),
            Some(ConfigLayerSource::Managed)
        );
    }

    #[test]
    fn malformed_project_deny_preserves_all_array_denies() {
        for restrict_rules in [false, true] {
            let project_path = Path::new("project-settings.json");
            let merged = ConfigLayers::new()
                .with_layer(layer(
                    ConfigLayerSource::Managed,
                    json!({
                        "allowManagedPermissionRulesOnly": restrict_rules,
                        "permissions": {"deny": ["Bash(rm:*)", "Bash(rm:*)"]}
                    }),
                ))
                .with_layer(layer(
                    ConfigLayerSource::User,
                    json!({"permissions": {"deny": ["Bash(curl:*)", "Bash(curl:*)"]}}),
                ))
                .with_layer(
                    layer(
                        ConfigLayerSource::Project,
                        json!({"permissions": {"deny": "none"}}),
                    )
                    .with_path(project_path),
                )
                .with_layer(layer(
                    ConfigLayerSource::Local,
                    json!({"permissions": {"deny": null}}),
                ))
                .resolve()
                .unwrap();

            assert_eq!(
                merged.value()["permissions"]["deny"],
                json!(["Bash(rm:*)", "Bash(curl:*)"])
            );
            assert_eq!(
                merged.origin("permissions.deny.0"),
                Some(ConfigLayerSource::Managed)
            );
            let [diagnostic] = merged.diagnostics() else {
                panic!("expected a single type diagnostic for the project deny");
            };
            assert_eq!(diagnostic.file, project_path);
            assert_eq!(diagnostic.key_path, "permissions.deny");
            assert_eq!(diagnostic.kind, StrictDiagnosticKind::InvalidType);
        }
    }

    #[test]
    fn malformed_permission_arrays_preserve_managed_allow_ask_and_restrictive_rules() {
        let managed_deny = json!({"tool": "bash", "decision": "deny"});
        let user_deny = json!({"tool": "curl", "decision": " Deny "});
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowManagedPermissionRulesOnly": true,
                    "permissions": {
                        "ask": ["write"],
                        "allow": ["read"],
                        "rules": [managed_deny]
                    }
                }),
            ))
            .with_layer(layer(
                ConfigLayerSource::Enterprise,
                json!({"permissions": {"allow": false, "ask": "none", "rules": false}}),
            ))
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"permissions": {
                    "rules": [user_deny, {"tool": "write", "decision": "allow"}]
                }}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Project,
                json!({"permissions": {"ask": ["read"], "allow": ["write"], "rules": "none"}}),
            ))
            .resolve()
            .unwrap();

        let permissions = &merged.value()["permissions"];
        assert_eq!(permissions["ask"], json!(["write"]));
        assert_eq!(permissions["allow"], json!(["read"]));
        assert_eq!(permissions["rules"], json!([managed_deny, user_deny]));
    }

    #[test]
    fn managed_hooks_only_drops_user_hooks() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::User,
                json!({"hooks": {"PreToolUse": [{"matcher": "bash"}]}}),
            ))
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowManagedHooksOnly": true,
                    "hooks": {"PreToolUse": [{"matcher": "read"}]}
                }),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.value()["hooks"]["PreToolUse"],
            json!([{"matcher": "read"}])
        );
    }

    #[test]
    fn mcp_allow_deny_conflicts_reject_the_server() {
        let merged = ConfigLayers::new()
            .with_layer(layer(
                ConfigLayerSource::Managed,
                json!({
                    "allowedMcpServers": [{"serverName": "docs"}, {"serverName": "both"}],
                    "deniedMcpServers": [{"serverName": "both"}]
                }),
            ))
            .resolve()
            .unwrap();
        assert_eq!(
            merged.policy().mcp_server_decision("docs", None, None),
            McpServerDecision::Allowed
        );
        assert_eq!(
            merged.policy().mcp_server_decision("both", None, None),
            McpServerDecision::Denied
        );
        assert_eq!(
            merged.policy().mcp_server_decision("other", None, None),
            McpServerDecision::Denied
        );
        assert_eq!(merged.policy_conflicts().len(), 1);
        // 冲突条目从有效 allowlist 中移除。
        assert_eq!(
            merged.value()["allowed_mcp_servers"],
            json!([{"serverName": "docs"}])
        );
    }

    #[test]
    fn empty_allowlist_denies_everything() {
        let policy = ManagedPolicy::from_value(&json!({"allowedMcpServers": []}));
        assert_eq!(
            policy.mcp_server_decision("docs", None, None),
            McpServerDecision::Denied
        );
        let unset = ManagedPolicy::default();
        assert_eq!(
            unset.mcp_server_decision("docs", None, None),
            McpServerDecision::Unspecified
        );
    }

    #[test]
    fn strict_diagnostics_only_for_managed_layers() {
        let dir = tempfile::tempdir().expect("temp");
        let strict_path = dir.path().join("managed-settings.json");
        std::fs::write(
            &strict_path,
            "{\n  \"permissions\": {\n    \"mode\": \"default\",\n    \"allowed\": []\n  }\n}",
        )
        .expect("write");
        let strict = ConfigLayer::load_file(
            ConfigLayerSource::Managed,
            &strict_path,
            LayerLoadMode::default_for(ConfigLayerSource::Managed),
        )
        .expect("load")
        .expect("layer");
        assert_eq!(strict.diagnostics.len(), 1);
        assert_eq!(strict.diagnostics[0].line, 4);
        assert_eq!(strict.diagnostics[0].key_path, "permissions.allowed");

        let lenient_path = dir.path().join("settings.json");
        std::fs::write(
            &lenient_path,
            "{\"permissions\": {\"allowed\": []}, \"custom\": true}",
        )
        .expect("write");
        let lenient = ConfigLayer::load_file(
            ConfigLayerSource::User,
            &lenient_path,
            LayerLoadMode::default_for(ConfigLayerSource::User),
        )
        .expect("load")
        .expect("layer");
        assert!(lenient.diagnostics.is_empty());
    }

    #[test]
    fn syntax_errors_fail_the_layer_with_line_and_column() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("managed-settings.json");
        std::fs::write(&path, "{\n  \"a\": }").expect("write");
        let error =
            ConfigLayer::load_file(ConfigLayerSource::Managed, &path, LayerLoadMode::Strict)
                .expect_err("syntax error");
        match error {
            LayerLoadError::Parse(diagnostic) => {
                assert_eq!(diagnostic.kind, StrictDiagnosticKind::ParseError);
                assert_eq!(diagnostic.line, 2);
                assert!(diagnostic.column > 1);
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn wildcard_matching_is_linear_and_anchored() {
        assert!(wildcard_match(
            "https://*.example.com/*",
            "https://a.example.com/x"
        ));
        assert!(wildcard_match("*", "anything"));
        assert!(!wildcard_match("git *", "github"));
        assert!(wildcard_match("git *", "git "));
        assert!(!wildcard_match(
            "https://a.example.com",
            "https://b.example.com"
        ));
    }

    #[test]
    fn layer_fingerprints_are_per_layer() {
        let merged = ConfigLayers::new()
            .with_layer(layer(ConfigLayerSource::User, json!({"a": 1})))
            .with_layer(layer(ConfigLayerSource::Project, json!({"b": 2})))
            .resolve()
            .unwrap();
        let fingerprints = merged.layer_fingerprints();
        assert_eq!(fingerprints.len(), 2);
        assert_eq!(fingerprints[0].source, ConfigLayerSource::User);
        assert_eq!(fingerprints[1].source, ConfigLayerSource::Project);
        assert_ne!(fingerprints[0].fingerprint, fingerprints[1].fingerprint);
    }
}
