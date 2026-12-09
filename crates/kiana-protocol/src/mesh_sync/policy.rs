//! Device configuration sharing and telemetry admission policies.

use serde::{Deserialize, Serialize};

/// Determines which telemetry pipelines may accept data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryPrivacyTier {
    Off,
    #[default]
    Essential,
    Diagnostics,
    Full,
}

/// An independently gated telemetry pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryPipeline {
    ProductMetrics,
    CrashDiagnostics,
    UsageBilling,
    AgentAudit,
}

/// The explicitly selected scope for eligible configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharingScope {
    #[default]
    PrivateDevice,
    AccountSync,
    TeamShared,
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
    PortableProfile,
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
    pub telemetry_privacy_tier: TelemetryPrivacyTier,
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
    #[error("invalid device sync JSON: {0}")]
    Json(#[from] kiana_json::ParseError),
    #[error("device sync config must be a JSON object")]
    ExpectedObject,
    #[error("invalid device sync config: {0}")]
    Config(#[from] serde_json::Error),
}
