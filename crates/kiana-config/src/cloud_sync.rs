//! Device configuration sharing and telemetry admission policies.

pub use kiana_protocol::mesh_sync::policy::{
    ConfigLayer, DeviceSyncConfig, DeviceSyncConfigError, SharingScope, TelemetryPipeline,
    TelemetryPrivacyTier, classify_setting_key, is_pipeline_enabled,
};
