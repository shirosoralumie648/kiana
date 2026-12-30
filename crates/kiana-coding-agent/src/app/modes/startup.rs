//! 启动校验的输入参数。

use super::*;

pub(super) struct StartupValidation<'a> {
    pub(super) migrations: &'a mut MigrationResult,
    pub(super) app_mode: AppMode,
    pub(super) settings_manager: &'a SettingsManager,
    pub(super) session_cwd: &'a str,
    pub(super) diagnostics: &'a RuntimeDiagnostics,
    pub(super) missing_required_model: Option<String>,
    pub(super) models_config_error: Option<&'a str>,
    pub(super) output: &'a Output,
}
