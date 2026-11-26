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
//! `Builtin < System < Managed < Enterprise < User < Project < Local < CliFlag < Session`
//!
//! 同一 key 出现在多层时高层的非 null 值胜；对象递归合并；数组由
//! [`array_merge_mode`] 的 key 表决定 `concat + 去重` 还是整体替换。默认替换：
//! 只有明确列出的“集合型”键才跨层累加，避免无意把 `npmCommand` 之类的顺序敏感
//! 配置拼在一起。`defaultTools` 按专用规则合并工具名单与修饰符。
//!
//! `SettingsV0` 模式下，合并表中的 `permissions.*`、`hooks.*` 和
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
//! [`ConfigLayer::load_file`] 默认只对 System / Managed / Enterprise 启用
//! [`LayerLoadMode::Strict`]，旧用户/项目 settings 保持宽松（未知字段不报错）。严格
//! 模式的诊断复用 [`crate::settings::strict`]：文件、1-based 行列、dotted key path。
//! 诊断不会阻止层参与合并；语法错误才会让该层加载失败。
//!
//! # 与 `SettingsManager` 的关系
//!
//! `SettingsManager` 将内置默认值、文件层与临时覆盖交给 [`ConfigLayers::resolve`]。
//! User 和 Project 的读写继续由作用域存储负责。会话仍有自己的权限与钩子装配入口。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::settings::key_path::{child_key_path, index_key_path};
use crate::settings::migrate_scope_value;
use crate::settings::schema::Settings;
use crate::settings::strict::{
    StrictDiagnostic, StrictDiagnosticKind, parse_strict_settings, strict_settings_schema,
};
use crate::settings::tools::{is_tool_modifier_value, merge_default_tools_raw};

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
    /// 命令行 flag（`--permission-mode`、`--allow` 等）。
    CliFlag,
    /// 当前会话内覆盖。
    Session,
}

impl ConfigLayerSource {
    /// 全部来源，按优先级从低到高。
    pub const ALL: [Self; 9] = [
        Self::Builtin,
        Self::System,
        Self::Managed,
        Self::Enterprise,
        Self::User,
        Self::Project,
        Self::Local,
        Self::CliFlag,
        Self::Session,
    ];

    /// 优先级数值（越大越优先）。数值留出间隔，便于以后插入新层。
    pub fn precedence(self) -> i16 {
        match self {
            Self::Builtin => 0,
            Self::System => 10,
            Self::Managed => 20,
            Self::Enterprise => 30,
            Self::User => 40,
            Self::Project => 50,
            Self::Local => 60,
            Self::CliFlag => 70,
            Self::Session => 80,
        }
    }

    /// 稳定字符串（事件/日志/`origins` 展示用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::System => "system",
            Self::Managed => "managed",
            Self::Enterprise => "enterprise",
            Self::User => "user",
            Self::Project => "project",
            Self::Local => "local",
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

    /// 该层对应的标准文件路径（`Builtin` / `CliFlag` / `Session` 没有文件）。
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
            Self::Builtin | Self::CliFlag | Self::Session => None,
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
    /// 宽松：未知字段/类型不符不报错（旧 settings.json 的既有语义）。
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
    Parse(StrictDiagnostic),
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
    /// 文件路径（内存层为 `None`）。
    pub path: Option<PathBuf>,
    /// 解析后的 JSON 对象。非对象输入会被规范化为空对象并记录诊断。
    pub value: Value,
    /// 严格诊断（宽松加载时为空）。
    pub diagnostics: Vec<StrictDiagnostic>,
}

impl ConfigLayer {
    /// 从内存 JSON 值构造。非对象根会被规范化为 `{}`。
    pub fn new(source: ConfigLayerSource, value: Value) -> Self {
        let (value, diagnostics) = normalize_root(None, value, source.is_strict_by_default());
        Self {
            source,
            path: None,
            value,
            diagnostics,
        }
    }

    /// 带文件路径的内存层。
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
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

    /// 对本层完整 JSON 内容生成 SHA-256 指纹。路径与对象键顺序不参与计算。
    pub fn fingerprint(&self) -> String {
        layer_fingerprint(self)
    }

    /// 从文件加载。
    ///
    /// 文件不存在返回 `Ok(None)`（调用方跳过该层）；IO 错误与 JSON 语法错误返回
    /// `Err`。字段级问题放在 [`ConfigLayer::diagnostics`] 里，不阻止层参与合并。
    pub fn load_file(
        source: ConfigLayerSource,
        path: &Path,
        mode: LayerLoadMode,
    ) -> Result<Option<Self>, LayerLoadError> {
        Self::load_file_inner(source, path, mode, false)
    }

