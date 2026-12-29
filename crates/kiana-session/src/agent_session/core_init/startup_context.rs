//! 按本地或远端工作区选择读取状态，并依据开关、配置和会话头创建连续性运行时。

use super::*;

pub(super) fn read_registry(remote: bool) -> Arc<ReadStateRegistry> {
    Arc::new(if remote {
        ReadStateRegistry::new_remote()
    } else {
        ReadStateRegistry::new()
    })
}

pub(super) fn startup_continuity(
    settings_manager: &SettingsManager,
    settings: &kiana_config::settings::schema::Settings,
    continuity_options: Option<ContinuityOptions>,
    continuity_disabled: bool,
    header: &serde_json::Value,
) -> Option<Arc<ContinuityRuntime>> {
    let continuity_setting = settings.raw("continuity");
    let mut continuity_options = match continuity_options {
        _ if continuity_disabled => None,
        Some(options) => Some(options.with_env_overrides()),
        None if continuity_setting.is_some() => {
            ContinuityOptions::from_settings(continuity_setting.as_ref())
                .map(ContinuityOptions::with_env_overrides)
        }
        None => ContinuityOptions::from_env(),
    };
    // 在创建连续性运行时前注入 settings 校验后的后台并发上限与输出保留期。
    if let Some(options) = continuity_options.as_mut() {
        let background = settings_manager.get_background_settings();
        options.background_max_concurrency = Some(background.max_concurrency);
        options.background_retention_ms = Some(background.retention_ms);
    }
    continuity_options.map(|options| ContinuityRuntime::for_header(options, header))
}

pub(super) fn session_execution_refusal(
    session_manager: &mut SessionManager,
    continuity: Option<&ContinuityRuntime>,
) -> Option<String> {
    // I-02：先取 writer lease 再取 execution claim，被拒绝的进程不得写合成 tool result，Busy 路径零写入。
    let writer_lease_refusal = session_manager
        .acquire_existing_writer_lease()
        .err()
        .map(|error| error.to_string());
    writer_lease_refusal.or_else(|| {
        continuity.and_then(|runtime| {
            runtime
                .begin_session(session_manager.get_session_id())
                .err()
        })
    })
}
