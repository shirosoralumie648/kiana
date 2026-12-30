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
//! # 模块职责
//!
//! 这里是 `SettingsManager` 门面：把「两个作用域的内存快照 + 选择性写盘 + 加载/迁移」
//! 编排成一个可克隆、可从任意线程同步读取的对象。字段类型与宽松解析在 `schema`，
//! 默认值在 `defaults`，旧格式迁移在 `migrations`，文件锁与 I/O 在 `storage`。
//! `manager_persistence` 负责选择性写盘及 `global_settings_load_error` 写入抑制，
//! `manager_key_validation` 负责单键校验，`manager_reload` 处理外部变更与重载。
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
//! [`SettingsScope`] / [`SettingsError`] → `merge`（深度合并）→ `manager_state`（状态）
//! → `manager`（构造）→ `manager_writes` 与 `manager_persistence`（写路径）。
//! 类型化 getter 的原始值回落实现在 `raw_values`。
//!
//! # 修改这里会影响谁
//!
//! `kiana-session`、`kiana-interactive`、`kiana-coding-agent` 等 crate 持有
//! [`SettingsManager`]，通过公开 API（构造、getter/setter、`reload`/`flush`）使用它；
//! `settings.json` 的键序与「无结尾换行」被 `settings_manager_bug.rs` 的逐字节黄金用例
//! 覆盖。

pub mod audit;
mod background;
mod work_context;
mod work_engagement;
// 发布入口在 schema 模块中追加规划配置，沿用现有字段元数据。
#[allow(dead_code)]
#[path = "schema_meta.rs"]
mod base_schema_meta;
pub mod cli_overrides;
pub mod compaction;
pub mod defaults;
pub mod deprecated;
pub mod diagnostics;
pub mod editor;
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
pub mod status;
pub mod storage;
pub mod strict;
pub mod tools;
mod validation_tips;
pub mod versioning;
pub mod watch;

pub use background::{BackgroundModelSetting, BackgroundSettings};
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
pub use work_context::{
    WorkContextCompiler, WorkContextControls, WorkContextEdits, WorkIntervention,
};
pub use work_engagement::{WorkEngagementPolicy, WorkEngagementSettings};

mod manager;
mod manager_file_loading;
mod manager_key_edit;
mod manager_key_validation;
mod manager_layers;
mod manager_migration;
mod manager_model;
mod manager_model_runtime;
mod manager_overrides;
mod manager_permissions;
mod manager_persistence;
mod manager_reload;
mod manager_resources;
mod manager_runtime;
mod manager_shell;
mod manager_state;
mod manager_telemetry;
mod manager_terminal;
mod manager_types;
mod manager_ui;
mod manager_writes;
mod merge;
mod raw_values;

pub use crate::settings::defaults::NotificationsDefaults as EffectiveNotificationsSettings;

pub use crate::settings::layer_view::{ConfigLayerView, ConfigLayerViewEntry};

pub use crate::settings::layers::{ConfigLayersError, ConfigPaths};

pub use crate::settings::profiles::{ProfileSelector, ProfileSelectorOrigin};
// `settings-manager.ts` 的 `export type { ... } from "./settings-schema.ts"` 面：
// 下游可以写 `kiana_config::settings::Settings`（与 TS 同名），也可以走 `settings::schema`。
pub use crate::settings::schema::{
    AccessibilitySettings, AccessibilitySettingsInput, DiffSettings, DiffSettingsInput,
    PasteSettings, PasteSettingsInput, StatusLineSettings, StatusLineSettingsInput, StatusLineType,
    TerminalTitleSettings, TerminalTitleSettingsInput, WorkbenchSettings, WorkbenchSettingsInput,
};
pub use crate::settings::schema::{
    BranchSummarySettings, CacheRetentionMode, CacheWarmingMode, CheckpointRetentionSettings,
    CodemodeMode, CodemodeSettings, CompactionModelOverride, CompactionSettings,
    CredentialsSettings, CredentialsStoreMode, DefaultProjectTrust, DoubleEscapeAction,
    FullscreenExitOutput, FullscreenScrollbar, FullscreenWheelScrollLines, HttpSettings,
    ImageSettings, MarkdownSettings, MermaidRenderingMode, ModelThinkingLevel,
    NotificationsSettings, OtlpLogsSignalSettingsInput, OtlpSignalSettingsInput, PackageSource,
    ProviderRetrySettings, QuietStartup, RetrySettings, SessionRetentionSettings,
    SessionRetentionSettingsInput, SessionShareDestination, Settings, SteeringMode,
    TelemetrySettingsInput, TerminalImagesSetting, TerminalSettings, TextVerbositySetting,
    ThinkingBudgetsSettings, TimeoutSetting, ToolsSettings, TransportSetting, TreeFilterMode,
    TuiMode, UiSettings, UpdatesSettingsInput, WarningSettings, WebSettings,
    parse_checkpoint_retention,
};
pub use crate::settings::schema::{
    MemoryExtractionSettings, MemoryLimitsSettings, MemoryRecallSettings, MemoryScopesSettings,
    MemorySettings, MemoryWritesSettings,
};

pub use manager::SettingsManager;
use manager_file_loading::migrate_scope_value;
pub use manager_key_validation::split_settings_key_path;
use manager_migration::reject_local_migration_symlink;
pub use manager_model::effective_default_thinking_level;
pub use manager_types::{
    FingerprintExpectation, KeyValueInfo, PROJECT_NOT_TRUSTED_WRITE_MESSAGE,
    ResolvedBranchSummarySettings, ResolvedProviderRetrySettings, ResolvedRetrySettings,
    SetOutcome, SettingsError, SettingsManagerCreateOptions, SettingsScope, SettingsValueError,
    SettingsWatchSource,
};
#[allow(deprecated)]
pub use merge::deep_merge_settings;
pub(crate) use raw_values::js_string_number;
use raw_values::nested_boolean_setting;

/// `CACHE_WARMING_MODES`（合法值的顺序即 `includes` 检查的集合）。
pub const CACHE_WARMING_MODES: [CacheWarmingMode; 3] = [
    CacheWarmingMode::Off,
    CacheWarmingMode::Streaming,
    CacheWarmingMode::Idle,
];

/// `CACHE_RETENTION_MODES`（合法值的顺序即 `includes` 检查的集合）。
pub const CACHE_RETENTION_MODES: [CacheRetentionMode; 3] = [
    CacheRetentionMode::Auto,
    CacheRetentionMode::FiveMinutes,
    CacheRetentionMode::OneHour,
];

#[cfg(test)]
mod tests;
