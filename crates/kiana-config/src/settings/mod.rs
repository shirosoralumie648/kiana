//! `core/settings-manager.ts` 的 `SettingsManager` / `SettingsStorage` 门面。
//!
//! TS: `packages/coding-agent/src/core/settings-manager.ts`（1,443 行）。
//!
//! `SettingsManager` 提供同步读取和写回。setter 在状态锁内构造候选设置，比较磁盘
//! 指纹并完成原子替换后发布快照。返回 `Result` 的 setter 直接报告写入错误，其余
//! setter 通过 [`SettingsManager::drain_errors`] 报告。
//!
//! **类型不符的已知设置**：TS 的 getter 直接读 `JSON.parse` 的原始对象，字段类型与 schema
//! 不符时仍返回原值（`??` 只在 `null`/`undefined` 时回落）。Rust 的类型化字段容纳不了的
//! 原始值保留在 [`Settings::extra`] 中，getter 在类型化字段缺失时回落到原始值：布尔按 JS
//! truthiness，数字按 `Number(value)`（`ToNumber`，含数组的 `join(",")` 语义），数组按
//! 元素解析并保留合法元素，字符串型的数组设置按码点展开（`[...\"abc\"]`）。
//!
//! 少数返回类型是标量/枚举的 getter 无法携带 TS 返回的原始 JSON（例如
//! `getTransport()` 在文件里是 `\"bogus\"` 时 TS 原样返回 `\"bogus\"`，Rust 只能返回枚举
//! 默认值；`getRetrySettings().maxRetries` 在 TS 里可能是字符串 `\"4\"`，Rust 是 `f64`）。
//! 这些是类型化 API 的固有偏差，无法在不破坏跨 crate 冻结签名的前提下复刻；消费方做
//! 真假判断/算术时按解析后的值计算，结果与原始 JSON 值等价。
//!
//! 写盘只覆盖本次修改的顶层字段或嵌套字段，保留其它键及其相对顺序。写回使用
//! [`kiana_json::stringify_pretty`]，新加的版本字段排在首位，文件末尾无换行。
//!
//! 字段身份用 JSON 属性名（`&str`）表示，与 TS 的 `keyof Settings` 一一对应。
//!
//! 嵌套 setter（`terminal.*`、`compaction.enabled`、`retry.enabled`、`images.*`、
//! `markdown.mermaid`、`modelThinkingLevels.*`）返回 `Result<(), SettingsValueError>`：
//! 父值是原始值（数字/字符串/布尔）时，TS 的严格模式属性赋值会同步抛 `TypeError`，
//! Rust 侧返回逐字文案（`Cannot create property '…' on …`），内存与磁盘均不变。
//!
//! # 这个文件负责什么（边界）
//!
//! 这里是 `SettingsManager` 门面：把「两个作用域的内存快照 + 选择性写盘 + 加载/迁移」
//! 编排成一个可克隆、可从任意线程同步读取的对象。字段类型与宽松解析在 `schema`，
//! 文件锁与 I/O 在 `storage`，默认值在 `defaults`，旧格式迁移在 `migrations`；本文件
//! 自己不做这些。所以「字段为什么是这个类型」查 `schema`，「文件为什么没写成」先看本
//! 文件的持久化入口与 `global_settings_load_error` 抑制逻辑，再看 `storage`。
//!
//! # 一次典型调用
//!
//! 1. `create*` / `from_storage*` / `in_memory*` 都汇入 `from_storage_with_paths`。
//!    文件构造器按优先级读管理员层、User、Project 和 Local，存储后端只提供 User 与 Project。
//!    各层独立加载，失败进入 `errors`，最后解析层栈生成有效设置快照。
//! 2. getter 走 `with_settings`（读锁内执行闭包，不克隆整份设置）或 `get_settings`
//!    （克隆）；类型化字段缺失时回落到 `extra` 里的原始 JSON（见上文「类型不符」）。
//! 3. setter 标记修改字段、解析候选层栈，在文件锁内核对指纹并写回这些字段。
//! 4. `reload` 重新加载文件层，加载失败时保留该层上一次的值并记录错误。
//!
//! # 并发与锁
//!
//! - `ManagerState` 由 `std::sync::RwLock` 保护。getter 持读锁，写路径在状态写锁内
//!   完成文件写入和快照提交，因此各克隆看到一致的写入顺序。
//! - 重载在状态写锁之外读取文件，提交前核对修订号，避免旧读取结果覆盖新的编辑。
//! - 锁中毒后用 `into_inner()` 继续使用内部值。
//!
//! # 错误模型
//!
//! - 指纹冲突和写入失败保留已有内存快照。项目未受信时拒绝编辑。
//! - 作用域加载失败时抑制该文件的写回，避免覆盖读不到或损坏的内容。
//!
//! # 阅读顺序
//!
//! [`SettingsScope`] / [`SettingsError`] → 深度合并宏（`impl_settings_merge!`）→
//! `ManagerState` 与 `Shared`（状态与锁）→ `SettingsManager` 的构造 → `mutate_*` 写路径
//! → `persist_scoped_settings` → 文件末尾的原始值回落 helper。
//!
//! # 修改这里会影响谁
//!
//! `kiana-session`、`kiana-interactive`、`kiana-coding-agent` 等 crate 持有
//! [`SettingsManager`]，通过公开 API（构造、getter/setter、`reload`/`flush`）使用它；
//! `settings.json` 的键序与「无结尾换行」被 `settings_manager_bug.rs` 的逐字节黄金用例
//! 覆盖。

pub mod audit;
mod background;
// 发布入口在 schema 模块中追加规划配置，沿用现有字段元数据。
#[allow(dead_code)]
#[path = "schema_meta.rs"]
mod base_schema_meta;
pub mod cli_overrides;
pub mod compaction;
pub mod defaults;
pub mod deprecated;
pub mod diagnostics;
pub mod env;
pub mod env_registry;
pub mod integrations;
pub mod key_path;
pub mod layers;

pub mod layer_view;
pub mod load_policy;
mod managed_files;
pub mod managed_mdm;
pub mod migrations;
pub mod permissions;
pub mod planning;
pub mod profiles;
pub mod sandbox;
pub mod schema;
mod shell;
pub mod storage;
pub mod strict;
pub mod tools;
mod validation_tips;
pub mod versioning;
pub mod watch;

pub use background::BackgroundSettings;
pub use compaction::{CompactionModelRef, ResolvedCompactionSettings};
pub use diagnostics::{
    DiagnosticKind, DiagnosticLike, SettingsDiagnostic, collect_settings_diagnostics,
    deduplicate_diagnostics,
};
pub use integrations::{
    GitAttributionSettings, GitSettings, GitStatusContextSettings, GitWorktreeSettings,
    IdeContextSharingSettings, IdeDiagnosticsSettings, IdeDiffTool, IdeSettings, ReviewEffort,
    ReviewFixSettings, ReviewGateSettings, ReviewSettings,
};
pub use planning::{
    PlanApprovalChoice, PlanApprovalSettings, PlanContextInject, PlanContextSettings, PlanMode,
    PlanTracking, PlanningSettings, ReadOnlyShellSettings,
};
pub use sandbox::{
    SandboxBackendSetting, SandboxFilesystemSettings, SandboxModeSetting, SandboxNetworkSettings,
    SandboxSettings, parse_sandbox_value,
};
pub use schema::schema_meta;
pub use shell::{ShellSettings, ShellSnapshotSettings, validate_shell_settings};
pub use storage::{
    FileSettingsStorage, InMemorySettingsStorage, SettingsLockCallback, SettingsStorage,
    SettingsStorageError,
};
pub use versioning::{
    CURRENT_SETTINGS_VERSION, MigrationError, MigrationFileOutcome, MigrationOutcome,
    MigrationReport, VersioningError, migrate_to_current,
};

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::settings::audit::{ACTOR_CLI, AuditAction, AuditResult, ConfigAuditEntry};
pub use crate::settings::defaults::NotificationsDefaults as EffectiveNotificationsSettings;
use crate::settings::defaults::SETTINGS_DEFAULTS;
use crate::settings::env::EnvSnapshot;
pub use crate::settings::layer_view::{ConfigLayerView, ConfigLayerViewEntry};
use crate::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadError, MergedConfig, canonical_json,
    ordered_layers,
};
pub use crate::settings::layers::{ConfigLayersError, ConfigPaths};
use crate::settings::load_policy::{READ_ONLY_SETTINGS_MESSAGE, SettingsLoadPolicy};
use crate::settings::migrations::{migrate_settings, migrate_settings_for_load, migrate_shell};
use crate::settings::profiles::{ProfileCatalog, ProfileError};
pub use crate::settings::profiles::{ProfileSelector, ProfileSelectorOrigin};
// `settings-manager.ts` 的 `export type { ... } from "./settings-schema.ts"` 面：
// 下游可以写 `kiana_config::settings::Settings`（与 TS 同名），也可以走 `settings::schema`。
pub use crate::settings::schema::{
    AccessibilitySettings, AccessibilitySettingsInput, DiffSettings, DiffSettingsInput,
    PasteSettings, PasteSettingsInput, StatusLineSettings, StatusLineSettingsInput, StatusLineType,
    TerminalTitleSettings, TerminalTitleSettingsInput, WorkbenchSettings, WorkbenchSettingsInput,
};
pub use crate::settings::schema::{
    BranchSummarySettings, CacheWarmingMode, CheckpointRetentionSettings, CodemodeMode,
    CodemodeSettings, CompactionModelOverride, CompactionSettings, CredentialsSettings,
    CredentialsStoreMode, DefaultProjectTrust, DoubleEscapeAction, FullscreenExitOutput,
    FullscreenScrollbar, FullscreenWheelScrollLines, HttpSettings, ImageSettings, MarkdownSettings,
    MermaidRenderingMode, ModelThinkingLevel, NotificationsSettings, OtlpLogsSignalSettingsInput,
    OtlpSignalSettingsInput, PackageSource, ProviderRetrySettings, QuietStartup, RetrySettings,
    SessionRetentionSettings, SessionRetentionSettingsInput, SessionShareDestination, Settings,
    SteeringMode, TelemetrySettingsInput, TerminalImagesSetting, TerminalSettings,
    TextVerbositySetting, ThinkingBudgetsSettings, TimeoutSetting, ToolsSettings, TransportSetting,
    TreeFilterMode, TuiMode, UiSettings, UpdatesSettingsInput, WarningSettings, WebSettings,
    parse_checkpoint_retention,
};
use crate::settings::tools::{apply_tool_modifiers, is_tool_modifier, resolve_default_tools};
use crate::settings::versioning::{
    ensure_supported_version, settings_bytes_sha256, settings_version,
};
use kiana_core::http_dispatcher::{DEFAULT_HTTP_IDLE_TIMEOUT_MS, parse_http_idle_timeout_ms};
use kiana_core::paths::{PathInputOptions, normalize_path};
use kiana_core::text::strip_bom;

/// Resolve the default thinking level and report when a model requires thinking.
pub fn effective_default_thinking_level(
    settings: &Settings,
    model: Option<&kiana_ai::types::Model>,
) -> (ModelThinkingLevel, Option<String>) {
    if let Some(level) = settings.default_thinking_level {
        return (level, None);
    }
    let uses_positive_budget = settings.thinking_budgets.as_ref().is_some_and(|budgets| {
        [budgets.minimal, budgets.low, budgets.medium, budgets.high]
            .into_iter()
            .flatten()
            .any(|budget| budget > 0.0)
    });
    if settings.always_thinking_enabled != Some(false) || uses_positive_budget {
        return (crate::defaults::DEFAULT_THINKING_LEVEL, None);
    }

    let off = ModelThinkingLevel::Off;
    if let Some(model) = model {
        let levels = kiana_ai::models::get_supported_thinking_levels(model);
        match levels.first().copied() {
            Some(ModelThinkingLevel::Off) => {}
            Some(level) => {
                return (
                    level,
                    Some(format!(
                        "alwaysThinkingEnabled=false cannot turn thinking off for {}/{}. Using the lowest supported level.",
                        model.provider, model.id
                    )),
                );
            }
            None => {
                return (
                    off,
                    Some(format!(
                        "alwaysThinkingEnabled=false cannot turn thinking off for {}/{}. The model has no supported thinking levels.",
                        model.provider, model.id
                    )),
                );
            }
        }
    }
    (off, None)
}

/// `CACHE_WARMING_MODES`（合法值的顺序即 `includes` 检查的集合）。
pub const CACHE_WARMING_MODES: [CacheWarmingMode; 3] = [
    CacheWarmingMode::Off,
    CacheWarmingMode::Streaming,
    CacheWarmingMode::Idle,
];

/// 项目未受信时写项目设置抛出的逐字文案。
pub const PROJECT_NOT_TRUSTED_WRITE_MESSAGE: &str =
    "Project is not trusted; refusing to write project settings";

// ---------------------------------------------------------------------------
// 基础类型
// ---------------------------------------------------------------------------

/// 单键设置 API 可查询的作用域。Global、Project 和 Local 可写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingsScope {
    /// `<agent-dir>/settings.json`。
    Global,
    /// `<cwd>/.kiana/settings.json`。
    Project,
    /// `<cwd>/.kiana/settings.local.json`。
    Local,
    System,
    Managed,
    Enterprise,
    Builtin,
    EnvDefault,
    Profile,
    CliFlag,
    Session,
}

impl SettingsScope {
    /// TS 的字面量。
    pub fn as_str(self) -> &'static str {
        match self {
            SettingsScope::Global => "global",
            SettingsScope::Project => "project",
            scope => scope.layer_source().as_str(),
        }
    }

    fn layer_source(self) -> ConfigLayerSource {
        match self {
            Self::Global => ConfigLayerSource::User,
            Self::Project => ConfigLayerSource::Project,
            Self::Local => ConfigLayerSource::Local,
            Self::System => ConfigLayerSource::System,
            Self::Managed => ConfigLayerSource::Managed,
            Self::Enterprise => ConfigLayerSource::Enterprise,
            Self::Builtin => ConfigLayerSource::Builtin,
            Self::EnvDefault => ConfigLayerSource::EnvDefault,
            Self::Profile => ConfigLayerSource::Profile,
            Self::CliFlag => ConfigLayerSource::CliFlag,
            Self::Session => ConfigLayerSource::Session,
        }
    }

    fn read_only_error(self) -> SettingsValueError {
        SettingsValueError::new(format!(
            "read-only：{} 作用域不支持此写入操作。",
            self.as_str()
        ))
    }
}

impl std::fmt::Display for SettingsScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 原子编辑对当前文件原始字节的要求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FingerprintExpectation {
    Any,
    Absent,
    /// 不带 `sha256:` 前缀的摘要，由 64 个十六进制字符组成。
    Sha256(String),
}

/// 单键的运行期值及来源。指纹是不带前缀的文件原始字节摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValueInfo {
    pub key: String,
    pub value: Option<Value>,
    pub origin: Option<ConfigLayerSource>,
    /// 查询所用的作用域过滤条件，合并查询时为 `None`。
    pub scope: Option<SettingsScope>,
    pub file: Option<PathBuf>,
    pub fingerprint: Option<String>,
}

/// 单键编辑结果。指纹是不带前缀的文件原始字节摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetOutcome {
    pub modified: bool,
    pub fingerprint: Option<String>,
    /// 单键操作成功后，审计记录追加失败时的告警。
    pub audit_warning: Option<String>,
}

/// `SettingsManagerCreateOptions`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsManagerCreateOptions {
    /// `projectTrusted`（缺省 `true`）。
    pub project_trusted: Option<bool>,
}

/// 文件后端的监听目标：watcher 需要的 cwd、agent dir 与四层路径。
///
/// 由构造器从**自身的** cwd/agent_dir/paths 生成，与会话 cwd 无关；
/// 内存后端（`from_storage_with_options`）没有监听目标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsWatchSource {
    pub cwd: PathBuf,
    pub agent_dir: PathBuf,
    pub paths: ConfigPaths,
}

/// `SettingsError`：一次加载/写盘失败。
///
/// TS 里 `error` 是 `Error` 对象；Rust 侧只保留 `error.message`（`Display` 文案）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    /// 出错的作用域。管理员文件错误归于 Global，Local 文件错误归于 Project。
    pub scope: SettingsScope,
    /// 文件路径（`create` 创建的 manager 才有；`fromStorage` 没有）。
    pub path: Option<String>,
    /// `error.message`。
    pub error: String,
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(path) = &self.path {
            write!(formatter, "{path}: ")?;
        }
        formatter.write_str(&self.error)
    }
}

impl std::error::Error for SettingsError {}

impl SettingsError {
    /// `error.message`。
    pub fn message(&self) -> &str {
        &self.error
    }
}

/// 设置值非法（TS getter 抛出的 `Error`）。
///
/// 也用于两类同步失败：嵌套 setter 的严格模式 `TypeError` 文案，以及项目未受信时的
/// 写拒绝（[`PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]）。`Display` 逐字等于 TS 的
/// `error.message`，测试按字符串精确比对。
#[derive(Debug, Clone)]
pub struct SettingsValueError {
    message: String,
    conflict: Option<FingerprintConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FingerprintConflict {
    actual: Option<String>,
}

impl SettingsValueError {
    /// 用逐字文案构造。
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            conflict: None,
        }
    }

    /// 冲突时返回写锁内观测到的实际指纹；内层 `None` 表示文件不存在。
    pub fn conflict_actual_fingerprint(&self) -> Option<Option<&str>> {
        self.conflict
            .as_ref()
            .map(|conflict| conflict.actual.as_deref())
    }

    fn from_edit_storage_error(error: SettingsStorageError) -> Self {
        match error.downcast::<Self>() {
            Ok(error) => *error,
            Err(error) => Self::new(error.to_string()),
        }
    }

    /// `error.message`。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl PartialEq for SettingsValueError {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

impl Eq for SettingsValueError {}

impl std::fmt::Display for SettingsValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SettingsValueError {}

/// `String(number)`（ECMAScript `Number::toString`；`NaN`/`Infinity` 有专门拼写）。
pub(crate) fn js_string_number(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "Infinity".to_string()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        kiana_json::js_num::format_js_number(value)
    }
}

/// `String(value)`（JSON 值版）。
fn js_string_value(value: &Value) -> String {
    kiana_json::js_string::js_string(Some(value))
}

/// `Math.floor`。
fn js_floor(value: f64) -> f64 {
    value.floor()
}