    pub(super) fn load_settings_file(
        source: ConfigLayerSource,
        path: &Path,
    ) -> Result<Option<Self>, LayerLoadError> {
        Self::load_file_inner(source, path, LayerLoadMode::default_for(source), true)
    }

    fn load_file_inner(
        source: ConfigLayerSource,
        path: &Path,
        mode: LayerLoadMode,
        migrate: bool,
    ) -> Result<Option<Self>, LayerLoadError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(LayerLoadError::Io {
                    path: path.to_path_buf(),
                    error,
                });
            }
        };
        let (mut value, diagnostics) = match (migrate, mode) {
            _ if text.trim().is_empty() => (Value::Object(Map::new()), Vec::new()),
            (true, LayerLoadMode::Lenient) => {
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                (parse_manager_layer(path, text)?, Vec::new())
            }
            (false, LayerLoadMode::Lenient) => {
                let value = serde_json::from_str(&text).map_err(|error| {
                    layer_parse_error(
                        path,
                        error.line().max(1),
                        error.column().max(1),
                        format!("invalid JSON: {error}"),
                    )
                })?;
                (value, Vec::new())
            }
            (_, LayerLoadMode::Strict) => {
                parse_strict_settings(path, &text, &strict_settings_schema())
                    .map_err(LayerLoadError::Parse)?
            }
        };
        if migrate && (mode == LayerLoadMode::Lenient || value.is_object()) {
            value = migrate_scope_value(value)
                .map_err(|error| layer_parse_error(path, 1, 1, error.message))?;
        }
        let (value, _) = normalize_root(Some(path), value, false);
        Ok(Some(Self {
            source,
            path: Some(path.to_path_buf()),
            value,
            diagnostics,
        }))
    }
}

fn parse_manager_layer(path: &Path, text: &str) -> Result<Value, LayerLoadError> {
    kiana_json::js_parse::parse(text).map_err(|error| {
        // 某些 V8 错误模板不附带坐标。再取一次语法诊断的行列，保留原始错误文案。
        let (line, column) = error.position.unwrap_or_else(|| {
            serde_json::from_str::<Value>(text)
                .err()
                .map_or((1, 1), |error| (error.line().max(1), error.column().max(1)))
        });
        layer_parse_error(path, line, column, format!("invalid JSON: {error}"))
    })
}

fn layer_parse_error(path: &Path, line: usize, column: usize, message: String) -> LayerLoadError {
    LayerLoadError::Parse(StrictDiagnostic {
        file: path.to_path_buf(),
        line,
        column,
        key_path: String::new(),
        kind: StrictDiagnosticKind::ParseError,
        message,
    })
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
    let diagnostic = StrictDiagnostic {
        file: path.unwrap_or_else(|| Path::new("<memory>")).to_path_buf(),
        line: 1,
        column: 1,
        key_path: String::new(),
        kind: StrictDiagnosticKind::InvalidType,
        message: format!(
            "expected object at the top level, found {}",
            describe_value(&value)
        ),
    };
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

/// 会阻止发布有效配置的层栈错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigLayersError {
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
}

/// 多层配置集合。
#[derive(Debug, Clone, Default)]
pub struct ConfigLayers {
    layers: Arc<Vec<ConfigLayer>>,
    mode: MergeMode,
}

impl ConfigLayers {
    /// 空集合。
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn for_settings_manager() -> Self {
        Self {
            mode: MergeMode::SettingsV0,
            ..Self::default()
        }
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
        Self::load_filtered_with_paths(cwd, paths, |_| true)
    }

    /// 同 [`Self::load_standard`]，但按来源过滤（例如项目未受信时跳过
    /// Project/Local 层）。
    pub fn load_standard_filtered(
        cwd: &Path,
        include: impl Fn(ConfigLayerSource) -> bool,
    ) -> (Self, Vec<LayerLoadError>) {
        Self::load_filtered_with_paths(cwd, &ConfigPaths::default(), include)
    }

