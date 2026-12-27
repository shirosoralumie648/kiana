//! Device configuration sharing and telemetry admission policies.

use serde::{Deserialize, Serialize};

/// Determines which telemetry pipelines may accept data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryPrivacyTier {
    /// 不接收任何遥测数据。
    Off,
    /// 只接收崩溃诊断和用量计费两类必要数据。
    #[default]
    Essential,
    /// 在 Essential 基础上加产品指标。
    Diagnostics,
    /// 接收全部遥测管道，包括审计记录。
    Full,
}

/// An independently gated telemetry pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryPipeline {
    /// 产品使用指标管道。
    ProductMetrics,
    /// 崩溃诊断管道。
    CrashDiagnostics,
    /// 用量计费管道。
    UsageBilling,
    /// Agent 审计记录管道。
    AgentAudit,
}

/// The explicitly selected scope for eligible configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharingScope {
    /// 只在当前设备内使用，不上传也不跨设备同步。
    #[default]
    PrivateDevice,
    /// 允许在当前账号的已授权设备之间同步。
    AccountSync,
    /// 允许在团队内共享。
    TeamShared,
    /// 只在临时会话期间存在，会话结束即丢弃。
    EphemeralOnly,
}

/// Determines admission by tier. The crash and billing pipelines accept redacted
/// aggregates, and the audit pipeline accepts redacted records. Producers must
/// apply those data constraints before submitting events.
pub const fn is_pipeline_enabled(tier: TelemetryPrivacyTier, pipeline: TelemetryPipeline) -> bool {
    use TelemetryPipeline::{AgentAudit, CrashDiagnostics, ProductMetrics, UsageBilling};
    use TelemetryPrivacyTier::{Diagnostics, Essential, Full, Off};

    match tier {
        Off => false,
        Essential => matches!(pipeline, CrashDiagnostics | UsageBilling),
        Diagnostics => matches!(pipeline, ProductMetrics | CrashDiagnostics | UsageBilling),
        Full => matches!(
            pipeline,
            ProductMetrics | CrashDiagnostics | UsageBilling | AgentAudit
        ),
    }
}

/// 记忆的归属与生命周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLayer {
    /// 用户账号内可选择跨设备同步的经验。
    UserGlobal,
    /// 仅在用户授权的项目中共享的经验。
    ProjectShared,
    /// 隔离在当前设备的路径、硬件或环境信息。
    DeviceLocal,
    /// 临时会话的内存状态，退出后丢弃。
    EphemeralSession,
}

/// Whether a setting is eligible to leave its originating device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigLayer {
    /// 可以离开本机的配置（跨设备同步）。
    PortableProfile,
    /// 只属于本机、不可外传的配置。
    MachineLocal,
}

/// Classifies canonical JSON keys and exact dotted field paths. Unknown keys
/// stay on the device, including descendants of allowlisted keys. `prompts`
/// and `themes` are resource paths. `theme` selects a theme, and `prompt`,
/// `systemPrompt`, `appendSystemPrompt`, and `generalPrompt` denote inline prompt text.
pub fn classify_setting_key(key: &str) -> ConfigLayer {
    match key {
        "model"
        | "modelPreference"
        | "defaultProvider"
        | "defaultModel"
        | "thinkingLevel"
        | "defaultThinkingLevel"
        | "modelThinkingLevels"
        | "enabledModels"
        | "fallbackModels"
        | "alwaysThinkingEnabled"
        | "fastMode"
        | "fastModePerSessionOptIn"
        | "textVerbosity"
        | "theme"
        | "colorScheme"
        | "fontSize"
        | "language"
        | "locale"
        | "ui.locale"
        | "keybindings"
        | "shortcuts"
        | "keyboardShortcuts"
        | "doubleEscapeAction"
        | "treeFilterMode"
        | "editorPaddingX"
        | "hideThinkingBlock"
        | "markdown.codeBlockIndent"
        | "markdown.mermaid"
        | "telemetryPrivacyTier"
        | "mcpToggles"
        | "prompt"
        | "generalPrompt"
        | "systemPrompt"
        | "appendSystemPrompt" => ConfigLayer::PortableProfile,
        _ => ConfigLayer::MachineLocal,
    }
}

/// Device policy. A missing sharing choice defaults to the current device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DeviceSyncConfig {
    /// 允许哪些遥测管道接收数据。
    pub telemetry_privacy_tier: TelemetryPrivacyTier,
    /// 配置可以在什么范围内共享；缺省只在本设备。
    pub sharing_scope: SharingScope,
}

impl DeviceSyncConfig {
    /// Checks if a setting key is eligible for private account sync. The caller
    /// validates the setting value and authorizes the destination device before transmission.
    pub fn can_sync_setting_key(&self, key: &str) -> bool {
        self.sharing_scope == SharingScope::AccountSync
            && classify_setting_key(key) == ConfigLayer::PortableProfile
    }

    /// Encodes the device policy with Kiana's canonical JSON writer.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let value = serde_json::to_value(self)?;
        Ok(kiana_json::stringify(&value))
    }

    /// Reads a device policy object using Kiana's JSON parser.
    pub fn from_json(json: &str) -> Result<Self, DeviceSyncConfigError> {
        let value = kiana_json::parse(json)?;
        if !value.is_object() {
            return Err(DeviceSyncConfigError::ExpectedObject);
        }
        Ok(serde_json::from_value(value)?)
    }
}

/// An invalid device policy document.
#[derive(Debug, thiserror::Error)]
pub enum DeviceSyncConfigError {
    /// 策略文档不是合法 JSON 时的解析错误。
    #[error("invalid device sync JSON: {0}")]
    Json(#[from] kiana_json::ParseError),
    /// 策略文档的顶层不是 JSON 对象。
    #[error("device sync config must be a JSON object")]
    ExpectedObject,
    /// 策略字段的类型或取值不符合 `DeviceSyncConfig` 的约定。
    #[error("invalid device sync config: {0}")]
    Config(#[from] serde_json::Error),
}