/// `Math.max`：任一参数为 `NaN` 时结果为 `NaN`（Rust 的 `f64::max` 会忽略 `NaN`）。
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min`：任一参数为 `NaN` 时结果为 `NaN`。
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

// ---------------------------------------------------------------------------
// 深度合并（deepMergeObjects / deepMergeSettings）
// ---------------------------------------------------------------------------

/// `deepMergeObjects` 的「可合并对象」判定：`typeof === "object" && !== null && !Array`。
fn is_mergeable_object(value: &Value) -> bool {
    value.is_object()
}

/// 两个普通 JSON 对象的递归合并：base 键序在前，override 新增键按遍历序追加，
/// 两边都是对象时递归，否则整体替换（数组也整体替换）。
fn merge_value_objects(
    base: &serde_json::Map<String, Value>,
    overrides: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut result = base.clone();
    for (key, override_value) in overrides {
        let merged = match (result.get(key), override_value) {
            (Some(base_value), override_value)
                if is_mergeable_object(base_value) && is_mergeable_object(override_value) =>
            {
                match (base_value, override_value) {
                    (Value::Object(base_object), Value::Object(override_object)) => {
                        Value::Object(merge_value_objects(base_object, override_object))
                    }
                    _ => override_value.clone(),
                }
            }
            _ => override_value.clone(),
        };
        result.insert(key.clone(), merged);
    }
    result
}

/// 设置对象的深度合并（每个参与嵌套合并的 `settings_object!` 结构体实现一次；
/// 输入/迁移用的 `SettingsInput`、`RetrySettingsInput`、`SkillsSettings` 与枚举载荷
/// `PackageSourceObject` 不实现）。
trait SettingsMerge: Clone {
    fn merge(base: &Self, over: &Self) -> Self;
}

/// 合并两侧的 `extra`：只处理**未知键**；已知键（含类型不符的原值）由字段分支完整处理。
/// 未知键按普通对象递归合并，其余情况 override 直接覆盖。
fn merge_extra_values(
    target: &mut IndexMap<String, Value>,
    overrides: &IndexMap<String, Value>,
    known_keys: &[&str],
) {
    for (key, value) in overrides {
        if known_keys.contains(&key.as_str()) {
            continue;
        }
        let merged = match (target.get(key), value) {
            (Some(Value::Object(base_object)), Value::Object(override_object)) => {
                Value::Object(merge_value_objects(base_object, override_object))
            }
            _ => value.clone(),
        };
        target.insert(key.clone(), merged);
    }
}

/// `deepMergeObjects` 对单个字段值的语义：双方都是可合并对象时逐键递归，否则 override 覆盖。
fn merge_json_value(base: Option<&Value>, overrides: &Value) -> Value {
    match (base, overrides) {
        (Some(Value::Object(base_object)), Value::Object(override_object)) => {
            Value::Object(merge_value_objects(base_object, override_object))
        }
        _ => overrides.clone(),
    }
}

/// 把合并后的原始 JSON 解析成类型化容器；失败时把原值放进 `extra`（getter 会回落读它）。
fn deserialize_merged<T: serde::de::DeserializeOwned>(
    merged: Value,
    key: &str,
    extra: &mut IndexMap<String, Value>,
) -> Option<T> {
    match serde_json::from_value::<T>(merged.clone()) {
        Ok(value) => Some(value),
        Err(_) => {
            extra.insert(key.to_string(), merged);
            None
        }
    }
}

// 合并宏按字段种类分派（`$kind` 由下面的 `impl_settings_merge!` 调用点给出）：
//
// - `(scalar)`：override 有类型化值则整体替换；没有时若 override 的 `extra` 保留了该键，
//   说明它在 override 层是 `null` 或类型不符，必须用原始值覆盖 base，并把 base 的类型化
//   值清成 `None`。
// - `(object T)` / `(record T)` / `(map T)`：尽量递归合并类型化值；只要一侧无法整体解析，
//   就退回原始 JSON 逐键合并再尝试反序列化，让合法条目不被另一侧的非法值吞掉。
// - `(raw_object)`：直接递归合并 JSON，保留非法值供 getter 诊断。
//
// 每个分支都同步维护 `extra`：类型化成功则删除同名原始值，失败则把合并后的原始 JSON
// 放回 `extra`。因此 `Settings::raw(key)`（类型化优先、其次 extra）始终返回合并后的当前
// 值，getter 的原始值回落才不会读到 base 的旧值。
macro_rules! impl_settings_merge {
    (
        $name:ident {
            $(
                $field:ident : $key:literal : $kind:tt
            ),* $(,)?
        }
    ) => {
        impl SettingsMerge for $name {
            fn merge(base: &Self, over: &Self) -> Self {
                let mut result = base.clone();
                $(
                    impl_settings_merge!(@field result, base, over, $field, $key, $kind);
                )*
                merge_extra_values(&mut result.extra, &over.extra, $name::known_keys());
                result
            }
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (scalar)) => {
        if let Some(value) = &$over.$field {
            $result.$field = Some(value.clone());
            $result.extra.shift_remove($key);
        } else if let Some(raw) = $over.extra.get($key) {
            // `null` / 类型不符的原始值整体覆盖（getter 读 `extra` 时按 JS 语义回落）。
            $result.$field = None;
            $result.extra.insert($key.to_string(), raw.clone());
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (raw_object)) => {
        if let Some(value) = $over.$field.as_ref().or_else(|| $over.extra.get($key)) {
            let base = $base.$field.as_ref().or_else(|| $base.extra.get($key));
            $result.$field = Some(merge_json_value(base, value));
            $result.extra.shift_remove($key);
        }
    };

    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (typed_json_object)) => {
        if let Some(over) = $over.raw($key) {
            let base = $base.raw($key);
            let merged = merge_json_value(base.as_ref(), &over);
            $result.$field = deserialize_merged(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };

    // 嵌套对象：两侧都能整体解析时逐字段合并；任一侧无法整体解析时退回原始 JSON 逐键
    // 合并（TS `deepMergeObjects` 只让真正非法的条目失去类型化表示，合法条目必须保留）。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (object $ty:ty)) => {
        match (&$over.$field, &$base.$field) {
            (Some(over_value), Some(base_value)) => {
                $result.$field = Some(<$ty as SettingsMerge>::merge(base_value, over_value));
                $result.extra.shift_remove($key);
            }
            (Some(over_value), None) => {
                if let Some(base_raw) = $base.extra.get($key) {
                    let over_raw = serde_json::to_value(over_value).unwrap_or(Value::Null);
                    let merged = merge_json_value(Some(base_raw), &over_raw);
                    $result.$field =
                        deserialize_merged::<$ty>(merged, $key, &mut $result.extra);
                    if $result.$field.is_some() {
                        $result.extra.shift_remove($key);
                    }
                } else {
                    $result.$field = Some(over_value.clone());
                    $result.extra.shift_remove($key);
                }
            }
            (None, _) => {
                if let Some(over_raw) = $over.extra.get($key) {
                    let base_raw = $base.raw($key);
                    let merged = merge_json_value(base_raw.as_ref(), over_raw);
                    $result.$field =
                        deserialize_merged::<$ty>(merged, $key, &mut $result.extra);
                    if $result.$field.is_some() {
                        $result.extra.shift_remove($key);
                    }
                }
            }
        }
    };

    // record（`IndexMap<String, 嵌套对象>`）：两侧都能整体解析时逐条目合并类型化值；
    // 任一侧整张 record 无法解析时退回原始 JSON 逐键合并，保留另一层的合法条目。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (record $ty:ty)) => {
        if let Some(over_map) = &$over.$field {
            if $base.$field.is_none() && $base.extra.contains_key($key) {
                let base_raw = $base.raw($key).unwrap_or(Value::Null);
                let over_raw = serde_json::to_value(over_map).unwrap_or(Value::Null);
                let merged = merge_json_value(Some(&base_raw), &over_raw);
                $result.$field =
                    deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
                if $result.$field.is_some() {
                    $result.extra.shift_remove($key);
                }
            } else {
                let mut merged = $base.$field.clone().unwrap_or_default();
                for (entry_key, value) in over_map {
                    let merged_value = match merged.get(entry_key) {
                        Some(base_value) => <$ty as SettingsMerge>::merge(base_value, value),
                        None => value.clone(),
                    };
                    merged.insert(entry_key.clone(), merged_value);
                }
                $result.$field = Some(merged);
                $result.extra.shift_remove($key);
            }
        } else if let Some(over_raw) = $over.extra.get($key) {
            let base_raw = $base.raw($key);
            let merged = merge_json_value(base_raw.as_ref(), over_raw);
            $result.$field =
                deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };

    // map（`IndexMap<String, 标量>`，如 modelThinkingLevels）：语义与 record 相同。
    (@field $result:ident, $base:ident, $over:ident, $field:ident, $key:literal, (map $ty:ty)) => {
        if let Some(over_map) = &$over.$field {
            if $base.$field.is_none() && $base.extra.contains_key($key) {
                let base_raw = $base.raw($key).unwrap_or(Value::Null);
                let over_raw = serde_json::to_value(over_map).unwrap_or(Value::Null);
                let merged = merge_json_value(Some(&base_raw), &over_raw);
                $result.$field =
                    deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
                if $result.$field.is_some() {
                    $result.extra.shift_remove($key);
                }
            } else {
                let mut merged = $base.$field.clone().unwrap_or_default();
                for (entry_key, value) in over_map {
                    merged.insert(entry_key.clone(), value.clone());
                }
                $result.$field = Some(merged);
                $result.extra.shift_remove($key);
            }
        } else if let Some(over_raw) = $over.extra.get($key) {
            let base_raw = $base.raw($key);
            let merged = merge_json_value(base_raw.as_ref(), over_raw);
            $result.$field =
                deserialize_merged::<IndexMap<String, $ty>>(merged, $key, &mut $result.extra);
            if $result.$field.is_some() {
                $result.extra.shift_remove($key);
            }
        }
    };
}

impl_settings_merge!(CompactionModelOverride {
    reserve_tokens: "reserveTokens": (scalar),
    keep_recent_tokens: "keepRecentTokens": (scalar),
});

impl_settings_merge!(CompactionSettings {
    enabled: "enabled": (scalar),
    reserve_tokens: "reserveTokens": (scalar),
    keep_recent_tokens: "keepRecentTokens": (scalar),
    model_overrides: "modelOverrides": (record CompactionModelOverride),
});

impl_settings_merge!(BranchSummarySettings {
    reserve_tokens: "reserveTokens": (scalar),
    skip_prompt: "skipPrompt": (scalar),
});

impl_settings_merge!(ProviderRetrySettings {
    timeout_ms: "timeoutMs": (scalar),
    max_retries: "maxRetries": (scalar),
    max_retry_delay_ms: "maxRetryDelayMs": (scalar),
});

impl_settings_merge!(RetrySettings {
    enabled: "enabled": (scalar),
    max_retries: "maxRetries": (scalar),
    base_delay_ms: "baseDelayMs": (scalar),
    max_agent_delay_ms: "maxAgentDelayMs": (scalar),
    provider: "provider": (object ProviderRetrySettings),
});

impl_settings_merge!(TerminalSettings {
    show_images: "showImages": (scalar),
    image_width_cells: "imageWidthCells": (scalar),
    clear_on_shrink: "clearOnShrink": (scalar),
    show_terminal_progress: "showTerminalProgress": (scalar),
    hyperlinks: "hyperlinks": (scalar),
    images: "images": (scalar),
    true_color: "trueColor": (scalar),
});

impl_settings_merge!(ImageSettings {
    auto_resize: "autoResize": (scalar),
    block_images: "blockImages": (scalar),
});

impl_settings_merge!(UiSettings {
    locale: "locale": (scalar),
    paste: "paste": (object PasteSettingsInput),
});

impl_settings_merge!(NotificationsSettings {
    enabled: "enabled": (scalar),
    osc9: "osc9": (scalar),
});

impl_settings_merge!(WorkbenchSettingsInput {
    enabled: "enabled": (scalar),
    readonly: "readonly": (scalar),
});

impl_settings_merge!(PasteSettingsInput {
    enabled: "enabled": (scalar),
    max_lines: "maxLines": (scalar),
    max_chars: "maxChars": (scalar),
});

impl_settings_merge!(DiffSettingsInput {
    syntax_highlight: "syntaxHighlight": (scalar),
    word_level: "wordLevel": (scalar),
    context_lines: "contextLines": (scalar),
    show_line_numbers: "showLineNumbers": (scalar),
});

impl_settings_merge!(StatusLineSettingsInput {
    kind: "type": (scalar),
    items: "items": (scalar),
    command: "command": (scalar),
    timeout_ms: "timeoutMs": (scalar),
    refresh_interval_ms: "refreshIntervalMs": (scalar),
    include_ops: "includeOps": (scalar),
});

impl_settings_merge!(TerminalTitleSettingsInput {
    enabled: "enabled": (scalar),
    template: "template": (scalar),
});

impl_settings_merge!(AccessibilitySettingsInput {
    linear_mode: "linearMode": (scalar),
});

impl_settings_merge!(ThinkingBudgetsSettings {
    minimal: "minimal": (scalar),
    low: "low": (scalar),
    medium: "medium": (scalar),
    high: "high": (scalar),
});

impl_settings_merge!(MarkdownSettings {
    code_block_indent: "codeBlockIndent": (scalar),
    mermaid: "mermaid": (scalar),
});

impl_settings_merge!(WarningSettings {
    anthropic_extra_usage: "anthropicExtraUsage": (scalar),
});

impl_settings_merge!(CodemodeSettings {
    mode: "mode": (scalar),
    inline_budget: "inlineBudget": (scalar),
});

impl_settings_merge!(CredentialsSettings {
    store: "store": (scalar),
});

impl_settings_merge!(HttpSettings {
    ca_file: "caFile": (scalar),
    client_cert: "clientCert": (scalar),
    client_key: "clientKey": (scalar),
    client_key_passphrase: "clientKeyPassphrase": (scalar),
});

impl_settings_merge!(Settings {
    schema: "$schema": (scalar),
    last_changelog_version: "lastChangelogVersion": (scalar),
    default_provider: "defaultProvider": (scalar),
    default_model: "defaultModel": (scalar),
    default_thinking_level: "defaultThinkingLevel": (scalar),
    model_thinking_levels: "modelThinkingLevels": (map ModelThinkingLevel),
    transport: "transport": (scalar),
    session_share_destination: "sessionShareDestination": (scalar),
    steering_mode: "steeringMode": (scalar),
    follow_up_mode: "followUpMode": (scalar),
    theme: "theme": (scalar),
    compaction: "compaction": (object CompactionSettings),
    branch_summary: "branchSummary": (object BranchSummarySettings),
    retry: "retry": (object RetrySettings),
    hide_thinking_block: "hideThinkingBlock": (scalar),
    show_cache_miss_notices: "showCacheMissNotices": (scalar),
    external_editor: "externalEditor": (scalar),
    shell_path: "shellPath": (scalar),
    quiet_startup: "quietStartup": (scalar),
    default_project_trust: "defaultProjectTrust": (scalar),
    shell_command_prefix: "shellCommandPrefix": (scalar),
    npm_command: "npmCommand": (scalar),
    collapse_changelog: "collapseChangelog": (scalar),
    enable_install_telemetry: "enableInstallTelemetry": (scalar),
    enable_analytics: "enableAnalytics": (scalar),
    tracking_id: "trackingId": (scalar),
    packages: "packages": (scalar),
    extensions: "extensions": (scalar),
    device_id: "deviceId": (scalar),
    skills: "skills": (scalar),
    prompts: "prompts": (scalar),
    themes: "themes": (scalar),
    enable_skill_commands: "enableSkillCommands": (scalar),
    terminal: "terminal": (object TerminalSettings),
    images: "images": (object ImageSettings),
    ui: "ui": (object UiSettings),
    notifications: "notifications": (object NotificationsSettings),
    workbench: "workbench": (object WorkbenchSettingsInput),
    diff: "diff": (object DiffSettingsInput),
    status_line: "statusLine": (object StatusLineSettingsInput),
    terminal_title: "terminalTitle": (object TerminalTitleSettingsInput),
    accessibility: "accessibility": (object AccessibilitySettingsInput),
    enabled_models: "enabledModels": (scalar),
    default_tools: "defaultTools": (scalar),
    double_escape_action: "doubleEscapeAction": (scalar),
    tree_filter_mode: "treeFilterMode": (scalar),
    thinking_budgets: "thinkingBudgets": (object ThinkingBudgetsSettings),
    editor_padding_x: "editorPaddingX": (scalar),
    output_pad: "outputPad": (scalar),
    autocomplete_max_visible: "autocompleteMaxVisible": (scalar),
    show_hardware_cursor: "showHardwareCursor": (scalar),
    markdown: "markdown": (object MarkdownSettings),
    warnings: "warnings": (object WarningSettings),
    codemode: "codemode": (object CodemodeSettings),
    session_dir: "sessionDir": (scalar),
    http_proxy: "httpProxy": (scalar),
    http_idle_timeout_ms: "httpIdleTimeoutMs": (scalar),
    http: "http": (object HttpSettings),
    credentials: "credentials": (object CredentialsSettings),
    cache_warming: "cacheWarming": (scalar),
    websocket_connect_timeout_ms: "websocketConnectTimeoutMs": (scalar),
    tui_mode: "tuiMode": (scalar),
    fullscreen_exit_output: "fullscreenExitOutput": (scalar),
    fullscreen_scrollbar: "fullscreenScrollbar": (scalar),
    fullscreen_copy_on_select: "fullscreenCopyOnSelect": (scalar),
    fullscreen_wheel_scroll_lines: "fullscreenWheelScrollLines": (scalar),
    shell: "shell": (raw_object),
    background: "background": (raw_object),
    disable_all_hooks: "disableAllHooks": (scalar),
    hooks_require_approval: "hooksRequireApproval": (scalar),
    hook_trust: "hookTrust": (scalar),
    sandbox: "sandbox": (scalar),
    fallback_models: "fallbackModels": (scalar),
    fast_mode: "fastMode": (scalar),
    fast_mode_per_session_opt_in: "fastModePerSessionOptIn": (scalar),
    text_verbosity: "textVerbosity": (scalar),
    always_thinking_enabled: "alwaysThinkingEnabled": (scalar),
    tools: "tools": (typed_json_object),
    web: "web": (typed_json_object),
    ide: "ide": (typed_json_object),
    git: "git": (typed_json_object),
    review: "review": (typed_json_object),
    session_retention: "sessionRetention": (typed_json_object),
    telemetry: "telemetry": (typed_json_object),
    updates: "updates": (typed_json_object),
});

/// `deepMergeSettings(base, overrides)`：project/overrides 优先，嵌套对象递归合并。
///
/// 合并语义：只有两侧都是 JSON 对象时才递归，数组、标量与 `null` 都整体替换。类型化字段
/// 的序列化顺序由 schema 结构体的声明顺序决定；`extra` 里的未知键保持 base 的插入顺序，
/// override 的新增键按遍历顺序追加。
///
/// `defaultTools` 不走上面的普通合并：它先取自 `raw("defaultTools")` 的原始值，交给
/// `tools::merge_default_tools_raw` 处理——纯 `+name` / `-name` 修饰符列表会追加到继承
/// 列表，其它值（含非法值）整体替换；合并结果能解析成 `Vec<String>` 才写回类型化字段，
/// 否则放进 `extra`。原因是 settings 文件内容未经校验，`defaultTools` 可能是无法解析成
/// `Vec<String>` 的任意 JSON（混合数组、字符串等，见 `tools::merge_default_tools_raw` 的
/// 文档说明）；这类值只存在于 `extra`，因此统一从 `raw("defaultTools")` 按 TS 的
/// `Array.isArray` / 全修饰符规则处理。
#[deprecated(note = "use ConfigLayers::resolve for effective settings")]
pub fn deep_merge_settings(base: &Settings, overrides: &Settings) -> Settings {
    let mut merged = SettingsMerge::merge(base, overrides);
    let base_tools = base.raw("defaultTools");
    let override_tools = overrides.raw("defaultTools");
    if let Some(default_tools) =
        tools::merge_default_tools_raw(base_tools.as_ref(), override_tools.as_ref())
    {
        match serde_json::from_value::<Vec<String>>(default_tools.clone()) {
            Ok(list) => {
                merged.default_tools = Some(list);
                merged.extra.shift_remove("defaultTools");
            }
            Err(_) => {
                merged.default_tools = None;
                merged
                    .extra
                    .insert("defaultTools".to_string(), default_tools);
            }
        }
    }
    merged
}

// ---------------------------------------------------------------------------
// 内部状态与持久化
// ---------------------------------------------------------------------------

/// 各作用域的文件与诊断路径。
///
/// `create*` 会填入真实路径；`from_storage*` 不知道后端对应哪个文件，两者都是 `None`，
/// 因此这些 manager 记录的错误条目 `SettingsError::path` 也为 `None`。
#[derive(Clone, Default)]
struct SettingsPaths {
    global: Option<PathBuf>,
    project: Option<PathBuf>,
    local: Option<PathBuf>,
    policy: Vec<(ConfigLayerSource, PathBuf)>,
    mdm_reader: Option<Arc<dyn managed_mdm::MdmPolicyReader>>,
}

impl SettingsPaths {
    fn for_files(cwd: &Path, global: PathBuf, project: PathBuf, paths: &ConfigPaths) -> Self {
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

    fn for_scope(&self, scope: SettingsScope) -> Option<&Path> {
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

    fn diagnostic_path(&self, scope: SettingsScope) -> Option<String> {
        self.for_scope(scope).map(|path| path.display().to_string())
    }
}

/// 支持显式注入的 User 文件路径。Project 复用标准后端。
struct ConfigPathSettingsStorage {
    user_path: PathBuf,
    project: FileSettingsStorage,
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

/// 内存迁移后的原始对象与类型化视图，以及读取时的内容供版本化写回使用。
struct ScopeSnapshot {
    raw: Value,
    typed: Settings,
    original_bytes: Option<Arc<[u8]>>,
    version: u64,
}

impl Default for ScopeSnapshot {
    fn default() -> Self {
        Self {
            raw: Value::Object(serde_json::Map::new()),
            typed: Settings::default(),
            original_bytes: None,
            version: 0,
        }
    }
}

impl ScopeSnapshot {
    fn from_raw(raw: Value, original_bytes: Vec<u8>) -> Result<Self, SettingsValueError> {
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

    fn check_version(&self) -> Result<(), SettingsValueError> {
        ensure_supported_version(self.version)
            .map_err(|error| SettingsValueError::new(error.to_string()))
    }

    fn with_edited_settings<'a>(
        &self,
        typed: Settings,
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
struct ManagerState {
    file_layers_revision: u64,
    global_settings: ScopeSnapshot,
    project_settings: ScopeSnapshot,
    layers: ConfigLayers,
    /// 保留解析失败的层栈，使运行时覆盖不能绕过策略版本或 schema 错误。
    unresolved_layers: Option<ConfigLayers>,
    resolved: Arc<MergedConfig>,
    resolve_error: Option<ConfigLayersError>,
    profile_selector: Option<ProfileSelector>,
    active_profile: Option<(String, ConfigLayerSource)>,
    legacy_overrides: bool,
    settings: OnceLock<Settings>,
    project_trusted: bool,
    pending_project_trust: Option<Arc<()>>,
    /// 本次编辑修改的全局顶层字段（JS `Set` 顺序）。
    modified_fields: IndexSet<String>,
    /// 本次编辑修改的全局嵌套字段。
    modified_nested_fields: IndexMap<String, IndexSet<String>>,
    /// 本次编辑修改的项目顶层字段。
    modified_project_fields: IndexSet<String>,
    /// 本次编辑修改的项目嵌套字段。
    modified_project_nested_fields: IndexMap<String, IndexSet<String>>,
    global_settings_load_error: Option<String>,
    project_settings_load_error: Option<String>,
    /// 管理员和 Local 层最近一次加载的错误，供启动诊断重复读取。
    layer_load_diagnostics: BTreeMap<ConfigLayerSource, String>,
    errors: Vec<SettingsError>,
    settings_paths: SettingsPaths,
}

struct EffectiveSettings {
    layers: ConfigLayers,
    resolved: MergedConfig,
    active_profile: Option<(String, ConfigLayerSource)>,
    profile_error: Option<ConfigLayersError>,
}

impl ManagerState {
    fn settings(&self) -> &Settings {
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
            settings
        })
    }

    /// 保留显式的 null，让对象读取方能据此诊断，并按“键是否存在”判断遮蔽。
    fn raw_object_setting(&self, key: &str) -> Option<Value> {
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

    fn rebuild_effective(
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

    fn prepare_effective(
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

    fn publish_effective(&mut self, effective: EffectiveSettings) {
        self.settings = OnceLock::new();
        self.resolved = Arc::new(effective.resolved);
        self.layers = effective.layers;
        self.unresolved_layers = None;
        self.active_profile = effective.active_profile;
        self.resolve_error = effective.profile_error;
    }

    fn check_project_write(&self, scope: SettingsScope) -> Result<(), SettingsValueError> {
        if matches!(scope, SettingsScope::Project | SettingsScope::Local) && !self.project_trusted {
            return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
        }
        Ok(())
    }

    fn check_resolve_error(&self) -> Result<(), SettingsValueError> {
        match &self.resolve_error {
            Some(error) => Err(SettingsValueError::new(error.to_string())),
            None => Ok(()),
        }
    }

    fn layers_for_update(&self) -> ConfigLayers {
        self.current_layers().clone()
    }

    fn current_layers(&self) -> &ConfigLayers {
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

    fn apply_file_layers(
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

    fn apply_storage_layer(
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

    fn apply_project_trust(&mut self, trusted: bool, project: ProjectLayersLoad) {
        self.project_trusted = trusted;
        self.modified_project_fields.clear();
        self.modified_project_nested_fields.clear();
        let mut layers = self.layers_for_update();
        self.apply_project_layers(&mut layers, project);
        self.publish_refreshed_layers(layers, true);
    }

    fn has_pending_project_trust(&self, request: &Arc<()>) -> bool {
        self.pending_project_trust
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, request))
    }

    fn apply_read_only_layer(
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

    fn publish_refreshed_layers(&mut self, mut layers: ConfigLayers, clear_legacy: bool) {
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

    fn publish_scope_edit(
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

type StorageLayerLoad = Result<Option<ScopeSnapshot>, SettingsValueError>;
type ReadOnlyLayerLoad = Result<Option<ConfigLayer>, LayerLoadError>;

struct GlobalLayersLoad {
    policy: Vec<(ConfigLayerSource, PathBuf, layers::PolicyLoad)>,
    user: StorageLayerLoad,
}

impl GlobalLayersLoad {
    fn read(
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

struct ProjectLayersLoad {
    project: StorageLayerLoad,
    local: ReadOnlyLayerLoad,
}

impl ProjectLayersLoad {
    fn untrusted() -> Self {
        Self {
            project: Ok(None),
            local: Ok(None),
        }
    }

    fn read(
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

fn file_layer_settings_error(scope: SettingsScope, load_error: LayerLoadError) -> SettingsError {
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

/// 所有 `SettingsManager` 克隆共享的存储和设置状态。
struct Shared {
    storage: Arc<dyn SettingsStorage>,
    agent_dir: PathBuf,
    watch_source: Option<SettingsWatchSource>,
    audit_actor: Option<&'static str>,
    state: RwLock<ManagerState>,
    load_policy: SettingsLoadPolicy,
}

impl Shared {
    fn check_writable(&self) -> Result<(), SettingsValueError> {
        if self.load_policy.read_only {
            return Err(SettingsValueError::new(READ_ONLY_SETTINGS_MESSAGE));
        }
        Ok(())
    }

    fn commit_permissions(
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
    fn persist_scope_edit(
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

    fn backup_before_shell_migration(&self, scope: SettingsScope) {
        if let Err(error) = self.storage.backup_before_shell_migration(scope) {
            crate::logging::log(
                crate::logging::LogLevel::Warn,
                "settings",
                &format!("Failed to back up {scope} settings before shell migration: {error}"),
            );
        }
    }
}

fn has_shell_aliases(value: &Value) -> bool {
    value.get("shellPath").is_some() || value.get("shellCommandPrefix").is_some()
}

/// `{...value}`（JS 对象展开）：对象原样；数组展开成下标键；字符串按索引展开成字符
/// （JS 的 String 对象每个 UTF-16 code unit 是一个索引属性；这里按 Unicode 码点近似，
/// 非 BMP 字符在 JS 里是两个代理半区，无法用 UTF-8 字符串表示）；其它类型得到空对象。
///
/// 两个调用点都依赖这一语义：`persist_scoped_settings` 用它合并嵌套字段
/// （TS `{...currentFileSettings[field]}`），`try_load_from_storage` 用它把顶层数组变成
/// 下标键对象。
fn spread_object(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(object) => object,
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item))
            .collect(),
        Value::String(text) => text
            .chars()
            .enumerate()
            .map(|(index, character)| (index.to_string(), Value::String(character.to_string())))
            .collect(),
        _ => serde_json::Map::new(),
    }
}

/// 追加一条错误（保持产生顺序）；路径取构造时记录的诊断路径（`fromStorage` 为 `None`）。
fn record_error_locked(state: &mut ManagerState, scope: SettingsScope, message: &str) {
    let path = state.settings_paths.diagnostic_path(scope);
    state.errors.push(SettingsError {
        scope,
        path,
        error: message.to_string(),
    });
}

fn record_resolve_error_locked(state: &mut ManagerState, message: &str) {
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

fn record_global_edit_error_locked(state: &mut ManagerState, error: &SettingsValueError) {
    if state.global_settings.check_version().is_ok() && state.resolve_error.is_some() {
        record_resolve_error_locked(state, error.message());
    } else {
        record_error_locked(state, SettingsScope::Global, error.message());
    }
}

/// 记录「本会话改过这个全局字段」；嵌套 setter 额外记录具体子键。
///
/// 顶层集合用 `IndexSet`，因为写盘时新增键按它的插入顺序追加（对应 TS `Set` 的迭代序）。
fn mark_modified(state: &mut ManagerState, field: &str, nested_key: Option<&str>) {
    state.modified_fields.insert(field.to_string());
    if let Some(nested_key) = nested_key {
        state
            .modified_nested_fields
            .entry(field.to_string())
            .or_default()
            .insert(nested_key.to_string());
    }
}

fn set_shell_member(state: &mut ManagerState, key: &str, value: Option<Value>) {
    let settings = &mut state.global_settings.typed;
    let extra = settings.extra.shift_remove("shell");
    let mut shell = match settings.shell.take().or(extra) {
        Some(Value::Object(shell)) => shell,
        _ => serde_json::Map::new(),
    };
    if let Some(value) = value {
        shell.insert(key.to_string(), value);
    } else {
        shell.shift_remove(key);
    }
    settings.shell = (!shell.is_empty()).then_some(Value::Object(shell));
    mark_modified(state, "shell", Some(key));
}

/// `mark_modified` 的项目作用域版本（两套集合互不影响）。
fn mark_project_modified(state: &mut ManagerState, field: &str, nested_key: Option<&str>) {
    state.modified_project_fields.insert(field.to_string());
    if let Some(nested_key) = nested_key {
        state
            .modified_project_nested_fields
            .entry(field.to_string())
            .or_default()
            .insert(nested_key.to_string());
    }
}

fn invalid_setting_error(setting_name: &str, value: &str) -> SettingsValueError {
    SettingsValueError::new(format!("Invalid {setting_name} setting: {value}"))
}

fn legacy_overrides_value(overrides: &Settings) -> Value {
    let mut value = serde_json::to_value(overrides).expect("Settings serialize to a JSON object");
    let Some(compaction) = &overrides.compaction else {
        return value;
    };

    // 旧式内存 API 可以传入 JSON 无法表示的数值。保留诊断值，供现有 token 校验报告。
    let preserve_tokens = |object: &mut Value, reserve: Option<f64>, recent: Option<f64>| {
        for (key, token) in [("reserveTokens", reserve), ("keepRecentTokens", recent)] {
            if let Some(token) = token.filter(|token| !token.is_finite()) {
                object[key] = Value::String(js_string_number(token));
            }
        }
    };
    let object = &mut value["compaction"];
    preserve_tokens(
        object,
        compaction.reserve_tokens,
        compaction.keep_recent_tokens,
    );
    if let Some(model_overrides) = &compaction.model_overrides {
        for (key, entry) in model_overrides {
            preserve_tokens(
                &mut object["modelOverrides"][key],
                entry.reserve_tokens,
                entry.keep_recent_tokens,
            );
        }
    }
    value
}

// ---------------------------------------------------------------------------
// SettingsManager
// ---------------------------------------------------------------------------

/// `SettingsManager` 的克隆共享存储和内存快照。写入在发布新快照前完成。
///
/// 只读策略下，返回 `Result` 的持久化方法会报错，其余持久化方法保留当前设置。
#[derive(Clone)]
pub struct SettingsManager {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for SettingsManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SettingsManager")
            .finish_non_exhaustive()
    }
}

impl SettingsManager {
    // -- 构造 ---------------------------------------------------------------

    /// `SettingsManager.create(cwd, agentDir)`：从文件加载（默认信任项目）。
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
            Some(ACTOR_CLI),
            Some(watch_source),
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
            Some(ACTOR_CLI),
            Some(watch_source),
        )
    }

    /// `SettingsManager.fromStorage(storage)`：任意后端，默认信任项目。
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
            None,
            None,
        )
    }

    /// 所有构造函数的公共路径，按优先级加载并合并设置层，记录初始错误。
    fn from_storage_with_paths(
        storage: Arc<dyn SettingsStorage>,
        options: SettingsManagerCreateOptions,
        settings_paths: SettingsPaths,
        policy: SettingsLoadPolicy,
        agent_dir: PathBuf,
        audit_actor: Option<&'static str>,
        watch_source: Option<SettingsWatchSource>,
    ) -> Self {
        let project_trusted = options.project_trusted.unwrap_or(true);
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
        let cwd = watch_source.as_ref().map_or_else(
            || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            |source| source.cwd.clone(),
        );
        let layers = ConfigLayers::for_settings_manager(cwd, agent_dir.clone())
            .with_layer(ConfigLayer::new(
                ConfigLayerSource::Builtin,
                SETTINGS_DEFAULTS.builtin_value(),
            ))
            .with_env_defaults(&EnvSnapshot::from_process());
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
        Self::from_storage_with_options(storage, options)
    }

    /// 文件后端的监听目标；内存后端返回 `None`。
    pub fn watch_source(&self) -> Option<SettingsWatchSource> {
        self.shared.watch_source.clone()
    }

    /// 设置管理器自己的 agent dir（配置审计与 watcher 心跳所在目录）。
    pub fn agent_dir(&self) -> PathBuf {
        self.shared.agent_dir.clone()
    }

    // -- 读 ----------------------------------------------------------------

    /// 取状态读锁；锁中毒时继续使用内部值（持锁线程 panic 不应让后续调用全部失败）。
    fn read_state(&self) -> RwLockReadGuard<'_, ManagerState> {
        self.shared
            .state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 取状态写锁；中毒处理同 `read_state`。
    fn write_state(&self) -> RwLockWriteGuard<'_, ManagerState> {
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

    /// Read the effective workbench mode. Read-only applies only to an enabled workbench.
    pub fn get_workbench_settings(&self) -> WorkbenchSettings {
        self.with_settings(|settings| {
            let Some(input) = &settings.workbench else {
                return WorkbenchSettings::default();
            };
            let enabled = input.enabled.unwrap_or_default();
            WorkbenchSettings {
                enabled,
                readonly: enabled && input.readonly.unwrap_or_default(),
            }
        })
    }

    /// Read paste folding settings with validated thresholds.
    pub fn get_paste_settings(&self) -> PasteSettings {
        self.get_paste_settings_with_diagnostics().0
    }

    /// Read paste folding settings and any warnings from the same settings snapshot.
    pub fn get_paste_settings_with_diagnostics(&self) -> (PasteSettings, Vec<SettingsDiagnostic>) {
        self.with_settings(|settings| {
            let mut effective = PasteSettings::default();
            let mut diagnostics = Vec::new();
            if let Some(input) = settings.ui.as_ref().and_then(|ui| ui.paste.as_ref()) {
                effective.enabled = input.enabled.unwrap_or(effective.enabled);
                effective.max_lines = bounded_setting_integer(
                    input.raw("maxLines").as_ref(),
                    "ui.paste.maxLines",
                    effective.max_lines,
                    1,
                    u64::MAX,
                    &mut diagnostics,
                );
                effective.max_chars = bounded_setting_integer(
                    input.raw("maxChars").as_ref(),
                    "ui.paste.maxChars",
                    effective.max_chars,
                    1,
                    u64::MAX,
                    &mut diagnostics,
                );
            }
            (effective, diagnostics)
        })
    }

    /// Read effective diff rendering settings.
    pub fn get_diff_settings(&self) -> DiffSettings {
        self.with_settings(|settings| {
            let mut effective = DiffSettings::default();
            if let Some(input) = &settings.diff {
                effective.syntax_highlight =
                    input.syntax_highlight.unwrap_or(effective.syntax_highlight);
                effective.word_level = input.word_level.unwrap_or(effective.word_level);
                effective.context_lines = input.context_lines.unwrap_or(effective.context_lines);
                effective.show_line_numbers = input
                    .show_line_numbers
                    .unwrap_or(effective.show_line_numbers);
            }
            effective
        })
    }

    /// Read effective status line settings with a validated command timeout.
    pub fn get_status_line_settings(&self) -> StatusLineSettings {
        self.get_status_line_settings_with_diagnostics().0
    }

    /// Read status line settings and any warnings from the same settings snapshot.
    pub fn get_status_line_settings_with_diagnostics(
        &self,
    ) -> (StatusLineSettings, Vec<SettingsDiagnostic>) {
        self.with_settings(|settings| {
            let mut effective = StatusLineSettings::default();
            let mut diagnostics = Vec::new();
            if let Some(input) = &settings.status_line {
                effective.command.clone_from(&input.command);
                effective.kind = input.kind.unwrap_or(effective.kind);
                effective.items = input.items.clone().unwrap_or_default();
                effective.timeout_ms = bounded_setting_integer(
                    input.raw("timeoutMs").as_ref(),
                    "statusLine.timeoutMs",
                    effective.timeout_ms,
                    100,
                    30_000,
                    &mut diagnostics,
                );
                effective.refresh_interval_ms = input
                    .refresh_interval_ms
                    .unwrap_or(effective.refresh_interval_ms);
                effective.include_ops = input.include_ops.unwrap_or(effective.include_ops);
            }
            (effective, diagnostics)
        })
    }

    /// Read the effective terminal title switch and template.
    pub fn get_terminal_title_settings(&self) -> TerminalTitleSettings {
        self.with_settings(|settings| {
            let mut effective = TerminalTitleSettings::default();
            if let Some(input) = &settings.terminal_title {
                effective.enabled = input.enabled.unwrap_or(effective.enabled);
                if let Some(template) = &input.template {
                    effective.template.clone_from(template);
                }
            }
            effective
        })
    }

    /// Read effective accessibility settings, including the process override.
    pub fn get_accessibility_settings(&self) -> AccessibilitySettings {
        self.get_accessibility_settings_with_env(std::env::var("KIANA_A11Y").ok().as_deref())
    }

    /// Apply an explicit `KIANA_A11Y` value, or use settings when the variable is absent.
    pub fn get_accessibility_settings_with_env(
        &self,
        value: Option<&str>,
    ) -> AccessibilitySettings {
        let linear_mode = match value {
            Some(value) => {
                value == "1"
                    || value.eq_ignore_ascii_case("true")
                    || value.eq_ignore_ascii_case("yes")
            }
            None => self.with_settings(|settings| {
                settings
                    .accessibility
                    .as_ref()
                    .and_then(|input| input.linear_mode)
                    .unwrap_or_default()
            }),
        };
        AccessibilitySettings { linear_mode }
    }

    /// Read the effective session retention settings with defaults applied.
    pub fn get_session_retention_settings(&self) -> SessionRetentionSettings {
        self.with_settings(|settings| settings.session_retention.clone().unwrap_or_default())
    }

    /// Read the merged telemetry overrides.
    pub fn get_telemetry_settings(&self) -> TelemetrySettingsInput {
        self.with_settings(|settings| settings.telemetry.clone().unwrap_or_default())
    }

    /// Read the merged update overrides.
    pub fn get_updates_settings(&self) -> UpdatesSettingsInput {
        self.with_settings(|settings| settings.updates.clone().unwrap_or_default())
    }

    /// Read the effective sandbox settings with validation and defaults applied.
    pub fn get_sandbox_settings(&self) -> SandboxSettings {
        self.get_sandbox_settings_with_diagnostics().0
    }

    /// Read the sandbox settings and their diagnostics from the same merged snapshot.
    pub fn get_sandbox_settings_with_diagnostics(
        &self,
    ) -> (SandboxSettings, Vec<SettingsDiagnostic>) {
        let resolved = self.resolved();
        parse_sandbox_value(resolved.value().get("sandbox"))
    }

    /// 读取含默认值且经过路径校验的有效计划设置。
    pub fn get_planning_settings(&self) -> PlanningSettings {
        let state = self.read_state();
        let directory = state
            .resolved
            .plans_directory()
            .map_or_else(|| self.shared.agent_dir.join("plans"), Path::to_path_buf);
        state
            .settings()
            .planning
            .clone()
            .unwrap_or_default()
            .resolve(directory)
    }

    /// 读取已应用默认值的 IDE 设置。
    pub fn get_ide_settings(&self) -> IdeSettings {
        self.with_settings(|settings| settings.ide.clone().unwrap_or_default().into())
    }

    /// 读取已应用默认值的 Git 设置。
    pub fn get_git_settings(&self) -> GitSettings {
        self.with_settings(|settings| settings.git.clone().unwrap_or_default().into())
    }

    /// 读取已应用默认值的审查设置。
    pub fn get_review_settings(&self) -> ReviewSettings {
        self.with_settings(|settings| settings.review.clone().unwrap_or_default().into())
    }

    /// `getGlobalSettings()`。
    pub fn get_global_settings(&self) -> Settings {
        self.read_state().global_settings.typed.clone()
    }

    /// `getProjectSettings()`。
    pub fn get_project_settings(&self) -> Settings {
        self.read_state().project_settings.typed.clone()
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

    /// 从同一快照读取运行时覆盖层和选中 profile 的来源，沿用排除旧式覆盖的规则。
    pub fn session_overrides_with_profile(
        &self,
    ) -> (Vec<ConfigLayer>, Option<(String, ConfigLayerSource)>) {
        let state = self.read_state();
        let layers = state
            .layers
            .layers()
            .iter()
            .filter(|layer| match layer.source {
                ConfigLayerSource::CliFlag => !state.legacy_overrides,
                ConfigLayerSource::Profile | ConfigLayerSource::Session => true,
                _ => false,
            })
            .cloned()
            .collect();
        (layers, state.active_profile.clone())
    }

    /// 最近一次层栈解析错误。返回读锁内取得的副本。
    pub fn resolve_error(&self) -> Option<ConfigLayersError> {
        self.read_state().resolve_error.clone()
    }

    /// The configured selector, even if its profile is currently unavailable.
    pub fn profile_selector(&self) -> Option<ProfileSelector> {
        self.read_state().profile_selector.clone()
    }

    /// The active profile name and the source of its definition.
    pub fn active_profile(&self) -> Option<(String, ConfigLayerSource)> {
        self.read_state().active_profile.clone()
    }

    /// The fatal error from resolving the current selector, if any.
    pub fn profile_error(&self) -> Option<ProfileError> {
        match self.resolve_error() {
            Some(ConfigLayersError::Profile(error)) => Some(error),
            _ => None,
        }
    }

    /// The warning for an unavailable profile selected through `KIANA_PROFILE`.
    pub fn profile_warning(&self) -> Option<String> {
        self.read_state()
            .resolved
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.kind == strict::StrictDiagnosticKind::UnknownProfile)
            .map(|diagnostic| diagnostic.message.clone())
    }

    /// `isProjectTrusted()`。
    pub fn is_project_trusted(&self) -> bool {
        self.read_state().project_trusted
    }

    // -- 重载 / 覆盖 / 错误 -------------------------------------------------

    /// 应用一次外部配置变更：Project/Local 层在项目未受信时跳过并写审计，否则重载。
    ///
    /// hooks 的准入由会话层在调用本方法之前完成；本方法只负责信任门与重载。
    pub async fn apply_external_change(
        &self,
        change: &watch::ConfigChange,
    ) -> watch::ConfigChangeOutcome {
        let untrusted_project = matches!(
            change.scope,
            ConfigLayerSource::Project | ConfigLayerSource::Local
        ) && !self.is_project_trusted();
        if untrusted_project {
            let reason = "project settings changed but the project is not trusted".to_string();
            let entry = audit::ConfigAuditEntry::new(
                audit::ACTOR_SESSION,
                audit::AuditAction::Skipped,
                Some(change.scope.as_str().to_string()),
                audit::AuditResult::Skipped,
            )
            .with_file(Some(change.file.display().to_string()))
            .with_detail(serde_json::json!({ "reason": reason.clone() }));
            let audit_warning = audit::append(&self.shared.agent_dir, &entry)
                .err()
                .map(|error| error.to_string());
            return watch::ConfigChangeOutcome {
                change: change.clone(),
                applied: false,
                block_reason: Some(reason),
                audit_warning,
            };
        }
        self.reload().await;
        watch::ConfigChangeOutcome {
            change: change.clone(),
            applied: true,
            block_reason: None,
            audit_warning: None,
        }
    }

    /// 按优先级重新读取文件层。加载失败时保留该层上一次的值并记录错误。
    pub async fn reload(&self) {
        let paths = self.read_state().settings_paths.clone();
        let policy = self.load_policy();
        loop {
            // 发布前检查修订号，避免读取过程中出现的编辑被较早的结果覆盖。
            let revision = self.read_state().file_layers_revision;

            let global = GlobalLayersLoad::read(&*self.shared.storage, &paths, policy);
            let project_trusted = {
                let state = self.read_state();
                if state.file_layers_revision != revision {
                    continue;
                }
                state.project_trusted
            };
            let project = ProjectLayersLoad::read(
                &*self.shared.storage,
                &paths,
                project_trusted && !policy.skip_user_project_local,
                || self.read_state().file_layers_revision == revision,
            );

            let mut state = self.write_state();
            if state.file_layers_revision != revision {
                continue;
            }
            state.modified_fields.clear();
            state.modified_nested_fields.clear();
            state.modified_project_fields.clear();
            state.modified_project_nested_fields.clear();
            state.apply_file_layers(global, project, true);
            return;
        }
    }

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

    /// 替换命令行层的旧式覆盖。随下一次作用域变更或重载清除。
    pub fn apply_overrides(&self, overrides: Settings) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            Some(legacy_overrides_value(&overrides)),
            true,
        );
    }

    /// 设置本次运行的命令行覆盖对象。重复调用会替换同一层。
    pub fn set_cli_overrides(&self, value: Value) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            Some(value),
            false,
        );
    }

    /// Select or clear the profile overlay for this manager.
    pub fn set_profile_selector(&self, selector: Option<ProfileSelector>) {
        let mut state = self.write_state();
        state.profile_selector = selector;
        let layers = state.layers_for_update();
        if let Err(error) = state.rebuild_effective(layers, || Ok(())) {
            record_resolve_error_locked(&mut state, error.message());
        }
    }

    /// 清除命令行覆盖层并重算有效配置。
    pub fn clear_cli_overrides(&self) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::CliFlag,
            None,
            false,
        );
    }

    /// 设置当前会话的覆盖对象。重复调用会替换同一层。
    pub fn push_session_layer(&self, value: Value) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::Session,
            Some(value),
            false,
        );
    }

    /// 清除会话覆盖层并重算有效配置。
    pub fn clear_session_layers(&self) {
        Self::update_override_locked(
            &mut self.write_state(),
            ConfigLayerSource::Session,
            None,
            false,
        );
    }

    fn update_override_locked(
        state: &mut ManagerState,
        source: ConfigLayerSource,
        value: Option<Value>,
        legacy: bool,
    ) {
        let mut layers = state.layers_for_update();
        if let Some(value) = value {
            layers.replace_layer(ConfigLayer::new(source, value));
        } else {
            layers.remove_source(source);
        }
        match state.rebuild_effective(layers, || Ok(())) {
            Ok(()) if source == ConfigLayerSource::CliFlag => state.legacy_overrides = legacy,
            Ok(()) => {}
            Err(error) => record_resolve_error_locked(state, error.message()),
        }
    }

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

    // -- 写盘内部 -----------------------------------------------------------

    /// 在同一次状态更新中修改候选值、写回已变更字段并发布快照。
    fn mutate_global_and_save(&self, apply: impl FnOnce(&mut ManagerState)) {
        self.mutate_global_and_save_if(|state| {
            apply(state);
            true
        });
    }

    /// [`Self::mutate_global_and_save`] 的条件版本：闭包返回 `false` 表示不写盘
    /// （对应 TS 里提前 `return`、没有调用 `save()` 的分支）。
    fn mutate_global_and_save_if(&self, apply: impl FnOnce(&mut ManagerState) -> bool) -> bool {
        if self.load_policy().read_only {
            return false;
        }
        let mut state = self.write_state();
        match self.mutate_global_locked(&mut state, apply) {
            Ok(should_write) => should_write,
            Err(error) => {
                record_global_edit_error_locked(&mut state, &error);
                false
            }
        }
    }

    fn mutate_global_locked(
        &self,
        state: &mut ManagerState,
        apply: impl FnOnce(&mut ManagerState) -> bool,
    ) -> Result<bool, SettingsValueError> {
        self.shared.check_writable()?;
        state.global_settings.check_version()?;
        state.check_resolve_error()?;
        let previous = state.global_settings.typed.clone();
        let previous_fields = state.modified_fields.clone();
        let previous_nested = state.modified_nested_fields.clone();
        if !apply(state) {
            return Ok(false);
        }
        let next = std::mem::replace(&mut state.global_settings.typed, previous);
        let snapshot = state
            .global_settings
            .with_edited_settings(next, state.modified_fields.iter().map(String::as_str));
        if let Err(error) = self
            .shared
            .persist_scope_edit(state, SettingsScope::Global, snapshot)
        {
            state.modified_fields = previous_fields;
            state.modified_nested_fields = previous_nested;
            return Err(error);
        }
        if state.global_settings_load_error.is_none() {
            state.modified_fields.clear();
            state.modified_nested_fields.clear();
        }
        Ok(true)
    }

    /// 嵌套 setter 的原子版本：在写锁内先按 JS 严格模式检查父值是否可赋值，再改内存、
    /// 标记修改，写盘成功后发布快照。
    ///
    /// TS 里父值是 数字/字符串/布尔 时，`settings[parent][property] = …` 会同步抛
    /// `TypeError`，因此 setter 在调用方观察到的结果是一条错误（这里用
    /// [`SettingsValueError`] 表达），且内存与磁盘都不变。
    fn mutate_global_nested_and_save(
        &self,
        parent_key: &str,
        property_key: &str,
        nullish_replace: bool,
        apply: impl FnOnce(&mut ManagerState),
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        state.global_settings.check_version()?;
        if let Some(error) = nested_parent_assignment_error(
            &state.global_settings.typed,
            parent_key,
            property_key,
            nullish_replace,
        ) {
            return Err(error);
        }

        self.mutate_global_locked(&mut state, |state| {
            apply(state);
            true
        })
        .map(|_| ())
    }

    /// `saveProjectSettings(settings)` + `updateProjectSettings(field, update)` 的原子版本。
    ///
    /// 写锁保护信任检查与候选快照的提交。这里只标记顶层字段，因为 `update` 会替换整个字段。
    ///
    /// 以下情况返回 `Err`：
    /// - 设置为只读；
    /// - 项目未受信（[`PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]）；
    /// - 项目 settings 文件加载失败（损坏 JSON 等）。此时磁盘上的文件不可解析，写回会
    ///   覆盖用户内容，所以**不写盘、也不更新内存**，并把错误交给调用方。静默返回
    ///   `Ok` 会让「总是允许（项目）」报告成功但重启后规则消失。
    fn mutate_project_and_save(
        &self,
        field: &str,
        update: impl FnOnce(&mut Settings),
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        if !state.project_trusted {
            return Err(SettingsValueError::new(PROJECT_NOT_TRUSTED_WRITE_MESSAGE));
        }
        state.project_settings.check_version()?;
        state.check_resolve_error()?;
        if let Some(error) = &state.project_settings_load_error {
            return Err(SettingsValueError::new(format!(
                "Cannot save project settings because the project settings file failed to load: {error}"
            )));
        }
        let mut project_settings = state.project_settings.typed.clone();
        update(&mut project_settings);
        let snapshot = state
            .project_settings
            .with_edited_settings(project_settings, [field]);
        mark_project_modified(&mut state, field, None);
        let result = self
            .shared
            .persist_scope_edit(&mut state, SettingsScope::Project, snapshot);
        state.modified_project_fields.clear();
        state.modified_project_nested_fields.clear();
        result
    }

    /// `setProjectTrusted(trusted)`：切换项目信任状态并同步 Project 与 Local。
    ///
    /// - 值未变化时是空操作（不重载文件、不产生错误）。
    /// - 变为不可信：丢弃内存中的项目设置（置空对象）、清空项目 modified 标记与加载错误，
    ///   不记错误；之后项目写 setter 返回 [`PROJECT_NOT_TRUSTED_WRITE_MESSAGE`]。
    /// - 变为可信：策略允许时加载 Project 与 Local，逐层记录加载错误。
    pub fn set_project_trusted(&self, trusted: bool) {
        let (paths, request) = {
            let mut state = self.write_state();
            if !trusted {
                state.pending_project_trust = None;
                if state.project_trusted {
                    state.apply_project_trust(false, ProjectLayersLoad::untrusted());
                }
                return;
            }
            if state.project_trusted {
                return;
            }
            // Revocation invalidates the token even before a pending grant has been published.
            let request = state
                .pending_project_trust
                .get_or_insert_with(|| Arc::new(()))
                .clone();
            (state.settings_paths.clone(), request)
        };
        let project = ProjectLayersLoad::read(
            &*self.shared.storage,
            &paths,
            !self.load_policy().skip_user_project_local,
            || self.read_state().has_pending_project_trust(&request),
        );

        let mut state = self.write_state();
        if state.has_pending_project_trust(&request) {
            state.pending_project_trust = None;
            state.apply_project_trust(true, project);
        }
    }

    // -- changelog / 会话目录 / 默认模型 ------------------------------------

    /// `getLastChangelogVersion()`。
    pub fn get_last_changelog_version(&self) -> Option<String> {
        self.with_settings(|settings| settings.last_changelog_version.clone())
    }

    /// `setLastChangelogVersion(version)`。
    pub fn set_last_changelog_version(&self, version: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.last_changelog_version = Some(version);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("lastChangelogVersion");
            mark_modified(state, "lastChangelogVersion", None);
        });
    }

    /// `getSessionDir()`：非空值经 `normalizePath`（展开 `~`）。
    pub fn get_session_dir(&self) -> Option<String> {
        let session_dir = self.with_settings(|settings| settings.session_dir.clone());
        match session_dir {
            Some(value) if !value.is_empty() => {
                Some(normalize_path(&value, &PathInputOptions::default()))
            }
            other => other,
        }
    }

    /// `getDefaultProvider()`。
    pub fn get_default_provider(&self) -> Option<String> {
        self.with_settings(|settings| settings.default_provider.clone())
    }

    /// `getDefaultModel()`。
    pub fn get_default_model(&self) -> Option<String> {
        self.with_settings(|settings| settings.default_model.clone())
    }

    /// `setDefaultProvider(provider)`。
    pub fn set_default_provider(&self, provider: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_provider = Some(provider);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultProvider");
            mark_modified(state, "defaultProvider", None);
        });
    }

    /// `setDefaultModel(modelId)`。
    pub fn set_default_model(&self, model_id: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_model = Some(model_id);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultModel");
            mark_modified(state, "defaultModel", None);
        });
    }

    /// `setDefaultModelAndProvider(provider, modelId)`。
    pub fn set_default_model_and_provider(&self, provider: String, model_id: String) {
        self.mutate_global_and_save(|state| {
            Self::assign_default_model_and_provider(
                &mut state.global_settings.typed,
                provider,
                model_id,
            );
            mark_modified(state, "defaultProvider", None);
            mark_modified(state, "defaultModel", None);
        });
    }

    /// Save the default model and its effort together. Use project settings when the project
    /// already overrides the model or the selected model's effort.
    pub fn set_default_model_with_thinking(
        &self,
        provider: String,
        model_id: String,
        level: ModelThinkingLevel,
    ) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let key = format!("{provider}/{model_id}");
        {
            let mut state = self.write_state();
            state.check_resolve_error()?;
            let project = &state.project_settings.typed;
            let project_overrides = state.project_trusted
                && (project.raw("defaultProvider").is_some()
                    || project.raw("defaultModel").is_some()
                    || project.raw("modelThinkingLevels").is_some_and(|levels| {
                        levels
                            .as_object()
                            .is_none_or(|levels| levels.contains_key(&key))
                    }));
            let (settings, load_error) = if project_overrides {
                (&state.project_settings, &state.project_settings_load_error)
            } else {
                (&state.global_settings, &state.global_settings_load_error)
            };
            settings.check_version()?;
            if let Some(error) = load_error {
                return Err(SettingsValueError::new(format!(
                    "Cannot save model defaults because the settings file failed to load: {error}"
                )));
            }
            if let Some(error) =
                nested_parent_assignment_error(&settings.typed, "modelThinkingLevels", &key, false)
            {
                return Err(error);
            }
            if matches!(
                settings.typed.extra.get("modelThinkingLevels"),
                Some(Value::Array(_))
            ) {
                return Err(SettingsValueError::new(
                    "modelThinkingLevels must be an object",
                ));
            }

            let mut next = settings.typed.clone();
            Self::assign_model_thinking_level(&mut next, key.clone(), level);
            Self::assign_default_model_and_provider(&mut next, provider, model_id);
            let snapshot = settings.with_edited_settings(
                next,
                ["defaultProvider", "defaultModel", "modelThinkingLevels"],
            );
            let scope = if project_overrides {
                SettingsScope::Project
            } else {
                SettingsScope::Global
            };
            if project_overrides {
                mark_project_modified(&mut state, "defaultProvider", None);
                mark_project_modified(&mut state, "defaultModel", None);
                mark_project_modified(&mut state, "modelThinkingLevels", Some(&key));
            } else {
                mark_modified(&mut state, "defaultProvider", None);
                mark_modified(&mut state, "defaultModel", None);
                mark_modified(&mut state, "modelThinkingLevels", Some(&key));
            }
            let result = self.shared.persist_scope_edit(&mut state, scope, snapshot);
            if project_overrides {
                state.modified_project_fields.clear();
                state.modified_project_nested_fields.clear();
            } else {
                state.modified_fields.clear();
                state.modified_nested_fields.clear();
            }
            result
        }
    }

    fn assign_default_model_and_provider(
        settings: &mut Settings,
        provider: String,
        model_id: String,
    ) {
        settings.default_provider = Some(provider);
        settings.extra.shift_remove("defaultProvider");
        settings.default_model = Some(model_id);
        settings.extra.shift_remove("defaultModel");
    }

    // -- steering / follow-up ----------------------------------------------

    /// `getSteeringMode()`。
    pub fn get_steering_mode(&self) -> SteeringMode {
        self.with_settings(|settings| {
            settings
                .steering_mode
                .unwrap_or(SETTINGS_DEFAULTS.steering_mode)
        })
    }

    /// `setSteeringMode(mode)`。
    pub fn set_steering_mode(&self, mode: SteeringMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.steering_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("steeringMode");
            mark_modified(state, "steeringMode", None);
        });
    }

    /// `getFollowUpMode()`。
    pub fn get_follow_up_mode(&self) -> SteeringMode {
        self.with_settings(|settings| {
            settings
                .follow_up_mode
                .unwrap_or(SETTINGS_DEFAULTS.follow_up_mode)
        })
    }

    /// `setFollowUpMode(mode)`。
    pub fn set_follow_up_mode(&self, mode: SteeringMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.follow_up_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("followUpMode");
            mark_modified(state, "followUpMode", None);
        });
    }

    // -- theme -------------------------------------------------------------

    /// `getThemeSetting()`：只返回字符串值。
    pub fn get_theme_setting(&self) -> Option<String> {
        self.with_settings(|settings| settings.theme.clone())
    }

    /// `getTheme()`：含 `/` 的自动主题设置不当作固定主题。
    pub fn get_theme(&self) -> Option<String> {
        let theme = self.get_theme_setting();
        theme.filter(|theme| !theme.contains('/'))
    }

    /// `setTheme(theme)`。
    pub fn set_theme(&self, theme: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.theme = Some(theme);
            state.global_settings.typed.extra.shift_remove("theme");
            mark_modified(state, "theme", None);
        });
    }

    // -- ui ----------------------------------------------------------------

    /// `getUiLocale()`：界面语言标识。
    ///
    /// 优先取合并后可类型化的 `ui.locale`（`ui` 整体无法解析时回落到原始对象里的
    /// 字符串 `locale`）；空串或纯空白视为未设置。其次回退旧键 `language`（不在
    /// schema 中，只存在于 `extra`）；都没有时返回 `"en"`。
    pub fn get_ui_locale(&self) -> String {
        self.with_settings(|settings| {
            let locale = settings
                .ui
                .as_ref()
                .and_then(|ui| ui.locale.clone())
                .or_else(|| match settings.raw("ui") {
                    Some(Value::Object(ui)) => {
                        ui.get("locale").and_then(Value::as_str).map(str::to_string)
                    }
                    _ => None,
                });
            if let Some(locale) = locale
                && !locale.trim().is_empty()
            {
                return locale;
            }
            match settings.raw("language") {
                Some(Value::String(language)) if !language.trim().is_empty() => language,
                _ => "en".to_string(),
            }
        })
    }

    /// `setUiLocale(locale)`：写全局 `ui.locale`，保留 `ui` 的其它字段。
    ///
    /// `ui` 之前是非法原始值（`null`/字符串/数组等）时，它保存在
    /// `global_settings.extra["ui"]`；这里随类型化写入一起删除，避免旧值继续写回。
    /// 整个 `ui` 对象按顶层字段写盘（不是逐子键合并），因此旧的非法值不会残留成
    /// 下标键。
    pub fn set_ui_locale(&self, locale: &str) {
        self.mutate_global_and_save(|state| {
            Self::assign_ui_locale(&mut state.global_settings.typed, locale);
            mark_modified(state, "ui", None);
        });
    }

    /// 保存界面语言到已覆盖此设置的项目，或在没有项目覆盖时写入全局配置。
    pub fn set_effective_ui_locale(&self, locale: &str) -> Result<(), SettingsValueError> {
        let project_has_override = {
            let state = self.read_state();
            let settings = &state.project_settings.typed;
            settings.extra.contains_key("ui")
                || settings
                    .ui
                    .as_ref()
                    .is_some_and(|ui| ui.locale.is_some() || ui.extra.contains_key("locale"))
        };
        if project_has_override {
            self.mutate_project_and_save("ui", |settings| {
                Self::assign_ui_locale(settings, locale);
            })
        } else {
            let mut state = self.write_state();
            self.mutate_global_locked(&mut state, |state| {
                Self::assign_ui_locale(&mut state.global_settings.typed, locale);
                mark_modified(state, "ui", None);
                true
            })?;
            Ok(())
        }
    }

    fn assign_ui_locale(settings: &mut Settings, locale: &str) {
        let ui = settings.ui.get_or_insert_with(UiSettings::default);
        ui.locale = Some(locale.to_string());
        ui.extra.shift_remove("locale");
        settings.extra.shift_remove("ui");
    }

    // -- thinking level ----------------------------------------------------

    pub fn get_fallback_models(&self) -> Vec<String> {
        self.with_settings(|settings| {
            settings.fallback_models.clone().unwrap_or_else(|| {
                SETTINGS_DEFAULTS
                    .fallback_models
                    .iter()
                    .map(|id| (*id).to_owned())
                    .collect()
            })
        })
    }

    pub fn get_fast_mode(&self) -> bool {
        self.with_settings(|settings| settings.fast_mode.unwrap_or(SETTINGS_DEFAULTS.fast_mode))
    }

    pub fn get_fast_mode_per_session_opt_in(&self) -> bool {
        self.with_settings(|settings| {
            settings
                .fast_mode_per_session_opt_in
                .unwrap_or(SETTINGS_DEFAULTS.fast_mode_per_session_opt_in)
        })
    }

    pub fn get_text_verbosity(&self) -> Option<TextVerbositySetting> {
        self.with_settings(|settings| settings.text_verbosity)
    }

    pub fn get_always_thinking_enabled(&self) -> bool {
        self.with_settings(|settings| {
            settings
                .always_thinking_enabled
                .unwrap_or(SETTINGS_DEFAULTS.always_thinking_enabled)
        })
    }

    /// `getDefaultThinkingLevel()`。
    pub fn get_default_thinking_level(&self) -> Option<ModelThinkingLevel> {
        self.with_settings(|settings| settings.default_thinking_level)
    }

    /// `setDefaultThinkingLevel(level)`。
    pub fn set_default_thinking_level(&self, level: ModelThinkingLevel) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_thinking_level = Some(level);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultThinkingLevel");
            mark_modified(state, "defaultThinkingLevel", None);
        });
    }

    /// `getModelThinkingLevel(provider, modelId)`。
    ///
    /// 整张记录里只要有一个非法值，`modelThinkingLevels` 就整体进入 `extra`；此时回落到
    /// 原始记录，逐项解析（合法项仍可用，非法项按 `undefined` 处理）。
    pub fn get_model_thinking_level(
        &self,
        provider: &str,
        model_id: &str,
    ) -> Option<ModelThinkingLevel> {
        let key = format!("{provider}/{model_id}");
        self.with_settings(|settings| {
            if let Some(levels) = &settings.model_thinking_levels {
                return levels.get(&key).copied();
            }
            match settings.raw("modelThinkingLevels") {
                Some(Value::Object(levels)) => levels
                    .get(&key)
                    .and_then(|value| serde_json::from_value(value.clone()).ok()),
                _ => None,
            }
        })
    }

    /// `getAllModelThinkingLevels()`（浅拷贝）。
    ///
    /// 原始记录无法整体解析时，只保留能解析为 [`ModelThinkingLevel`] 的条目（Rust 的
    /// 枚举容纳不了 TS 里原样返回的非法值）。
    pub fn get_all_model_thinking_levels(&self) -> IndexMap<String, ModelThinkingLevel> {
        self.with_settings(|settings| {
            if let Some(levels) = &settings.model_thinking_levels {
                return levels.clone();
            }
            match settings.raw("modelThinkingLevels") {
                Some(Value::Object(levels)) => levels
                    .iter()
                    .filter_map(|(key, value)| {
                        serde_json::from_value(value.clone())
                            .ok()
                            .map(|level| (key.clone(), level))
                    })
                    .collect(),
                _ => IndexMap::new(),
            }
        })
    }

    /// `setModelThinkingLevel(provider, modelId, level)`。
    ///
    /// 整张记录里存在非法值时记录只存在于 `extra`：此时在原始对象上写入，避免把其它模型
    /// 的条目（可能非法）丢掉。
    ///
    /// # Errors
    ///
    /// `modelThinkingLevels` 是 truthy 的原始值时，严格模式下的属性赋值抛
    /// `TypeError: Cannot create property '<provider>/<modelId>' on …`；返回同一文案，
    /// 内存与磁盘均不变。
    pub fn set_model_thinking_level(
        &self,
        provider: &str,
        model_id: &str,
        level: ModelThinkingLevel,
    ) -> Result<(), SettingsValueError> {
        let key = format!("{provider}/{model_id}");
        self.mutate_global_nested_and_save("modelThinkingLevels", &key, false, |state| {
            Self::assign_model_thinking_level(&mut state.global_settings.typed, key.clone(), level);
            mark_modified(state, "modelThinkingLevels", None);
        })
    }

    fn assign_model_thinking_level(
        settings: &mut Settings,
        key: String,
        level: ModelThinkingLevel,
    ) {
        if settings.model_thinking_levels.is_none() {
            match settings.extra.get_mut("modelThinkingLevels") {
                // 记录无法整体解析：在原始对象上写入，避免丢掉其它（可能非法的）条目。
                Some(Value::Object(levels)) => {
                    levels.insert(key, serde_json::to_value(level).unwrap_or(Value::Null));
                    return;
                }
                // TS：数组也是 truthy 对象，赋值只给数组加一个属性（`JSON.stringify`
                // 忽略非索引属性），保存后文件仍是原数组；这里保留原数组并写盘。
                Some(Value::Array(_)) => return,
                // 键缺失 / `null` / falsy 原始值：替换成新对象。
                _ => {}
            }
        }
        settings
            .model_thinking_levels
            .get_or_insert_with(IndexMap::new)
            .insert(key, level);
        settings.extra.shift_remove("modelThinkingLevels");
    }

    /// `removeModelThinkingLevel(provider, modelId)`：没有对象时直接返回（不写盘）。
    pub fn remove_model_thinking_level(&self, provider: &str, model_id: &str) {
        let key = format!("{provider}/{model_id}");
        self.mutate_global_and_save_if(|state| {
            if state.global_settings.typed.model_thinking_levels.is_none() {
                // 记录无法整体解析时在原始对象上删除（TS 直接 `delete` 属性）。
                let Some(Value::Object(levels)) =
                    state.global_settings.typed.extra.get("modelThinkingLevels")
                else {
                    return false;
                };
                let mut levels = levels.clone();
                levels.shift_remove(&key);
                if levels.is_empty() {
                    state
                        .global_settings
                        .typed
                        .extra
                        .shift_remove("modelThinkingLevels");
                } else {
                    state
                        .global_settings
                        .typed
                        .extra
                        .insert("modelThinkingLevels".to_string(), Value::Object(levels));
                }
                mark_modified(state, "modelThinkingLevels", None);
            } else {
                let Some(mut levels) = state.global_settings.typed.model_thinking_levels.take()
                else {
                    return false;
                };
                levels.shift_remove(&key);
                state.global_settings.typed.model_thinking_levels = if levels.is_empty() {
                    None
                } else {
                    Some(levels)
                };
                mark_modified(state, "modelThinkingLevels", None);
            }
            true
        });
    }

    // -- transport / share -------------------------------------------------

    /// `getTransport()`。
    pub fn get_transport(&self) -> TransportSetting {
        self.with_settings(|settings| settings.transport.unwrap_or(SETTINGS_DEFAULTS.transport))
    }

    /// `setTransport(transport)`。
    pub fn set_transport(&self, transport: TransportSetting) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.transport = Some(transport);
            state.global_settings.typed.extra.shift_remove("transport");
            mark_modified(state, "transport", None);
        });
    }

    /// `getSessionShareDestination()`：仅 `"gist"` / `"radius"` 原样，其余 `"auto"`。
    pub fn get_session_share_destination(&self) -> SessionShareDestination {
        self.with_settings(|settings| match settings.session_share_destination {
            Some(SessionShareDestination::Gist) => SessionShareDestination::Gist,
            Some(SessionShareDestination::Radius) => SessionShareDestination::Radius,
            _ => SETTINGS_DEFAULTS.session_share_destination,
        })
    }

    /// `setSessionShareDestination(destination)`。
    pub fn set_session_share_destination(&self, destination: SessionShareDestination) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.session_share_destination = Some(destination);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("sessionShareDestination");
            mark_modified(state, "sessionShareDestination", None);
        });
    }

    // -- compaction --------------------------------------------------------

    /// `getCompactionEnabled()`。
    pub fn get_compaction_enabled(&self) -> bool {
        self.with_settings(|settings| {
            let typed = settings
                .compaction
                .as_ref()
                .and_then(|compaction| compaction.enabled);
            nested_boolean_setting(
                settings,
                &["compaction"],
                "enabled",
                typed,
                SETTINGS_DEFAULTS.compaction.enabled,
            )
        })
    }

    /// `setCompactionEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `compaction` 是 truthy 的原始值时返回
    /// `Cannot create property 'enabled' on …`（TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_compaction_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("compaction", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .compaction
                .get_or_insert_with(CompactionSettings::default)
                .enabled = Some(enabled);
            state.global_settings.typed.extra.shift_remove("compaction");
            mark_modified(state, "compaction", Some("enabled"));
        })
    }

    // -- branch summary ----------------------------------------------------

    /// `getBranchSummarySettings()`。
    pub fn get_branch_summary_settings(&self) -> ResolvedBranchSummarySettings {
        self.with_settings(|settings| {
            let branch_summary = settings.branch_summary.as_ref();
            ResolvedBranchSummarySettings {
                reserve_tokens: nested_number_setting(
                    settings,
                    &["branchSummary"],
                    "reserveTokens",
                    branch_summary.and_then(|summary| summary.reserve_tokens),
                    SETTINGS_DEFAULTS.branch_summary.reserve_tokens,
                ),
                skip_prompt: nested_boolean_setting(
                    settings,
                    &["branchSummary"],
                    "skipPrompt",
                    branch_summary.and_then(|summary| summary.skip_prompt),
                    SETTINGS_DEFAULTS.branch_summary.skip_prompt,
                ),
            }
        })
    }

    /// `getBranchSummarySkipPrompt()`。
    pub fn get_branch_summary_skip_prompt(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["branchSummary"],
                "skipPrompt",
                settings
                    .branch_summary
                    .as_ref()
                    .and_then(|summary| summary.skip_prompt),
                SETTINGS_DEFAULTS.branch_summary.skip_prompt,
            )
        })
    }

    /// `setBranchSummarySkipPrompt(skip)`。
    ///
    /// # Errors
    ///
    /// `branchSummary` 是 truthy 的原始值时返回属性写入错误，内存与磁盘不变。
    pub fn set_branch_summary_skip_prompt(&self, skip: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("branchSummary", "skipPrompt", false, |state| {
            state
                .global_settings
                .typed
                .branch_summary
                .get_or_insert_with(BranchSummarySettings::default)
                .skip_prompt = Some(skip);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("branchSummary");
            mark_modified(state, "branchSummary", Some("skipPrompt"));
        })
    }

    // -- retry -------------------------------------------------------------

    /// `getRetryEnabled()`。
    pub fn get_retry_enabled(&self) -> bool {
        self.with_settings(|settings| {
            let typed = settings.retry.as_ref().and_then(|retry| retry.enabled);
            nested_boolean_setting(
                settings,
                &["retry"],
                "enabled",
                typed,
                SETTINGS_DEFAULTS.retry.enabled,
            )
        })
    }

    /// `setRetryEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `retry` 是 truthy 的原始值时返回 `Cannot create property 'enabled' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_retry_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("retry", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .retry
                .get_or_insert_with(RetrySettings::default)
                .enabled = Some(enabled);
            state.global_settings.typed.extra.shift_remove("retry");
            mark_modified(state, "retry", Some("enabled"));
        })
    }

    /// `getRetrySettings()`。
    pub fn get_retry_settings(&self) -> ResolvedRetrySettings {
        self.with_settings(|settings| {
            let retry = settings.retry.as_ref();
            ResolvedRetrySettings {
                enabled: nested_boolean_setting(
                    settings,
                    &["retry"],
                    "enabled",
                    retry.and_then(|retry| retry.enabled),
                    SETTINGS_DEFAULTS.retry.enabled,
                ),
                max_retries: nested_number_setting(
                    settings,
                    &["retry"],
                    "maxRetries",
                    retry.and_then(|retry| retry.max_retries),
                    SETTINGS_DEFAULTS.retry.max_retries,
                ),
                base_delay_ms: nested_number_setting(
                    settings,
                    &["retry"],
                    "baseDelayMs",
                    retry.and_then(|retry| retry.base_delay_ms),
                    SETTINGS_DEFAULTS.retry.base_delay_ms,
                ),
                max_agent_delay_ms: nested_number_setting(
                    settings,
                    &["retry"],
                    "maxAgentDelayMs",
                    retry.and_then(|retry| retry.max_agent_delay_ms),
                    SETTINGS_DEFAULTS.retry.max_agent_delay_ms,
                ),
            }
        })
    }

    /// `getProviderRetrySettings()`：`timeoutMs` / `maxRetries` 不填默认值。
    pub fn get_provider_retry_settings(&self) -> ResolvedProviderRetrySettings {
        self.with_settings(|settings| {
            let provider = settings
                .retry
                .as_ref()
                .and_then(|retry| retry.provider.as_ref());
            ResolvedProviderRetrySettings {
                timeout_ms: optional_nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "timeoutMs",
                    provider.and_then(|provider| provider.timeout_ms),
                ),
                max_retries: optional_nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "maxRetries",
                    provider.and_then(|provider| provider.max_retries),
                ),
                max_retry_delay_ms: nested_number_setting(
                    settings,
                    &["retry", "provider"],
                    "maxRetryDelayMs",
                    provider.and_then(|provider| provider.max_retry_delay_ms),
                    SETTINGS_DEFAULTS.retry.provider.max_retry_delay_ms,
                ),
            }
        })
    }

    /// Effective model credential storage mode.
    pub fn get_credentials_store(&self) -> CredentialsStoreMode {
        self.with_settings(|settings| {
            settings
                .credentials
                .as_ref()
                .and_then(|credentials| credentials.store)
                .unwrap_or_default()
        })
    }

    /// Effective TLS settings from the project's active configuration layers.
    pub fn get_http_settings(&self) -> HttpSettings {
        self.with_settings(|settings| settings.http.clone().unwrap_or_default())
    }

    /// `getHttpIdleTimeoutMs()`。
    ///
    /// # Errors
    ///
    /// 配置值非法时返回 `Invalid httpIdleTimeoutMs setting: ${String(value)}`。
    pub fn get_http_idle_timeout_ms(&self) -> Result<f64, SettingsValueError> {
        let configured =
            self.with_settings(|settings| timeout_setting(settings, "httpIdleTimeoutMs"));
        Ok(configured?.unwrap_or(DEFAULT_HTTP_IDLE_TIMEOUT_MS as f64))
    }

    /// `setHttpIdleTimeoutMs(timeoutMs)`。
    ///
    /// # Errors
    ///
    /// `timeoutMs` 非有限或为负时返回 `Invalid httpIdleTimeoutMs setting: ${String(ms)}`。
    pub fn set_http_idle_timeout_ms(&self, timeout_ms: f64) -> Result<(), SettingsValueError> {
        self.shared.check_writable()?;
        let mut state = self.write_state();
        state.global_settings.check_version()?;
        if !timeout_ms.is_finite() || timeout_ms < 0.0 {
            return Err(invalid_setting_error(
                "httpIdleTimeoutMs",
                &js_string_number(timeout_ms),
            ));
        }
        self.mutate_global_locked(&mut state, |state| {
            state.global_settings.typed.http_idle_timeout_ms =
                Some(TimeoutSetting::Millis(js_floor(timeout_ms)));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("httpIdleTimeoutMs");
            mark_modified(state, "httpIdleTimeoutMs", None);
            true
        })?;
        drop(state);
        Ok(())
    }

    /// `getCacheWarmingMode()`：**只读全局设置**（预热要花钱）。
    pub fn get_cache_warming_mode(&self) -> CacheWarmingMode {
        self.read_state()
            .global_settings
            .typed
            .cache_warming
            .filter(|mode| CACHE_WARMING_MODES.contains(mode))
            .unwrap_or(SETTINGS_DEFAULTS.cache_warming)
    }

    /// `setCacheWarmingMode(mode)`。
    pub fn set_cache_warming_mode(&self, mode: CacheWarmingMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.cache_warming = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("cacheWarming");
            mark_modified(state, "cacheWarming", None);
        });
    }

    /// `getWebSocketConnectTimeoutMs()`。
    ///
    /// # Errors
    ///
    /// 配置值非法时返回 `Invalid websocketConnectTimeoutMs setting: ${String(value)}`。
    pub fn get_websocket_connect_timeout_ms(&self) -> Result<Option<f64>, SettingsValueError> {
        self.with_settings(|settings| timeout_setting(settings, "websocketConnectTimeoutMs"))
    }

    // -- 布尔 / 字符串设置 --------------------------------------------------

    /// `getHideThinkingBlock()`。
    pub fn get_hide_thinking_block(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "hideThinkingBlock",
                settings.hide_thinking_block,
                SETTINGS_DEFAULTS.hide_thinking_block,
            )
        })
    }

    /// `getShowCacheMissNotices()`。
    pub fn get_show_cache_miss_notices(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "showCacheMissNotices",
                settings.show_cache_miss_notices,
                SETTINGS_DEFAULTS.show_cache_miss_notices,
            )
        })
    }

    /// `setHideThinkingBlock(hide)`。
    pub fn set_hide_thinking_block(&self, hide: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.hide_thinking_block = Some(hide);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("hideThinkingBlock");
            mark_modified(state, "hideThinkingBlock", None);
        });
    }

    /// `setShowCacheMissNotices(show)`。
    pub fn set_show_cache_miss_notices(&self, show: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.show_cache_miss_notices = Some(show);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("showCacheMissNotices");
            mark_modified(state, "showCacheMissNotices", None);
        });
    }

    /// `getExternalEditorCommand()`：配置值（非空）→ `$VISUAL` → `$EDITOR` → 平台默认。
    pub fn get_external_editor_command(&self) -> String {
        let configured = self.with_settings(|settings| settings.external_editor.clone());
        if let Some(editor) = configured
            && !kiana_json::js_trim(&editor).is_empty()
        {
            return editor;
        }
        let environment = std::env::var("VISUAL")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("EDITOR")
                    .ok()
                    .filter(|value| !value.is_empty())
            });
        if let Some(editor) = environment {
            return editor;
        }
        if cfg!(windows) {
            "notepad".to_string()
        } else {
            "nano".to_string()
        }
    }

    /// `setExternalEditorCommand(command)`（空值时回退到环境变量或平台默认）。
    pub fn set_external_editor_command(&self, command: Option<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.external_editor = command;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("externalEditor");
            mark_modified(state, "externalEditor", None);
        });
    }

    /// 生效的 shell 设置，非法字段逐个回落默认值。
    pub fn get_shell_settings(&self) -> ShellSettings {
        self.get_shell_settings_with_diagnostics().0
    }

    /// 解析 shell 设置与读取旧别名时产生的 Warning。
    pub fn shell_settings_diagnostics(&self) -> Vec<SettingsDiagnostic> {
        self.get_shell_settings_with_diagnostics().1
    }

    /// 从同一份快照读出生效的 shell 设置及其 Warning。
    pub fn get_shell_settings_with_diagnostics(&self) -> (ShellSettings, Vec<SettingsDiagnostic>) {
        let state = self.read_state();
        let raw = state.raw_object_setting("shell");
        let (mut shell, mut diagnostics) =
            shell::parse_shell_settings(raw.as_ref(), &self.shared.agent_dir);
        let settings = state.settings();
        let canonical = |key| raw.as_ref().and_then(|shell| shell.get(key)).is_some();
        if !canonical("path")
            && let Some(path) = &settings.shell_path
        {
            shell.path = Some(shell::normalize_shell_path(path));
            diagnostics.push(shell::warning("shellPath is deprecated; use shell.path"));
        }
        if !canonical("commandPrefix")
            && let Some(prefix) = &settings.shell_command_prefix
        {
            shell.command_prefix = Some(prefix.clone());
            diagnostics.push(shell::warning(
                "shellCommandPrefix is deprecated; use shell.commandPrefix",
            ));
        }
        (shell, diagnostics)
    }

    /// `getShellPath()`：非空值经 `normalizePath`（展开 `~`）。
    pub fn get_shell_path(&self) -> Option<String> {
        self.get_shell_settings().path
    }

    /// `setShellPath(path)`（允许 `undefined`：写盘时该键被删除）。
    pub fn set_shell_path(&self, path: Option<String>) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "path", path.map(Value::String));
            state.global_settings.typed.shell_path = None;
            state.global_settings.typed.extra.shift_remove("shellPath");
            mark_modified(state, "shellPath", None);
        });
    }

    /// 写入 global 作用域的 `shell.login`。
    pub fn set_shell_login(&self, login: bool) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "login", Some(Value::Bool(login)))
        });
    }

    /// 写入 global 作用域的 `shell.persistCwd`。
    pub fn set_shell_persist_cwd(&self, persist_cwd: bool) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "persistCwd", Some(Value::Bool(persist_cwd)));
        });
    }

    /// 生效的后台任务并发上限与保留时长。
    pub fn get_background_settings(&self) -> BackgroundSettings {
        self.get_background_settings_with_diagnostics().0
    }

    /// 解析 background 设置时产生的 Warning。
    pub fn background_settings_diagnostics(&self) -> Vec<SettingsDiagnostic> {
        self.get_background_settings_with_diagnostics().1
    }

    /// 从同一份快照读出生效的 background 设置及其 Warning。
    pub fn get_background_settings_with_diagnostics(
        &self,
    ) -> (BackgroundSettings, Vec<SettingsDiagnostic>) {
        let raw = self.read_state().raw_object_setting("background");
        background::parse_background_settings(raw.as_ref())
    }

    /// `getQuietStartup()`：`true` / `"header"` 原样，其余 `false`。
    pub fn get_quiet_startup(&self) -> QuietStartup {
        self.with_settings(|settings| match settings.quiet_startup {
            Some(QuietStartup::Header) => QuietStartup::Header,
            Some(QuietStartup::Boolean(true)) => QuietStartup::Boolean(true),
            _ => SETTINGS_DEFAULTS.quiet_startup,
        })
    }

    /// `setQuietStartup(quiet)`。
    pub fn set_quiet_startup(&self, quiet: QuietStartup) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.quiet_startup = Some(quiet);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("quietStartup");
            mark_modified(state, "quietStartup", None);
        });
    }

    /// `getDefaultProjectTrust()`：**只读全局设置**，`"always"` / `"never"` 原样，其余 `"ask"`。
    pub fn get_default_project_trust(&self) -> DefaultProjectTrust {
        self.read_state()
            .global_settings
            .typed
            .default_project_trust
            .filter(|trust| {
                matches!(
                    trust,
                    DefaultProjectTrust::Always | DefaultProjectTrust::Never
                )
            })
            .unwrap_or(SETTINGS_DEFAULTS.default_project_trust)
    }

    /// `setDefaultProjectTrust(defaultProjectTrust)`。
    pub fn set_default_project_trust(&self, default_project_trust: DefaultProjectTrust) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.default_project_trust = Some(default_project_trust);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("defaultProjectTrust");
            mark_modified(state, "defaultProjectTrust", None);
        });
    }

    /// `getShellCommandPrefix()`。
    pub fn get_shell_command_prefix(&self) -> Option<String> {
        self.get_shell_settings().command_prefix
    }

    /// `setShellCommandPrefix(prefix)`。
    pub fn set_shell_command_prefix(&self, prefix: Option<String>) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "commandPrefix", prefix.map(Value::String));
            state.global_settings.typed.shell_command_prefix = None;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("shellCommandPrefix");
            mark_modified(state, "shellCommandPrefix", None);
        });
    }

    /// `getNpmCommand()`。
    pub fn get_npm_command(&self) -> Option<Vec<String>> {
        self.with_settings(npm_command_setting)
    }

    /// `setNpmCommand(command)`。
    pub fn set_npm_command(&self, command: Option<Vec<String>>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.npm_command = command;
            state.global_settings.typed.extra.shift_remove("npmCommand");
            mark_modified(state, "npmCommand", None);
        });
    }

    /// `getCollapseChangelog()`。
    pub fn get_collapse_changelog(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "collapseChangelog",
                settings.collapse_changelog,
                SETTINGS_DEFAULTS.collapse_changelog,
            )
        })
    }

    /// `setCollapseChangelog(collapse)`。
    pub fn set_collapse_changelog(&self, collapse: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.collapse_changelog = Some(collapse);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("collapseChangelog");
            mark_modified(state, "collapseChangelog", None);
        });
    }

    // -- telemetry / analytics ---------------------------------------------

    /// `getEnableInstallTelemetry()`。
    pub fn get_enable_install_telemetry(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableInstallTelemetry",
                settings.enable_install_telemetry,
                SETTINGS_DEFAULTS.enable_install_telemetry,
            )
        })
    }

    /// `setEnableInstallTelemetry(enabled)`。
    pub fn set_enable_install_telemetry(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_install_telemetry = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableInstallTelemetry");
            mark_modified(state, "enableInstallTelemetry", None);
        });
    }

    /// `getEnableAnalytics()`。
    pub fn get_enable_analytics(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableAnalytics",
                settings.enable_analytics,
                SETTINGS_DEFAULTS.enable_analytics,
            )
        })
    }

    /// `getTrackingId()`。
    ///
    /// 类型化字段存在时原样返回（空串也是 `Some("")`）；字段类型不符时按 TS 的属性读取：
    /// `null` 与缺失返回 `None`，其它原始值按 `String(value)` 返回。
    pub fn get_tracking_id(&self) -> Option<String> {
        self.with_settings(|settings| match &settings.tracking_id {
            Some(value) => Some(value.clone()),
            None => match settings.raw("trackingId") {
                Some(Value::Null) | None => None,
                Some(raw) => Some(js_string_value(&raw)),
            },
        })
    }

    /// `setEnableAnalytics(enabled)`：首次 opt-in 时生成 tracking id。
    ///
    /// TS 的判定是 `if (enabled && !this.globalSettings.trackingId)`：空串、`0`、
    /// `false`、`null` 都是 falsy，会生成新的 UUID。
    pub fn set_enable_analytics(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_analytics = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableAnalytics");
            mark_modified(state, "enableAnalytics", None);
            let has_tracking_id = truthy_string_setting(
                &state.global_settings.typed,
                "trackingId",
                &state.global_settings.typed.tracking_id,
            )
            .is_some();
            if enabled && !has_tracking_id {
                let tracking_id = uuid::Uuid::new_v4().to_string();
                state.global_settings.typed.tracking_id = Some(tracking_id);
                state.global_settings.typed.extra.shift_remove("trackingId");
                mark_modified(state, "trackingId", None);
            }
        });
    }

    /// `getOrCreateDeviceId()`：**只用全局设置**，首次调用生成并写盘。
    ///
    /// TS 的判定是 `if (!this.globalSettings.deviceId)`：空串是 falsy，会被替换成新 UUID。
    /// 检查和提交由同一把写锁保护，并发调用会复用已生成并提交的 UUID。
    /// 只读实例缺少 ID 时返回临时 UUID。
    pub fn get_or_create_device_id(&self) -> String {
        let mut state = self.write_state();
        if let Some(device_id) = truthy_string_setting(
            &state.global_settings.typed,
            "deviceId",
            &state.global_settings.typed.device_id,
        ) {
            return device_id;
        }
        let device_id = uuid::Uuid::new_v4().to_string();
        if self.load_policy().read_only {
            return device_id;
        }
        if let Err(error) = self.mutate_global_locked(&mut state, |state| {
            state.global_settings.typed.device_id = Some(device_id.clone());
            state.global_settings.typed.extra.shift_remove("deviceId");
            mark_modified(state, "deviceId", None);
            true
        }) {
            record_global_edit_error_locked(&mut state, &error);
        }
        device_id
    }

    // -- 资源路径 -----------------------------------------------------------

    /// `getPackages()`。
    pub fn get_packages(&self) -> Vec<PackageSource> {
        self.with_settings(|settings| {
            package_source_array_setting(settings, "packages", &settings.packages)
        })
    }

    /// `setPackages(packages)`。
    pub fn set_packages(&self, packages: Vec<PackageSource>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.packages = Some(packages);
            state.global_settings.typed.extra.shift_remove("packages");
            mark_modified(state, "packages", None);
        });
    }

    /// `setProjectPackages(packages)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回 `Project is not trusted; refusing to write project settings`。
    pub fn set_project_packages(
        &self,
        packages: Vec<PackageSource>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("packages", |settings| {
            settings.packages = Some(packages);
        })
    }

    /// `getExtensionPaths()`。
    pub fn get_extension_paths(&self) -> Vec<String> {
        self.with_settings(|settings| {
            string_array_setting(settings, "extensions", &settings.extensions)
        })
    }

    /// `setExtensionPaths(paths)`。
    pub fn set_extension_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.extensions = Some(paths);
            state.global_settings.typed.extra.shift_remove("extensions");
            mark_modified(state, "extensions", None);
        });
    }

    /// `setProjectExtensionPaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_extension_paths(
        &self,
        paths: Vec<String>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("extensions", |settings| {
            settings.extensions = Some(paths);
        })
    }

    /// `getSkillPaths()`。
    pub fn get_skill_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "skills", &settings.skills))
    }

    /// `setSkillPaths(paths)`。
    pub fn set_skill_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.skills = Some(paths);
            state.global_settings.typed.extra.shift_remove("skills");
            mark_modified(state, "skills", None);
        });
    }

    /// `setProjectSkillPaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_skill_paths(&self, paths: Vec<String>) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("skills", |settings| {
            settings.skills = Some(paths);
        })
    }

    /// `getPromptTemplatePaths()`。
    pub fn get_prompt_template_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "prompts", &settings.prompts))
    }

    /// `setPromptTemplatePaths(paths)`。
    pub fn set_prompt_template_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.prompts = Some(paths);
            state.global_settings.typed.extra.shift_remove("prompts");
            mark_modified(state, "prompts", None);
        });
    }

    /// `setProjectPromptTemplatePaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_prompt_template_paths(
        &self,
        paths: Vec<String>,
    ) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("prompts", |settings| {
            settings.prompts = Some(paths);
        })
    }

    /// `getThemePaths()`。
    pub fn get_theme_paths(&self) -> Vec<String> {
        self.with_settings(|settings| string_array_setting(settings, "themes", &settings.themes))
    }

    /// `setThemePaths(paths)`。
    pub fn set_theme_paths(&self, paths: Vec<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.themes = Some(paths);
            state.global_settings.typed.extra.shift_remove("themes");
            mark_modified(state, "themes", None);
        });
    }

    /// `setProjectThemePaths(paths)`。
    ///
    /// # Errors
    ///
    /// 项目未受信时返回逐字错误。
    pub fn set_project_theme_paths(&self, paths: Vec<String>) -> Result<(), SettingsValueError> {
        self.mutate_project_and_save("themes", |settings| {
            settings.themes = Some(paths);
        })
    }

    /// `getEnableSkillCommands()`。
    pub fn get_enable_skill_commands(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "enableSkillCommands",
                settings.enable_skill_commands,
                SETTINGS_DEFAULTS.enable_skill_commands,
            )
        })
    }

    /// `setEnableSkillCommands(enabled)`。
    pub fn set_enable_skill_commands(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enable_skill_commands = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enableSkillCommands");
            mark_modified(state, "enableSkillCommands", None);
        });
    }

    /// `getThinkingBudgets()`。
    pub fn get_thinking_budgets(&self) -> Option<ThinkingBudgetsSettings> {
        self.with_settings(|settings| settings.thinking_budgets.clone())
    }

    // -- terminal ----------------------------------------------------------

    /// `getTerminalCapabilityOverrides()`：`"auto"` 与未设置被省略；`false` → `images: null`。
    pub fn get_terminal_capability_overrides(
        &self,
    ) -> kiana_tui::terminal_image::CapabilityOverrides {
        use kiana_tui::{ImageProtocol, terminal_image::CapabilityOverrides};

        self.with_settings(|settings| {
            let mut overrides = CapabilityOverrides::default();
            let Some(terminal) = settings.terminal.as_ref() else {
                return overrides;
            };
            match terminal.images {
                Some(TerminalImagesSetting::Protocol(protocol)) => match protocol {
                    schema::TerminalImageProtocol::Kitty => {
                        overrides.images = Some(Some(ImageProtocol::Kitty));
                    }
                    schema::TerminalImageProtocol::Iterm2 => {
                        overrides.images = Some(Some(ImageProtocol::Iterm2));
                    }
                    schema::TerminalImageProtocol::Auto => {}
                },
                Some(TerminalImagesSetting::Disabled) => {
                    overrides.images = Some(None);
                }
                None => {}
            }
            if let Some(schema::BooleanOrAuto::Boolean(value)) = terminal.true_color {
                overrides.true_color = Some(value);
            }
            if let Some(schema::BooleanOrAuto::Boolean(value)) = terminal.hyperlinks {
                overrides.hyperlinks = Some(value);
            }
            overrides
        })
    }

    /// `getShowImages()`。
    pub fn get_show_images(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["terminal"],
                "showImages",
                settings
                    .terminal
                    .as_ref()
                    .and_then(|terminal| terminal.show_images),
                SETTINGS_DEFAULTS.terminal.show_images,
            )
        })
    }

    /// `setShowImages(show)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'showImages' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_show_images(&self, show: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "showImages", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .show_images = Some(show);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("showImages"));
        })
    }

    /// `getImageWidthCells()`：非有限数 → 默认 60；否则 `max(1, floor(w))`。
    pub fn get_image_width_cells(&self) -> f64 {
        self.with_settings(|settings| {
            let width = settings
                .terminal
                .as_ref()
                .and_then(|terminal| terminal.image_width_cells);
            match width {
                Some(width) if width.is_finite() => js_max(1.0, js_floor(width)),
                _ => SETTINGS_DEFAULTS.terminal.image_width_cells,
            }
        })
    }

    /// `setImageWidthCells(width)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'imageWidthCells' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_image_width_cells(&self, width: f64) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "imageWidthCells", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .image_width_cells = Some(js_max(1.0, js_floor(width)));
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("imageWidthCells"));
        })
    }

    /// `getClearOnShrink()`：设置优先，其次 `KIANA_CLEAR_ON_SHRINK === "1"`，最后默认 `false`。
    pub fn get_clear_on_shrink(&self) -> bool {
        let state = self.read_state();
        let settings = state.settings();
        if state.resolved.origin("terminal.clearOnShrink") != Some(ConfigLayerSource::Builtin) {
            if let Some(value) = settings
                .terminal
                .as_ref()
                .and_then(|terminal| terminal.clear_on_shrink)
            {
                return value;
            }
            // `terminal?.clearOnShrink !== undefined`：原始值（含 `null`）参与真假判定，
            // 只有父对象/字段不存在时才看环境变量。
            if let Some(raw) = nested_raw(settings, "terminal", "clearOnShrink") {
                return js_truthy(&raw);
            }
        }
        if std::env::var("KIANA_CLEAR_ON_SHRINK").is_ok_and(|value| value == "1") {
            return true;
        }
        SETTINGS_DEFAULTS.terminal.clear_on_shrink
    }

    /// `setClearOnShrink(enabled)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'clearOnShrink' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_clear_on_shrink(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "clearOnShrink", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .clear_on_shrink = Some(enabled);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("clearOnShrink"));
        })
    }

    /// `getShowTerminalProgress()`。
    pub fn get_show_terminal_progress(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["terminal"],
                "showTerminalProgress",
                settings
                    .terminal
                    .as_ref()
                    .and_then(|terminal| terminal.show_terminal_progress),
                SETTINGS_DEFAULTS.terminal.show_terminal_progress,
            )
        })
    }

    /// `setShowTerminalProgress(enabled)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回
    /// `Cannot create property 'showTerminalProgress' on …`（TS 严格模式的 `TypeError`），
    /// 内存与磁盘不变。
    pub fn set_show_terminal_progress(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "showTerminalProgress", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .show_terminal_progress = Some(enabled);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("showTerminalProgress"));
        })
    }

    /// `getNotificationsEnabled()`：是否向终端发送桌面通知（默认开启）。
    pub fn get_notifications_enabled(&self) -> bool {
        self.get_notifications_settings().enabled
    }

    /// Read the notification switch and OSC 9 opt-in independently.
    pub fn get_notifications_settings(&self) -> EffectiveNotificationsSettings {
        self.with_settings(|settings| {
            let notifications = settings.notifications.as_ref();
            EffectiveNotificationsSettings {
                enabled: nested_boolean_setting(
                    settings,
                    &["notifications"],
                    "enabled",
                    notifications.and_then(|input| input.enabled),
                    SETTINGS_DEFAULTS.notifications.enabled,
                ),
                osc9: notifications
                    .and_then(|input| input.osc9)
                    .unwrap_or(SETTINGS_DEFAULTS.notifications.osc9),
            }
        })
    }

    /// `setNotificationsEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `notifications` 是 truthy 的原始值时返回 `Cannot create property 'enabled' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_notifications_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("notifications", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .notifications
                .get_or_insert_with(NotificationsSettings::default)
                .enabled = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("notifications");
            mark_modified(state, "notifications", Some("enabled"));
        })
    }

    // -- TUI 模式 / 全屏 ---------------------------------------------------

    /// `getTuiMode()`：仅 `"regular"` 原样，其余 `"fullscreen"`。
    pub fn get_tui_mode(&self) -> TuiMode {
        self.with_settings(|settings| match settings.tui_mode {
            Some(TuiMode::Regular) => TuiMode::Regular,
            _ => SETTINGS_DEFAULTS.tui_mode,
        })
    }

    /// `setTuiMode(mode)`。
    pub fn set_tui_mode(&self, mode: TuiMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.tui_mode = Some(mode);
            state.global_settings.typed.extra.shift_remove("tuiMode");
            mark_modified(state, "tuiMode", None);
        });
    }

    /// `getFullscreenExitOutput()`：仅 `"resume-hint"` 原样，其余 `"transcript"`。
    pub fn get_fullscreen_exit_output(&self) -> FullscreenExitOutput {
        self.with_settings(|settings| match settings.fullscreen_exit_output {
            Some(FullscreenExitOutput::ResumeHint) => FullscreenExitOutput::ResumeHint,
            _ => SETTINGS_DEFAULTS.fullscreen_exit_output,
        })
    }

    /// `setFullscreenExitOutput(output)`。
    pub fn set_fullscreen_exit_output(&self, output: FullscreenExitOutput) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_exit_output = Some(output);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenExitOutput");
            mark_modified(state, "fullscreenExitOutput", None);
        });
    }

    /// `getFullscreenScrollbar()`：`"always"` / `"hidden"` 原样，其余 `"auto"`。
    pub fn get_fullscreen_scrollbar(&self) -> kiana_tui::ScrollViewScrollbar {
        use kiana_tui::ScrollViewScrollbar;

        self.with_settings(|settings| match settings.fullscreen_scrollbar {
            Some(FullscreenScrollbar::Always) => ScrollViewScrollbar::Always,
            Some(FullscreenScrollbar::Hidden) => ScrollViewScrollbar::Hidden,
            _ => ScrollViewScrollbar::Auto,
        })
    }

    /// `setFullscreenScrollbar(mode)`。
    pub fn set_fullscreen_scrollbar(&self, mode: kiana_tui::ScrollViewScrollbar) {
        use kiana_tui::ScrollViewScrollbar;

        let mode = match mode {
            ScrollViewScrollbar::Always => FullscreenScrollbar::Always,
            ScrollViewScrollbar::Hidden => FullscreenScrollbar::Hidden,
            ScrollViewScrollbar::Auto => FullscreenScrollbar::Auto,
        };
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_scrollbar = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenScrollbar");
            mark_modified(state, "fullscreenScrollbar", None);
        });
    }

    /// `getFullscreenCopyOnSelect()`。
    pub fn get_fullscreen_copy_on_select(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "fullscreenCopyOnSelect",
                settings.fullscreen_copy_on_select,
                SETTINGS_DEFAULTS.fullscreen_copy_on_select,
            )
        })
    }

    /// `setFullscreenCopyOnSelect(enabled)`。
    pub fn set_fullscreen_copy_on_select(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_copy_on_select = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenCopyOnSelect");
            mark_modified(state, "fullscreenCopyOnSelect", None);
        });
    }

    /// `getFullscreenWheelScrollLines()`：有限数 → `max(1, min(100, floor))`；否则 `"auto"`。
    pub fn get_fullscreen_wheel_scroll_lines(&self) -> kiana_tui::WheelScrollLines {
        use kiana_tui::WheelScrollLines;

        self.with_settings(|settings| match settings.fullscreen_wheel_scroll_lines {
            Some(FullscreenWheelScrollLines::Lines(lines)) if lines.is_finite() => {
                WheelScrollLines::Fixed(js_max(1.0, js_min(100.0, js_floor(lines))))
            }
            _ => match SETTINGS_DEFAULTS.fullscreen_wheel_scroll_lines {
                FullscreenWheelScrollLines::Auto => WheelScrollLines::Auto,
                FullscreenWheelScrollLines::Lines(lines) => WheelScrollLines::Fixed(lines),
            },
        })
    }

    /// `setFullscreenWheelScrollLines(lines)`。
    pub fn set_fullscreen_wheel_scroll_lines(&self, lines: kiana_tui::WheelScrollLines) {
        use kiana_tui::WheelScrollLines;

        let value = match lines {
            WheelScrollLines::Auto => FullscreenWheelScrollLines::Auto,
            WheelScrollLines::Fixed(lines) => {
                FullscreenWheelScrollLines::Lines(js_max(1.0, js_min(100.0, js_floor(lines))))
            }
        };
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_wheel_scroll_lines = Some(value);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenWheelScrollLines");
            mark_modified(state, "fullscreenWheelScrollLines", None);
        });
    }

    // -- images ------------------------------------------------------------

    /// `getImageAutoResize()`。
    pub fn get_image_auto_resize(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["images"],
                "autoResize",
                settings
                    .images
                    .as_ref()
                    .and_then(|images| images.auto_resize),
                SETTINGS_DEFAULTS.images.auto_resize,
            )
        })
    }

    /// `setImageAutoResize(enabled)`。
    ///
    /// # Errors
    ///
    /// `images` 是 truthy 的原始值时返回 `Cannot create property 'autoResize' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_image_auto_resize(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("images", "autoResize", false, |state| {
            state
                .global_settings
                .typed
                .images
                .get_or_insert_with(ImageSettings::default)
                .auto_resize = Some(enabled);
            state.global_settings.typed.extra.shift_remove("images");
            mark_modified(state, "images", Some("autoResize"));
        })
    }

    /// `getBlockImages()`。
    pub fn get_block_images(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["images"],
                "blockImages",
                settings
                    .images
                    .as_ref()
                    .and_then(|images| images.block_images),
                SETTINGS_DEFAULTS.images.block_images,
            )
        })
    }

    /// `setBlockImages(blocked)`。
    ///
    /// # Errors
    ///
    /// `images` 是 truthy 的原始值时返回 `Cannot create property 'blockImages' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_block_images(&self, blocked: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("images", "blockImages", false, |state| {
            state
                .global_settings
                .typed
                .images
                .get_or_insert_with(ImageSettings::default)
                .block_images = Some(blocked);
            state.global_settings.typed.extra.shift_remove("images");
            mark_modified(state, "images", Some("blockImages"));
        })
    }

    // -- 模型过滤 / 工具 ----------------------------------------------------

    /// `getEnabledModels()`。
    pub fn get_enabled_models(&self) -> Option<Vec<String>> {
        self.with_settings(|settings| {
            optional_string_array_setting(settings, "enabledModels", &settings.enabled_models)
        })
    }

    /// `setEnabledModels(patterns)`。
    pub fn set_enabled_models(&self, patterns: Option<Vec<String>>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.enabled_models = patterns;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("enabledModels");
            mark_modified(state, "enabledModels", None);
        });
    }

    /// `getDefaultTools()`：`undefined` 当且仅当没有任何设置层定义 `defaultTools`。
    ///
    /// 名单去重后按原顺序应用修饰符，同一修饰符可以在移除工具后重新添加它。
    pub fn get_default_tools(&self) -> Option<Vec<String>> {
        let state = self.read_state();
        let raw = state.resolved.value().get("defaultTools")?;
        let mut plain_names = IndexSet::new();
        let entries: Vec<String> = match raw {
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .filter(|entry| is_tool_modifier(entry) || plain_names.insert(*entry))
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        Some(if state.resolved.default_tools_start_from_empty() {
            apply_tool_modifiers(&[], &entries)
        } else {
            resolve_default_tools(&entries)
        })
    }

    // -- 杂项 --------------------------------------------------------------

    /// `getDoubleEscapeAction()`。
    pub fn get_double_escape_action(&self) -> DoubleEscapeAction {
        self.with_settings(|settings| {
            settings
                .double_escape_action
                .unwrap_or(SETTINGS_DEFAULTS.double_escape_action)
        })
    }

    /// `setDoubleEscapeAction(action)`。
    pub fn set_double_escape_action(&self, action: DoubleEscapeAction) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.double_escape_action = Some(action);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("doubleEscapeAction");
            mark_modified(state, "doubleEscapeAction", None);
        });
    }

    /// `getTreeFilterMode()`：合法值原样，其余 `"default"`。
    pub fn get_tree_filter_mode(&self) -> TreeFilterMode {
        self.with_settings(|settings| {
            settings
                .tree_filter_mode
                .unwrap_or(SETTINGS_DEFAULTS.tree_filter_mode)
        })
    }

    /// `setTreeFilterMode(mode)`。
    pub fn set_tree_filter_mode(&self, mode: TreeFilterMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.tree_filter_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("treeFilterMode");
            mark_modified(state, "treeFilterMode", None);
        });
    }

    /// `getShowHardwareCursor()`：设置值优先，否则 `KIANA_HARDWARE_CURSOR === "1"`。
    pub fn get_show_hardware_cursor(&self) -> bool {
        self.with_settings(|settings| {
            let fallback = std::env::var("KIANA_HARDWARE_CURSOR").is_ok_and(|value| value == "1");
            boolean_setting(
                settings,
                "showHardwareCursor",
                settings.show_hardware_cursor,
                fallback,
            )
        })
    }

    /// `setShowHardwareCursor(enabled)`。
    pub fn set_show_hardware_cursor(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.show_hardware_cursor = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("showHardwareCursor");
            mark_modified(state, "showHardwareCursor", None);
        });
    }

    /// `getEditorPaddingX()`：读取时不 clamp。
    pub fn get_editor_padding_x(&self) -> f64 {
        self.with_settings(|settings| {
            number_setting(
                settings,
                "editorPaddingX",
                settings.editor_padding_x,
                SETTINGS_DEFAULTS.editor_padding_x,
            )
        })
    }

    /// `setEditorPaddingX(padding)`：写 `max(0, min(3, floor))`。
    pub fn set_editor_padding_x(&self, padding: f64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.editor_padding_x =
                Some(js_max(0.0, js_min(3.0, js_floor(padding))));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("editorPaddingX");
            mark_modified(state, "editorPaddingX", None);
        });
    }

    /// `getOutputPad()`：`0` 原样，其余 `1`。
    pub fn get_output_pad(&self) -> i64 {
        self.with_settings(|settings| {
            if settings.output_pad == Some(0.0) {
                0
            } else {
                SETTINGS_DEFAULTS.output_pad as i64
            }
        })
    }

    /// `setOutputPad(padding)`（`0` / `1`）。
    pub fn set_output_pad(&self, padding: i64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.output_pad = Some(padding as f64);
            state.global_settings.typed.extra.shift_remove("outputPad");
            mark_modified(state, "outputPad", None);
        });
    }

    /// `getAutocompleteMaxVisible()`。
    pub fn get_autocomplete_max_visible(&self) -> f64 {
        self.with_settings(|settings| {
            number_setting(
                settings,
                "autocompleteMaxVisible",
                settings.autocomplete_max_visible,
                SETTINGS_DEFAULTS.autocomplete_max_visible,
            )
        })
    }

    /// `setAutocompleteMaxVisible(maxVisible)`：写 `max(3, min(20, floor))`。
    pub fn set_autocomplete_max_visible(&self, max_visible: f64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.autocomplete_max_visible =
                Some(js_max(3.0, js_min(20.0, js_floor(max_visible))));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("autocompleteMaxVisible");
            mark_modified(state, "autocompleteMaxVisible", None);
        });
    }

    /// `getCodeBlockIndent()`。
    pub fn get_code_block_indent(&self) -> String {
        self.with_settings(|settings| {
            settings
                .markdown
                .as_ref()
                .and_then(|markdown| markdown.code_block_indent.clone())
                .unwrap_or_else(|| SETTINGS_DEFAULTS.markdown.code_block_indent.to_string())
        })
    }

    /// `getMermaidRenderingMode()`：`"off"` / `"final"` 原样，其余 `"streaming"`。
    pub fn get_mermaid_rendering_mode(&self) -> MermaidRenderingMode {
        self.with_settings(|settings| {
            match settings
                .markdown
                .as_ref()
                .and_then(|markdown| markdown.mermaid)
            {
                Some(MermaidRenderingMode::Off) => MermaidRenderingMode::Off,
                Some(MermaidRenderingMode::Final) => MermaidRenderingMode::Final,
                _ => SETTINGS_DEFAULTS.markdown.mermaid,
            }
        })
    }

    /// `setMermaidRenderingMode(mode)`。
    ///
    /// TS 用 `markdown ??= {}`（只替换 `null`/缺失），因此 falsy 的原始值也不会被替换。
    ///
    /// # Errors
    ///
    /// `markdown` 是任何原始值（数字/字符串/布尔，含 `0`、`""`、`false`）时返回
    /// `Cannot create property 'mermaid' on …`（TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_mermaid_rendering_mode(
        &self,
        mode: MermaidRenderingMode,
    ) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("markdown", "mermaid", true, |state| {
            state
                .global_settings
                .typed
                .markdown
                .get_or_insert_with(MarkdownSettings::default)
                .mermaid = Some(mode);
            state.global_settings.typed.extra.shift_remove("markdown");
            mark_modified(state, "markdown", Some("mermaid"));
        })
    }

    /// `getWarnings()`（浅拷贝）。
    pub fn get_warnings(&self) -> WarningSettings {
        self.with_settings(|settings| settings.warnings.clone().unwrap_or_default())
    }

    /// `setWarnings(warnings)`。
    pub fn set_warnings(&self, warnings: WarningSettings) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.warnings = Some(warnings);
            state.global_settings.typed.extra.shift_remove("warnings");
            mark_modified(state, "warnings", None);
        });
    }
}