    fn load_filtered_with_paths(
        cwd: &Path,
        paths: &ConfigPaths,
        include: impl Fn(ConfigLayerSource) -> bool,
    ) -> (Self, Vec<LayerLoadError>) {
        let mut layers = Self::new();
        let mut errors = Vec::new();
        for source in ConfigLayerSource::ALL {
            if !include(source) {
                continue;
            }
            let Some(path) = source.standard_path_with(paths, cwd) else {
                continue;
            };
            let mode = LayerLoadMode::default_for(source);
            match ConfigLayer::load_file(source, &path, mode) {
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
        for layer in &ordered {
            merge_value_into(
                &mut value,
                &layer.value,
                "",
                layer.source,
                &mut merge,
                self.mode,
            );
        }
        let MergeState {
            mut origins,
            default_tools_start_from_empty,
        } = merge;

        let mut policy = ManagedPolicy::from_layers(&ordered);
        let policy_conflicts = policy.conflicts();
        policy.apply(&mut value, &mut origins, &ordered);

        let diagnostics = ordered
            .iter()
            .flat_map(|layer| {
                layer
                    .diagnostics
                    .iter()
                    .cloned()
                    .chain(invalid_permission_deny(layer))
            })
            .collect();
        Ok(MergedConfig {
            value,
            origins,
            default_tools_start_from_empty,
            fingerprints: ConfigFingerprints {
                layers: Arc::clone(&self.layers),
                computed: OnceLock::new(),
            },
            diagnostics,
            policy,
            policy_conflicts,
        })
    }
}

fn ordered_layers(layers: &[ConfigLayer]) -> Vec<&ConfigLayer> {
    let mut ordered: Vec<_> = layers.iter().collect();
    // 稳定排序使同来源的层保留追加顺序。
    ordered.sort_by_key(|layer| layer.source.precedence());
    ordered
}

/// 单层的指纹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerFingerprint {
    /// 来源。
    pub source: ConfigLayerSource,
    /// 文件（内存层为 `None`）。
    pub path: Option<PathBuf>,
    /// `sha256:<hex>`。
    pub fingerprint: String,
}

/// setter 发布配置时保留层输入，读取指纹时再做 canonical JSON 序列化和哈希。
#[derive(Debug, Clone)]
struct ConfigFingerprints {
    layers: Arc<Vec<ConfigLayer>>,
    computed: OnceLock<(Vec<LayerFingerprint>, String)>,
}

impl ConfigFingerprints {
    fn get(&self) -> &(Vec<LayerFingerprint>, String) {
        self.computed.get_or_init(|| {
            let ordered = ordered_layers(&self.layers);
            let per_layer = ordered
                .iter()
                .map(|layer| LayerFingerprint {
                    source: layer.source,
                    path: layer.path.clone(),
                    fingerprint: layer.fingerprint(),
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

    pub(super) fn default_tools_start_from_empty(&self) -> bool {
        self.default_tools_start_from_empty
    }

    /// 逐 key path 的胜出来源（叶子、数组下标与 `defaultTools` 的最后声明层）。
    pub fn origins(&self) -> &BTreeMap<String, ConfigLayerSource> {
        &self.origins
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

    /// 生效的 managed policy。
    pub fn policy(&self) -> &ManagedPolicy {
        &self.policy
    }

    /// managed policy 内部冲突（allow 与 deny 同时命中的服务器）。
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

/// Merge an object into the CLI layer while it is still being assembled.
pub(super) fn merge_cli_overlay(base: &mut Value, overlay: &Value) {
    merge_value_into(
        base,
        overlay,
        "",
        ConfigLayerSource::CliFlag,
        &mut MergeState::default(),
        MergeMode::Layered,
    );
}

fn merge_value_into(
    base: &mut Value,
    overlay: &Value,
    path: &str,
    source: ConfigLayerSource,
    merge: &mut MergeState,
    mode: MergeMode,
) {
    let mut pending = vec![(base, overlay, path.to_string(), 0)];
    while let Some((base, overlay, path, depth)) = pending.pop() {
        if overlay.is_null() {
            continue;
        }
        if depth == 1 && path == "defaultTools" {
            merge_default_tools_into(base, overlay, source, merge);
            continue;
        }
        match (base, overlay) {
            (Value::Object(base_object), Value::Object(overlay_object)) => {
                // 先按高层键顺序追加新键，再借用子值放入遍历栈。
                for (key, value) in overlay_object {
                    let is_metadata = depth == 0
                        && path.is_empty()
                        && matches!(key.as_str(), "$schema" | "settingsVersion" | "profiles");
                    if !value.is_null() && !is_metadata {
                        base_object.entry(key.clone()).or_insert(Value::Null);
                    }
                }
                pending.extend(base_object.iter_mut().filter_map(|(key, base_value)| {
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
                    let item = clone_without_null_keys(overlay_item);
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
                if !base.is_null() {
                    clear_descendant_origins(&mut merge.origins, &path);
                }
                *base = clone_without_null_keys(overlay);
                record_tree_origins(&mut merge.origins, &path, base, source);
            }
        }
    }
}

fn concat_layer_arrays(path: &str, mode: MergeMode) -> bool {
    array_merge_mode(path) == ArrayMergeMode::ConcatDedup
        && (matches!(mode, MergeMode::Layered)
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

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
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
    sha256_hex(&canonical_json(&layer.value))
}

fn aggregate_fingerprint(layers: &[&ConfigLayer]) -> String {
    let mut hasher = Sha256::new();
    for layer in layers {
        hasher.update(layer.source.as_str().as_bytes());
        hasher.update([0u8]);
        hasher.update(canonical_json(&layer.value).as_bytes());
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut output = String::from("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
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

    /// 从一层 JSON 解析策略值。未知/类型不符的值按“未配置”处理（严格诊断由层负责）。
    pub fn from_value(value: &Value) -> Self {
        let Some(object) = value.as_object() else {
            return Self::default();
        };
        let bool_key = |names: &[&str]| policy_field(object, names).is_some_and(is_true_or_disable);
        let denied =
            mcp_rules_key(object, &["deniedMcpServers", "denied_mcp_servers"]).unwrap_or_default();
        Self {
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
            denied_mcp_servers: denied.rules,
            deny_all_mcp_servers: denied.shape_invalid || denied.invalid_entries,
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
        if self.deny_all_mcp_servers
            || self
                .denied_mcp_servers
                .iter()
                .any(|rule| rule.matches(server_name, server_command, server_url))
        {
            return McpServerDecision::Denied;
        }
        match &self.allowed_mcp_servers {
            None => McpServerDecision::Unspecified,
            Some(rules) if rules.is_empty() => McpServerDecision::Denied,
            Some(rules) => {
                if rules
                    .iter()
                    .any(|rule| rule.matches(server_name, server_command, server_url))
                {
                    McpServerDecision::Allowed
                } else {
                    McpServerDecision::Denied
                }
            }
        }
    }

    /// 找出 allow 与 deny 同时命中的规则（用于冲突拒绝与诊断）。
    pub fn conflicts(&self) -> Vec<ManagedPolicyConflict> {
        let Some(allowed) = &self.allowed_mcp_servers else {
            return Vec::new();
        };
        let mut conflicts = Vec::new();
        for allow in allowed {
            for deny in &self.denied_mcp_servers {
                if rules_overlap(allow, deny) {
                    conflicts.push(ManagedPolicyConflict {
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
    /// 而不只是管理员层。`policy_conflicts()` 在调用本方法之前计算，所以冲突列表
    /// 仍然只描述管理员策略内部的 allow/deny 冲突。
    fn apply(
        &mut self,
        value: &mut Value,
        origins: &mut BTreeMap<String, ConfigLayerSource>,
        layers: &[&ConfigLayer],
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
            }
        }

        self.restrict_permission_rules(object, origins, layers);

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
            let filtered = filter_conflicting_allowed(&managed_allowed, &self.denied_mcp_servers);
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
    ) {
        // 从原始层收集 deny，避免非数组覆盖较低层的有效规则。
        let (deny, deny_origins) =
            merge_permission_array(layers.iter().copied(), PERMISSION_DENY_PATH, |_, _| true);
        if deny.is_none() && !self.allow_managed_permission_rules_only {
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
        permissions.insert(
            "deny".to_string(),
            deny.unwrap_or_else(|| Value::Array(Vec::new())),
        );
        clear_descendant_origins(origins, PERMISSION_DENY_PATH);
        origins.extend(deny_origins);
        if !self.allow_managed_permission_rules_only {
            return;
        }

        let managed = || {
            layers
                .iter()
                .copied()
                .filter(|layer| layer.source.is_policy_source())
        };
        // allow/ask 只采信管理员层的数组。
        for (key, path) in [("allow", "permissions.allow"), ("ask", "permissions.ask")] {
            let (list, list_origins) = merge_permission_array(managed(), path, |_, _| true);
            clear_descendant_origins(origins, path);
            if let Some(list) = list {
                permissions.insert(key.to_string(), list);
                origins.extend(list_origins);
            } else {
                permissions.remove(key);
            }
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

fn invalid_permission_deny(layer: &ConfigLayer) -> Option<StrictDiagnostic> {
    let value = nested_value(&layer.value, PERMISSION_DENY_PATH)?;
    if value.is_null()
        || value.is_array()
        || layer.diagnostics.iter().any(|diagnostic| {
            diagnostic.key_path == PERMISSION_DENY_PATH
                && diagnostic.kind == StrictDiagnosticKind::InvalidType
        })
    {
        return None;
    }
    Some(StrictDiagnostic {
        file: layer
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from("<memory>")),
        line: 1,
        column: 1,
        key_path: PERMISSION_DENY_PATH.to_string(),
        kind: StrictDiagnosticKind::InvalidType,
        message: format!("expected array, found {}", describe_value(value)),
    })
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
    let value = policy_field(object, names)?;
    let Some(items) = value.as_array() else {
        return Some(McpRules {
            shape_invalid: true,
            ..McpRules::default()
        });
    };
    let mut rules = McpRules::default();
    for item in items {
        match McpServerRule::from_value(&clone_without_null_keys(item)) {
            Some(rule) => rules.rules.push(rule),
            None => rules.invalid_entries = true,
        }
    }
    Some(rules)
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
        let merged = ConfigLayers::for_settings_manager()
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
