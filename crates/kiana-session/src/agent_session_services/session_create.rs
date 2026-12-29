//! Session construction from host services.

use super::*;

/// Create a session with a host-provided continuity fallback (for example, interactive checkpoints).
pub async fn create_agent_session_from_services_with_continuity_default(
    options: CreateAgentSessionFromServicesOptions,
    extensions: SessionRuntimeExtensions,
    continuity_default: Option<crate::continuity::ContinuityOptions>,
) -> Result<CreateAgentSessionResult, crate::sdk::CreateAgentSessionError> {
    create_agent_session_from_services_inner(options, extensions, continuity_default, None).await
}

/// Constructs a session with the host's explicit model/thinking provenance.
#[doc(hidden)]
pub async fn create_agent_session_from_services_with_startup_source(
    options: CreateAgentSessionFromServicesOptions,
    extensions: SessionRuntimeExtensions,
    continuity_default: Option<crate::continuity::ContinuityOptions>,
    takeover_source: (bool, bool),
) -> Result<CreateAgentSessionResult, crate::sdk::CreateAgentSessionError> {
    create_agent_session_from_services_inner(
        options,
        extensions,
        continuity_default,
        Some(takeover_source),
    )
    .await
}

async fn create_agent_session_from_services_inner(
    options: CreateAgentSessionFromServicesOptions,
    extensions: SessionRuntimeExtensions,
    continuity_default: Option<crate::continuity::ContinuityOptions>,
    takeover_source: Option<(bool, bool)>,
) -> Result<CreateAgentSessionResult, crate::sdk::CreateAgentSessionError> {
    let settings = options.services.settings_manager.get_settings();
    let loop_overrides = options
        .loop_guard_overrides
        .as_ref()
        .filter(|overrides| **overrides != LoopGuardOverrides::default());
    let loop_guard = match (options.loop_guard, loop_overrides) {
        (Some(guard), None) => Some(guard),
        (guard, overrides) => {
            let base = guard
                .as_ref()
                .map(|guard| {
                    guard
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .config()
                        .clone()
                })
                .or_else(|| loop_guard_config_from_settings(&settings));
            // 仅通过设置禁用时沿用无句柄的行为，显式禁用则保留配置。
            let keep_disabled_handle = guard.is_some()
                || overrides.is_some_and(|overrides| overrides.enabled == Some(false));
            merge_loop_guard_config(base, None, overrides)
                .filter(|config| config.enabled || keep_disabled_handle)
                .map(|config| Arc::new(Mutex::new(LoopGuard::new(config))))
        }
    };
    let budget_config = merge_budget_config(
        budget_config_from_settings(&settings),
        options.budget_config,
        options.budget_overrides.as_ref(),
    );
    let session_options = CreateAgentSessionOptions {
        remote_tools: extensions.remote_tools,
        cwd: Some(options.services.cwd.clone()),
        agent_dir: Some(options.services.agent_dir.clone()),
        model_runtime: Some(options.services.model_runtime.clone()),
        account_binding: extensions.account_binding,
        settings_manager: Some(options.services.settings_manager.clone()),
        resource_loader: Some(Arc::clone(&options.services.resource_loader)),
        session_manager: Some(options.session_manager),
        model: options.model,
        skip_default_model_discovery: extensions.skip_default_model_discovery,
        thinking_level: options.thinking_level,
        scoped_models: options.scoped_models,
        tools: options.tools,
        exclude_tools: options.exclude_tools,
        no_tools: options.no_tools,
        host_only_tool_names: extensions.host_only_tool_names,
        structured_output_schema: extensions.structured_output_schema,
        cli_agent_definitions: extensions.cli_agent_definitions,
        ide_runtime: extensions.ide_runtime,
        git_status_snapshot: extensions.git_status_snapshot,
        custom_tools: options.custom_tools,
        session_start_event: options.session_start_event,
        loop_guard,
        budget_config,
        memory_enabled_override: extensions.memory_enabled_override,
        continuity_default,
        ..Default::default()
    };
    Box::pin(create_agent_session_with_env(
        session_options,
        options.services.effective_env,
        takeover_source,
    ))
    .await
}