/// `getBranchSummarySettings()` 的返回值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedBranchSummarySettings {
    /// `reserveTokens`。
    pub reserve_tokens: f64,
    /// `skipPrompt`。
    pub skip_prompt: bool,
}

/// `getRetrySettings()` 的返回值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedRetrySettings {
    /// `enabled`。
    pub enabled: bool,
    /// `maxRetries`。
    pub max_retries: f64,
    /// `baseDelayMs`。
    pub base_delay_ms: f64,
    /// `maxAgentDelayMs`。
    pub max_agent_delay_ms: f64,
}

/// `getProviderRetrySettings()` 的返回值（前两项没有默认值）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedProviderRetrySettings {
    /// `timeoutMs`。
    pub timeout_ms: Option<f64>,
    /// `maxRetries`。
    pub max_retries: Option<f64>,
    /// `maxRetryDelayMs`。
    pub max_retry_delay_ms: f64,
}

// ---------------------------------------------------------------------------
// 加载
// ---------------------------------------------------------------------------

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

fn reject_local_migration_symlink(path: &Path) -> std::io::Result<()> {
    if path.parent().is_some_and(Path::is_symlink) {
        return Err(std::io::Error::new(
            ErrorKind::PermissionDenied,
            "Local settings directory must not be a symlink",
        ));
    }
    Ok(())
}

