//! 设置作用域、文件监听来源、编辑错误和已解析设置的类型。

use std::path::PathBuf;

use serde_json::Value;

use super::layers::{ConfigLayerSource, ConfigPaths};
use super::storage::SettingsStorageError;

/// 项目未受信时写项目设置抛出的逐字文案。
pub const PROJECT_NOT_TRUSTED_WRITE_MESSAGE: &str =
    "Project is not trusted; refusing to write project settings";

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

    pub(super) fn layer_source(self) -> ConfigLayerSource {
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

    pub(super) fn read_only_error(self) -> SettingsValueError {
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
    /// `projectTrusted`（文件与自定义存储缺省 `false`，内存构造器缺省 `true`）。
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
    pub(super) message: String,
    pub(super) conflict: Option<FingerprintConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FingerprintConflict {
    pub(super) actual: Option<String>,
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

    pub(super) fn from_edit_storage_error(error: SettingsStorageError) -> Self {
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