fn check_writable_version(value: &Value) -> Result<(), SettingsValueError> {
    settings_version(value)
        .and_then(ensure_supported_version)
        .map_err(|error| SettingsValueError::new(error.to_string()))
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

/// 解析单键命令共用的点分路径，反斜杠可以转义点和反斜杠本身。
pub fn split_settings_key_path(path: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut segment = String::new();
    let mut chars = path.chars();
    while let Some(character) = chars.next() {
        match character {
            '.' if segment.is_empty() => return None,
            '.' => segments.push(std::mem::take(&mut segment)),
            '\\' => match chars.next()? {
                escaped @ ('.' | '\\') => segment.push(escaped),
                _ => return None,
            },
            _ => segment.push(character),
        }
    }
    if segment.is_empty() {
        return None;
    }
    segments.push(segment);
    Some(segments)
}

fn settings_value_at<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| match value {
        Value::Array(items) => {
            let index = key.parse::<usize>().ok()?;
            if key != &index.to_string() {
                return None;
            }
            items.get(index)
        }
        _ => value.get(key),
    })
}

fn edit_settings_key(
    root: &mut Value,
    path: &[String],
    value: Option<&Value>,
) -> Result<(), SettingsValueError> {
    let (key, parents) = path.split_last().expect("settings key path is not empty");
    let mut current = root;
    for parent in parents {
        let object = current
            .as_object_mut()
            .ok_or_else(invalid_settings_parent)?;
        current = object
            .entry(parent.clone())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
    }
    let object = current
        .as_object_mut()
        .ok_or_else(invalid_settings_parent)?;
    if let Some(value) = value {
        object.insert(key.clone(), value.clone());
    } else {
        object.shift_remove(key);
    }
    Ok(())
}

fn invalid_settings_parent() -> SettingsValueError {
    SettingsValueError::new("invalid-type：设置键的上级不是 JSON 对象。建议先修正上级设置。")
}

fn audit_rejection_reason(message: &str) -> Option<&'static str> {
    match message {
        READ_ONLY_SETTINGS_MESSAGE => Some("read-only"),
        PROJECT_NOT_TRUSTED_WRITE_MESSAGE => Some("project-not-trusted"),
        _ => match message.split_once('：')?.0 {
            "unknown-field" => Some("unknown-field"),
            "invalid-type" => Some("invalid-type"),
            "invalid-value" => Some("invalid-value"),
            "deprecated-key" => Some("deprecated-key"),
            "read-only" => Some("read-only"),
            _ => None,
        },
    }
}

fn validate_settings_key(path: &[String], value: &Value) -> Result<(), SettingsValueError> {
    let schema = strict::strict_settings_schema();
    let input = path.iter().rev().fold(value.clone(), |value, key| {
        Value::Object(serde_json::Map::from_iter([(key.clone(), value)]))
    });
    let text = kiana_json::stringify(&input);
    let diagnostics =
        strict::validate_strict_settings(Path::new("<input>"), &text, &input, &schema);
    let Some(diagnostic) = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.kind != strict::StrictDiagnosticKind::DeprecatedKey)
        .or_else(|| diagnostics.first())
    else {
        return Ok(());
    };

    use strict::StrictDiagnosticKind::{DeprecatedKey, InvalidType, InvalidValue, UnknownField};
    let suggestion = diagnostic.suggestion.as_deref();
    let reason = match diagnostic.kind {
        UnknownField => "未知设置键",
        DeprecatedKey => "设置键或值已弃用",
        InvalidType => "设置值的 JSON 类型无效",
        _ => "设置值不符合约束",
    };
    let suggestion = match (diagnostic.kind, suggestion) {
        (UnknownField | DeprecatedKey, Some(key)) => format!("建议使用 `{key}`。"),
        (UnknownField, None) => "建议核对设置键的拼写。".to_owned(),
        (InvalidType, _) if diagnostic.key_path == "theme" => {
            r#"建议使用 JSON 字符串，例如 "dark"。"#.to_owned()
        }
        (InvalidType, _) => "建议按设置架构要求的 JSON 类型填写。".to_owned(),
        (InvalidValue, Some(tip)) if tip.starts_with("expected one of ") => {
            format!("建议从以下值中选择：{}。", &tip["expected one of ".len()..])
        }
        _ => "建议核对设置架构中此项的取值要求。".to_owned(),
    };
    Err(SettingsValueError::new(format!(
        "{}：{reason} `{}`。{suggestion}",
        diagnostic.code, diagnostic.key_path
    )))
}

fn read_settings_file_bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let Some(mut file) = storage::open_settings_file(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn stringify_settings_for_write(value: Value, version: u64, current: Option<&str>) -> String {
    let version_was_first = current.is_some_and(|text| {
        strip_bom(text)
            .trim_start()
            .strip_prefix('{')
            .is_some_and(|body| body.trim_start().starts_with(r#""settingsVersion""#))
    });
    let preserve_trust = has_hook_trust_values(&value);
    let mut text = if version == CURRENT_SETTINGS_VERSION && !version_was_first {
        kiana_json::stringify_pretty(&value, 2)
    } else {
        stringify_settings_with_version_first(value)
    };
    if preserve_trust && let Some(current) = current {
        preserve_hook_trust_values(current, &mut text);
    }
    text
}

const HOOK_TRUST_KEYS: [&str; 2] = ["hookTrust", "hookTrustV2"];

fn has_hook_trust_values(value: &Value) -> bool {
    HOOK_TRUST_KEYS.iter().any(|key| value.get(key).is_some())
}

fn preserve_hook_trust_values(current: &str, written: &mut String) {
    use serde_json::value::RawValue;

    let current = current.strip_prefix('\u{feff}').unwrap_or(current);
    // 只用借用的原始值定位字节。新内容仍由 kiana_json 序列化。
    let (Ok(before), Ok(after)) = (
        serde_json::from_str::<IndexMap<String, &RawValue>>(current),
        serde_json::from_str::<IndexMap<String, &RawValue>>(written),
    ) else {
        return;
    };
    let mut replacements = Vec::new();
    for key in HOOK_TRUST_KEYS {
        if let (Some(old), Some(new)) = (before.get(key), after.get(key)) {
            let (old, new) = (old.get(), new.get());
            if old != new
                && let (Ok(old_value), Ok(new_value)) =
                    (kiana_json::parse(old), kiana_json::parse(new))
                && old_value == new_value
            {
                let start = new.as_ptr() as usize - written.as_ptr() as usize;
                replacements.push((start..start + new.len(), old));
            }
        }
    }
    replacements.sort_unstable_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, original) in replacements {
        written.replace_range(range, original);
    }
}

fn stringify_settings_with_version_first(mut value: Value) -> String {
    // JSON 序列化会把整数键提前，因此将首位版本字段单独序列化。
    value
        .as_object_mut()
        .expect("settings write requires an object")
        .shift_remove("settingsVersion");
    let body = kiana_json::stringify_pretty(&value, 2);
    let mut text = kiana_json::stringify_pretty(
        &serde_json::json!({ "settingsVersion": CURRENT_SETTINGS_VERSION }),
        2,
    );
    if body != "{}" {
        text.truncate(text.len() - "\n}".len());
        text.push(',');
        text.push_str(&body[1..]);
    }
    text
}

fn observed_settings_bytes<'a>(
    current: &'a str,
    path: Option<&Path>,
) -> Result<std::borrow::Cow<'a, [u8]>, SettingsStorageError> {
    // 存储回调提供 UTF-8 文本。可能发生有损解码时，持锁取回已知路径的源字节。
    match path {
        Some(path) if current.contains('\u{fffd}') => {
            storage::read_settings_bytes(path).map(std::borrow::Cow::Owned)
        }
        _ => Ok(std::borrow::Cow::Borrowed(current.as_bytes())),
    }
}

fn prepare_settings_for_write(content: &str) -> Result<(Value, bool), SettingsStorageError> {
    let mut value = kiana_json::js_parse::parse(&strip_bom(content))?;
    let version = settings_version(&value)?;
    ensure_supported_version(version)?;
    let backup = has_shell_aliases(&value);
    if version == 0 {
        migrate_settings(&mut value)?;
    } else if let Some(object) = value.as_object_mut() {
        migrate_shell(object);
    }
    Ok((value, backup))
}

/// `loadFromStorage` / `tryLoadFromStorage`：读取并迁移一个作用域。
///
/// 阶段：
/// 1. 借 `storage.with_lock` 以只读方式取当前内容（回调返回 `Ok(None)`，不会写回）；
///    文件不存在 → `Ok(None)`；文件内容为空串 → 空设置；加锁或读文件失败 → `Err`；
/// 2. 去 BOM、解析 JSON、在内存迁移到当前版本；任一步失败 → `Err`，错误处理（记录还是
///    保留旧值）由调用方决定；
/// 3. 顶层是 JSON 数组时先展开成下标键对象，再宽松反序列化成 [`Settings`]：TS 的
///    `deepMergeSettings` 对顶层值做 `{...base}`，数组会变成 `{"0":…}` 这样的对象。
///
/// 本函数**不**记录错误，也不修改 manager 状态。
fn try_load_from_storage(
    storage: &dyn SettingsStorage,
    scope: SettingsScope,
    path: Option<&Path>,
) -> StorageLayerLoad {
    let mut original_bytes = None;
    storage
        .with_lock(scope, &mut |current| {
            if let Some(current) = current {
                original_bytes = Some(observed_settings_bytes(current, path)?.into_owned());
            }
            Ok(None)
        })
        .map_err(|error| SettingsValueError::new(error.to_string()))?;

    let Some(original_bytes) = original_bytes else {
        return Ok(None);
    };
    if original_bytes.is_empty() {
        return Ok(Some(ScopeSnapshot {
            original_bytes: Some(original_bytes.into()),
            ..ScopeSnapshot::default()
        }));
    }

    let content = String::from_utf8_lossy(&original_bytes);
    let text = strip_bom(&content);
    let value = kiana_json::parse(&text).map_err(|error| {
        if path.is_some()
            && error.position.is_none()
            && error.message == "Unexpected end of JSON input"
        {
            let line = text.split(['\r', '\n']).count() - text.matches("\r\n").count();
            let last_line = text.rsplit(['\r', '\n']).next().unwrap_or_default();
            let column = last_line.encode_utf16().count() + 1;
            return SettingsValueError::new(format!(
                "{} (line {line} column {column})",
                error.message
            ));
        }
        SettingsValueError::new(error.message)
    })?;
    ScopeSnapshot::from_raw(migrate_scope_value(value)?, original_bytes).map(Some)
}

fn migrate_scope_value(mut value: Value) -> Result<Value, SettingsValueError> {
    if !value.is_object() {
        // 标量沿用原有错误文案，数组沿用旧作用域合并的下标展开规则。
        migrate_settings_for_load(&mut value)
            .map_err(|error| SettingsValueError::new(error.message))?;
        return Ok(Value::Object(spread_object(value)));
    }
    // 保留显式 null，供配置层区分非法信任值和缺失键。
    let has_null_hook_trust = value.get("hookTrust").is_some_and(Value::is_null);
    match migrate_to_current(&mut value) {
        Ok(_) | Err(VersioningError::TooNew { .. }) => {
            if has_null_hook_trust {
                value["hookTrust"] = Value::Null;
            }
            Ok(value)
        }
        Err(error) => Err(SettingsValueError::new(error.to_string())),
    }
}

// ---------------------------------------------------------------------------
// 原始值回落（类型与 schema 不符的已知设置）
// ---------------------------------------------------------------------------
//
// TS 的 getter 直接在 `JSON.parse` 出来的对象上取属性：已知字段的值即使类型不对
// （例如 `compaction.enabled: 0`、`extensions: ["/a", 3]`），getter 仍返回该值，`??`
// 只在 `null`/`undefined` 时回落默认值。Rust 的类型化字段容纳不了这些值，它们的原始
// JSON 保留在 [`Settings::extra`] 里；下面这组 helper 让 getter 在类型化字段缺失时读
// 原始值，并按 JS 语义（`Boolean(value)` / `Number(value)`）解释。

/// `Boolean(value)`。
fn js_truthy(value: &Value) -> bool {
    kiana_json::js_string::is_truthy(Some(value))
}

/// `settings[key][nestedKey]` 的原始值：`key` 不是 JSON 对象时视为不存在（可选链）。
fn nested_raw(settings: &Settings, key: &str, nested_key: &str) -> Option<Value> {
    nested_raw_at(settings, &[key, nested_key])
}

/// TS 的嵌套 setter 在严格模式下给 `settings[parentKey][propertyKey]` 赋值时，父值不可
/// 赋值所抛出的 `TypeError` 的等价物（`None` 表示可赋值）。
///
/// TS 有两种初始化父对象的写法，决定了哪些原始值会被替换成 `{}`：
/// - `if (!settings[key]) settings[key] = {}`（`nullish_replace = false`）：`null`/缺失
///   以及 **falsy** 原始值（`0`、`""`、`false`）都会被替换成 `{}`，可赋值；
/// - `settings[key] ??= {}`（`nullish_replace = true`）：只有 `null`/缺失会被替换，其它
///   原始值（包括 falsy 的 `0`、`""`、`false`）都会在下一行赋值时抛错。
///
/// 对象和数组是合法的赋值目标（数组的命名属性会被 `JSON.stringify` 忽略）。
///
/// 判定读的是 `settings.raw(parent_key)`：已解析的字段会重新序列化成对象，所以「父对象
/// 已成功解析」时永远可赋值；只有原始值仍是标量且按上述初始化规则不会被替换时才报错。
fn nested_parent_assignment_error(
    settings: &Settings,
    parent_key: &str,
    property_key: &str,
    nullish_replace: bool,
) -> Option<SettingsValueError> {
    let raw = settings.raw(parent_key)?;
    match raw {
        Value::Null | Value::Object(_) | Value::Array(_) => None,
        raw => {
            if !nullish_replace && !js_truthy(&raw) {
                return None;
            }
            // V8: `Cannot create property 'showImages' on number '42'`（`typeof` + `String(v)`）。
            Some(SettingsValueError::new(format!(
                "Cannot create property '{property_key}' on {} '{}'",
                kiana_json::js_string::js_typeof(&raw).as_str(),
                js_string_value(&raw)
            )))
        }
    }
}

/// 沿 `path` 逐层取属性（每层都必须是 JSON 对象，对应 TS 的可选链）。
fn nested_raw_at(settings: &Settings, path: &[&str]) -> Option<Value> {
    let (first, rest) = path.split_first()?;
    let mut current = settings.raw(first)?;
    for key in rest {
        match current {
            Value::Object(object) => current = object.get(*key)?.clone(),
            _ => return None,
        }
    }
    Some(current)
}

/// `settings[key] ?? default`：类型化值缺失时用原始值做 JS truthiness。
fn boolean_setting(settings: &Settings, key: &str, typed: Option<bool>, default: bool) -> bool {
    if let Some(value) = typed {
        return value;
    }
    match settings.raw(key) {
        None | Some(Value::Null) => default,
        Some(raw) => js_truthy(&raw),
    }
}

/// `settings[path...][key] ?? default`。
fn bounded_setting_integer(
    raw: Option<&Value>,
    path: &str,
    default: u64,
    min: u64,
    max: u64,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> u64 {
    let Some(raw) = raw else {
        return default;
    };
    let (effective, warning) = match raw.as_f64() {
        Some(value) if value.is_finite() => {
            let effective = value.trunc().clamp(min as f64, max as f64) as u64;
            let saturated = max == u64::MAX && value >= max as f64;
            let warning = (value != effective as f64 || saturated)
                .then(|| format!("{path} adjusted to {effective}"));
            (effective, warning)
        }
        _ => (
            default,
            Some(format!("{path} expects a number. Using {default}")),
        ),
    };
    if let Some(message) = warning {
        diagnostics.push(SettingsDiagnostic {
            kind: DiagnosticKind::Warning,
            message,
        });
    }
    effective
}

fn nested_boolean_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<bool>,
    default: bool,
) -> bool {
    if let Some(value) = typed {
        return value;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => default,
        Some(raw) => js_truthy(&raw),
    }
}

/// `Number(value)`（ECMAScript `ToNumber`）。
///
/// TS 的 getter 返回原始 JSON 值；Rust 的类型化 getter 只能返回 `f64`，因此按 `ToNumber`
/// 转成消费方做算术时得到的同一个数字（`[1]` → 1、`[]` → 0、`{}` → `NaN`、`"4"` → 4）。
fn js_number_coerce(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => kiana_json::parse_js_number(text),
        Value::Bool(flag) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        // `ToPrimitive(array)` = `join(",")`（null/undefined 元素变成空串）。
        Value::Array(items) => {
            let joined = items
                .iter()
                .map(|item| match item {
                    Value::Null => String::new(),
                    other => js_string_value(other),
                })
                .collect::<Vec<_>>()
                .join(",");
            kiana_json::parse_js_number(&joined)
        }
        // `ToPrimitive(object)` = `"[object Object]"` → NaN。
        Value::Object(_) => f64::NAN,
    }
}

/// `settings[key] ?? default`（数值语境）。
fn number_setting(settings: &Settings, key: &str, typed: Option<f64>, default: f64) -> f64 {
    if let Some(value) = typed {
        return value;
    }
    match settings.raw(key) {
        None | Some(Value::Null) => default,
        Some(raw) => js_number_coerce(&raw),
    }
}

/// `settings[path...][key] ?? default`（数值语境）。
fn nested_number_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<f64>,
    default: f64,
) -> f64 {
    if let Some(value) = typed {
        return value;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => default,
        Some(raw) => js_number_coerce(&raw),
    }
}

/// `settings[path...][key]`（数值语境，没有默认值）。
fn optional_nested_number_setting(
    settings: &Settings,
    path: &[&str],
    key: &str,
    typed: Option<f64>,
) -> Option<f64> {
    if typed.is_some() {
        return typed;
    }
    let mut full_path = path.to_vec();
    full_path.push(key);
    match nested_raw_at(settings, &full_path) {
        None | Some(Value::Null) => None,
        Some(raw) => Some(js_number_coerce(&raw)),
    }
}

/// 字符串数组：类型化字段缺失时按元素逐个解析原始数组（保留合法元素）。
///
/// TS 是 `[...(settings[key] ?? [])]`：数组展开保留原始元素（含非字符串，Rust 的
/// `Vec<String>` 表示不了）；字符串按**码点**展开（与数组展开的字符串迭代器一致）。
fn string_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<String>>,
) -> Vec<String> {
    if let Some(values) = typed {
        return values.clone();
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(text)) => text
            .chars()
            .map(|character| character.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// `string[] | undefined` 的同款回落（`getEnabledModels`）。
///
/// TS 的 `getEnabledModels()` 直接返回原始值（不校验、也不展开）：非数组值（字符串/数字）
/// 会原样返回。Rust 的 `Option<Vec<String>>` 表示不了，非数组一律 `None`（类型级偏差）。
fn optional_string_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<String>>,
) -> Option<Vec<String>> {
    if let Some(values) = typed {
        return Some(values.clone());
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        _ => None,
    }
}

/// `getNpmCommand()` 的回落：TS 是 `command ? [...command] : undefined`。
///
/// `??` 不适用——这里用的是 **truthiness**：空串 / `0` / `false` / `null` 都得到
/// `undefined`；非空字符串按码点展开（`[...\"npm\"]` → `[\"n\",\"p\",\"m\"]`）。
fn npm_command_setting(settings: &Settings) -> Option<Vec<String>> {
    if let Some(values) = &settings.npm_command {
        return Some(values.clone());
    }
    match settings.raw("npmCommand") {
        None | Some(Value::Null) => None,
        Some(raw) if !js_truthy(&raw) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
        ),
        Some(Value::String(text)) => Some(
            text.chars()
                .map(|character| character.to_string())
                .collect(),
        ),
        // 其它可迭代不了的值在 TS 里抛 `TypeError: ... is not iterable`；Rust 侧无对应初值。
        Some(_) => None,
    }
}

/// `PackageSource[]` 的回落：逐个元素反序列化，非法元素丢弃；字符串按码点展开。
fn package_source_array_setting(
    settings: &Settings,
    key: &str,
    typed: &Option<Vec<PackageSource>>,
) -> Vec<PackageSource> {
    if let Some(values) = typed {
        return values.clone();
    }
    match settings.raw(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect(),
        Some(Value::String(text)) => text
            .chars()
            .map(|character| PackageSource::Text(character.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

/// 字符串设置的真值语义（`if (!settings[key])`）：空串视为缺失。
fn truthy_string_setting(settings: &Settings, key: &str, typed: &Option<String>) -> Option<String> {
    match typed {
        Some(value) if !value.is_empty() => Some(value.clone()),
        Some(_) => None,
        None => match settings.raw(key) {
            Some(raw) if js_truthy(&raw) => Some(js_string_value(&raw)),
            _ => None,
        },
    }
}

/// `parseTimeoutSetting(value, settingName)`。
///
/// 先看类型化字段：`disabled` 映射成 `0`；`millis` 必须是有限非负数，否则生成逐字错误
/// `Invalid <name> setting: <String(value)>`。类型化字段缺失时读原始 JSON，解释规则复用
/// `http-dispatcher` 的 `parse_http_idle_timeout_ms`（字符串 `"disabled"`/数字等）。
/// 返回 `Ok(None)` 表示完全未设置：HTTP 空闲超时的调用方回落到
/// `DEFAULT_HTTP_IDLE_TIMEOUT_MS`，WebSocket 的调用方直接把它当 `Option` 返回。
///
/// `setting_name` 目前只允许 `"httpIdleTimeoutMs"` 与 `"websocketConnectTimeoutMs"`；
/// 映射用「非前者即后者」，新增设置项时必须同步修改这里。
fn timeout_setting(
    settings: &Settings,
    setting_name: &str,
) -> Result<Option<f64>, SettingsValueError> {
    let typed = match setting_name {
        "httpIdleTimeoutMs" => settings.http_idle_timeout_ms,
        _ => settings.websocket_connect_timeout_ms,
    };
    if let Some(typed) = typed {
        match typed {
            TimeoutSetting::Disabled => return Ok(Some(0.0)),
            TimeoutSetting::Millis(value) => {
                if value.is_finite() && value >= 0.0 {
                    return Ok(Some(js_floor(value)));
                }
                return Err(invalid_setting_error(
                    setting_name,
                    &js_string_number(value),
                ));
            }
        }
    }
    match settings.raw(setting_name) {
        Some(raw) => match parse_http_idle_timeout_ms(&raw) {
            Some(timeout_ms) => Ok(Some(timeout_ms)),
            None => Err(invalid_setting_error(setting_name, &js_string_value(&raw))),
        },
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::thread;

    use super::*;

    enum LoadStatus {
        Waiting(mpsc::Sender<()>),
        Finished,
    }

    struct PausedSettingsStorage {
        inner: InMemorySettingsStorage,
        paused_scope: SettingsScope,
        load_status: Mutex<Option<mpsc::Sender<LoadStatus>>>,
    }

    impl PausedSettingsStorage {
        fn new(paused_scope: SettingsScope) -> Self {
            Self {
                inner: InMemorySettingsStorage::new(),
                paused_scope,
                load_status: Mutex::new(None),
            }
        }

        fn set_contents(&self, scope: SettingsScope, contents: &str) {
            self.inner
                .with_lock(scope, &mut |_| Ok(Some(contents.to_string())))
                .unwrap();
        }
    }

    impl SettingsStorage for PausedSettingsStorage {
        fn with_lock(
            &self,
            scope: SettingsScope,
            callback: &mut SettingsLockCallback<'_>,
        ) -> Result<(), SettingsStorageError> {
            if scope == self.paused_scope {
                let load_status = self.load_status.lock().unwrap().take();
                if let Some(load_status) = load_status {
                    let (resume, released) = mpsc::channel();
                    load_status.send(LoadStatus::Waiting(resume)).unwrap();
                    let _ = released.recv();
                }
            }
            self.inner.with_lock(scope, callback)
        }
    }

    fn while_load_waits<T>(
        manager: &SettingsManager,
        storage: &PausedSettingsStorage,
        refresh: impl FnOnce(&SettingsManager) + Send,
        while_waiting: impl FnOnce(&SettingsManager) -> T,
    ) -> T {
        let (load_status, status) = mpsc::channel();
        *storage.load_status.lock().unwrap() = Some(load_status.clone());
        thread::scope(|threads| {
            let refresh = threads.spawn(move || {
                refresh(manager);
                let _ = load_status.send(LoadStatus::Finished);
            });
            let LoadStatus::Waiting(resume) = status.recv().unwrap() else {
                panic!("expected a storage read");
            };
            let observed = while_waiting(manager);
            resume.send(()).unwrap();
            refresh.join().unwrap();
            observed
        })
    }

    fn read_unblocked_settings(manager: &SettingsManager) -> Settings {
        // Fail immediately if the getter would deadlock against the paused load.
        let probe = manager.shared.state.try_read();
        assert!(probe.is_ok(), "settings state is locked during storage I/O");
        drop(probe);
        manager.get_settings()
    }

    #[test]
    fn reload_keeps_settings_readable_while_waiting_for_storage() {
        let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Global));
        storage.set_contents(SettingsScope::Global, r#"{"theme":"old"}"#);
        let manager = SettingsManager::from_storage(storage.clone());
        storage.set_contents(SettingsScope::Global, r#"{"theme":"new"}"#);

        let during = while_load_waits(
            &manager,
            &storage,
            |manager| {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(manager.reload());
            },
            read_unblocked_settings,
        );
        assert_eq!(during.theme.as_deref(), Some("old"));
        assert_eq!(manager.get_settings().theme.as_deref(), Some("new"));
    }

    #[test]
    fn set_project_trusted_keeps_settings_readable_while_waiting_for_storage() {
        let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Project));
        storage.set_contents(SettingsScope::Global, r#"{"theme":"user"}"#);
        storage.set_contents(SettingsScope::Project, r#"{"theme":"project"}"#);
        let manager = SettingsManager::from_storage_with_options(
            storage.clone(),
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );

        let during = while_load_waits(
            &manager,
            &storage,
            |manager| manager.set_project_trusted(true),
            read_unblocked_settings,
        );
        assert_eq!(during.theme.as_deref(), Some("user"));
        assert_eq!(manager.get_settings().theme.as_deref(), Some("project"));
    }

    #[test]
    fn revoking_project_trust_discards_a_pending_grant() {
        let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Project));
        storage.set_contents(SettingsScope::Project, r#"{"theme":"project"}"#);
        let manager = SettingsManager::from_storage_with_options(
            storage.clone(),
            SettingsManagerCreateOptions {
                project_trusted: Some(false),
            },
        );

        while_load_waits(
            &manager,
            &storage,
            |manager| manager.set_project_trusted(true),
            |manager| {
                assert!(manager.shared.state.try_write().is_ok());
                manager.set_project_trusted(false);
            },
        );
        assert!(!manager.is_project_trusted());
        assert_ne!(
            manager.resolved().origin("theme"),
            Some(ConfigLayerSource::Project)
        );
    }
}
