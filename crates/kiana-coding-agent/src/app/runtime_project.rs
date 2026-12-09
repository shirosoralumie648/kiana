use super::permissions::install_default_mcp_sandbox_for_permissions;
use super::session_runtime::CreateRuntimeCaptures;
use super::support::lock_diagnostics;
use super::support::lock_map;
use super::support::lock_option;
use crate::cli::args::Mode;
use crate::cli::project_trust::ProjectTrustAdapter;
use crate::cli::project_trust::ProjectTrustEmitterAdapter;
use crate::cli::project_trust::ProjectTrustOptions;
use crate::cli::project_trust::create_project_trust_context_views;
use crate::migrations::migrate_project_extension_system;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::SettingsManagerCreateOptions;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_config::settings::layers::ConfigLayersError;
use kiana_config::trust::manager::has_trust_requiring_project_resources;
use kiana_config::trust::project_trust::AppMode;
use kiana_config::trust::project_trust::ProjectTrustContext as ConfigProjectTrustContext;
use kiana_config::trust::project_trust::ResolveProjectTrustedOptions;
use kiana_config::trust::project_trust::resolve_project_trusted;
use kiana_resources::loader::ResourceLoaderReloadOptions;
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

pub(super) struct RuntimeProject {
    pub(super) settings_manager: SettingsManager,
    pub(super) has_trust_requiring_resources: bool,
    pub(super) should_resolve_project_trust: bool,
    pub(super) diagnostics: Arc<Mutex<Vec<AgentSessionRuntimeDiagnostic>>>,
    pub(super) error: Arc<Mutex<Option<String>>>,
    pub(super) resource_loader_reload_options: Option<ResourceLoaderReloadOptions>,
}

pub(super) async fn prepare_runtime_project(
    captures: &CreateRuntimeCaptures,
    cwd: &str,
    agent_dir: &str,
    is_initial_runtime: bool,
    project_trust_context: Option<kiana_ext_api::events::ProjectTrustContext>,
) -> Result<RuntimeProject, AgentSessionRuntimeError> {
    let project_trust_diagnostics: Arc<Mutex<Vec<AgentSessionRuntimeDiagnostic>>> =
        Arc::new(Mutex::new(Vec::new()));
    // TS 的 `resolveProjectTrust` 回调里 `trustStore.get/set` 抛出的异常会让 `reload()`
    // 拒绝，进而 `createAgentSessionServices`/`createRuntime` 拒绝（main 未捕获 → 退出 1）。
    // kiana-resources 的回调签名返回 `bool`（所有单元共用），因此这里把第一个错误存进槽位，
    // 等 reload 返回后立刻以 `createRuntime` 错误的形式抛出；不计入 diagnostics。
    let project_trust_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // 优先使用缓存及显式覆盖。有项目资源时，未决的信任交给资源加载阶段裁决。
    let project_trust = lock_map(&captures.project_trust_by_cwd)
        .get(cwd)
        .copied()
        .or(captures.parsed.project_trust_override);
    let has_trust_requiring_resources =
        !captures.parsed.ephemeral && has_trust_requiring_project_resources(cwd);
    let should_resolve_project_trust = project_trust.is_none() && has_trust_requiring_resources;
    let project_trusted = project_trust.unwrap_or(!has_trust_requiring_resources);
    if project_trust == Some(true) {
        migrate_project_extension_system(Path::new(cwd));
    }

    let settings_cwd = cwd.to_owned();
    let settings_agent_dir = agent_dir.to_owned();
    let settings_policy = captures.settings_policy;
    let runtime_settings_manager = tokio::task::spawn_blocking(move || {
        SettingsManager::create_with_policy_and_options(
            &settings_cwd,
            &settings_agent_dir,
            settings_policy,
            SettingsManagerCreateOptions {
                project_trusted: Some(project_trusted),
            },
        )
    })
    .await
    .map_err(|error| AgentSessionRuntimeError::Other(format!("Error loading settings: {error}")))?;
    if let Some(layer) = &captures.cli_layer {
        runtime_settings_manager.set_cli_overrides(layer.value.clone());
    }
    runtime_settings_manager.set_profile_selector(captures.profile_selector.clone());
    if let Some(error @ ConfigLayersError::UnknownPolicyPlanningKey(_)) =
        runtime_settings_manager.resolve_error()
    {
        return Err(AgentSessionRuntimeError::Other(error.to_string()));
    }
    if !should_resolve_project_trust && let Some(error) = runtime_settings_manager.profile_error() {
        return Err(AgentSessionRuntimeError::Other(error.to_string()));
    }
    // 进程级默认 MCP 沙箱必须在真正加载扩展之前安装，但必须用**信任结论已知**的
    // manager：启动期 `SettingsManager::create` 默认信任项目，会把未受信仓库里的
    // `permissions.mode: bypass` 应用到所有 stdio MCP 子进程。这里 `project_trusted`
    // 为 false 时项目层被忽略，且 managed/企业层照常生效（fail-closed）。
    let runtime_settings_manager = if captures.parsed.ephemeral {
        if let Some(error @ ConfigLayersError::PolicyVersionTooNew { .. }) =
            runtime_settings_manager.resolve_error()
        {
            return Err(AgentSessionRuntimeError::Other(error.to_string()));
        }
        runtime_settings_manager
            .check_user_settings_loaded()
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
        crate::ephemeral::EphemeralPolicy::runtime_settings(&runtime_settings_manager)
    } else {
        if captures.parsed.mode != Some(Mode::Acp) {
            let args = captures.parsed.clone();
            let settings = runtime_settings_manager.clone();
            let cwd = cwd.to_owned();
            tokio::task::spawn_blocking(move || {
                install_default_mcp_sandbox_for_permissions(&args, &settings, &cwd);
            })
            .await
            .map_err(|error| {
                AgentSessionRuntimeError::Other(format!("cannot probe the MCP sandbox: {error}"))
            })?;
        }
        runtime_settings_manager
    };
    // 需要询问的情况下 `project_trusted` 为 `false`：本次加载不应用项目设置。确认结果
    // 随后写入 `project_trust_by_cwd`；后续对同一 cwd 的工厂调用可以用缓存值重建实例。

    let resource_loader_reload_options = if should_resolve_project_trust {
        Some(project_trust_reload_options(
            captures,
            cwd,
            is_initial_runtime,
            project_trust_context,
            &project_trust_diagnostics,
            &project_trust_error,
        ))
    } else {
        None
    };
    Ok(RuntimeProject {
        settings_manager: runtime_settings_manager,
        has_trust_requiring_resources,
        should_resolve_project_trust,
        diagnostics: project_trust_diagnostics,
        error: project_trust_error,
        resource_loader_reload_options,
    })
}

fn project_trust_reload_options(
    captures: &CreateRuntimeCaptures,
    cwd: &str,
    is_initial_runtime: bool,
    project_trust_context: Option<kiana_ext_api::events::ProjectTrustContext>,
    project_trust_diagnostics: &Arc<Mutex<Vec<AgentSessionRuntimeDiagnostic>>>,
    project_trust_error: &Arc<Mutex<Option<String>>>,
) -> ResourceLoaderReloadOptions {
    // 阶段 2：只有需要解析信任时才安装回调。回调在资源加载过程中被调用，结论写入共享
    // 缓存，并可能产生 Warning 诊断。回调签名不能返回 `Result`，失败只能记进
    // `project_trust_error`，由本函数在 `create_agent_session_services` 返回后优先转成
    // createRuntime 错误（对应 TS 在 reload 中途抛异常）。
    let trust_cwd = cwd.to_owned();
    let trust_store = captures.trust_store.clone();
    let startup_settings_manager = captures.startup_settings_manager.clone();
    let project_trust_by_cwd = Arc::clone(&captures.project_trust_by_cwd);
    let trust_diagnostics = Arc::clone(project_trust_diagnostics);
    let trust_error = Arc::clone(project_trust_error);
    let trust_override = captures.parsed.project_trust_override;
    let default_project_trust = Some(startup_settings_manager.get_default_project_trust());
    let app_mode = captures.app_mode;
    let trust_prompt_mode = captures.trust_prompt_mode;
    let output = captures.output.clone();
    let supplied_context = project_trust_context;
    ResourceLoaderReloadOptions {
        resolve_project_trust: Some(Box::new(move |extensions_result| {
            let trust_cwd = trust_cwd.clone();
            let trust_store = trust_store.clone();
            let startup_settings_manager = startup_settings_manager.clone();
            let project_trust_by_cwd = Arc::clone(&project_trust_by_cwd);
            let trust_diagnostics = Arc::clone(&trust_diagnostics);
            let trust_error = Arc::clone(&trust_error);
            let output = output.clone();
            let supplied_context = supplied_context.clone();
            Box::pin(async move {
                let views = create_project_trust_context_views(ProjectTrustOptions {
                    cwd: trust_cwd.clone(),
                    mode: if is_initial_runtime {
                        trust_prompt_mode
                    } else {
                        app_mode
                    },
                    settings_manager: startup_settings_manager,
                    has_ui: is_initial_runtime && trust_prompt_mode == AppMode::Interactive,
                    output,
                });
                let (extension_context, config_context) = match supplied_context {
                    Some(context) => {
                        let config_context = ConfigProjectTrustContext {
                            has_ui: context.has_ui,
                            ui: Some(Arc::new(ProjectTrustAdapter::new(context.ui.clone()))),
                        };
                        (context, config_context)
                    }
                    None => (views.extension, views.config),
                };
                #[allow(clippy::arc_with_non_send_sync, reason = "thread-local Arc API")]
                let emitter = Arc::new(ProjectTrustEmitterAdapter::new(
                    extensions_result,
                    extension_context,
                ));
                let diagnostics = Arc::clone(&trust_diagnostics);
                let resolved = resolve_project_trusted(ResolveProjectTrustedOptions {
                    cwd: trust_cwd.clone(),
                    trust_store,
                    trust_override,
                    default_project_trust,
                    project_trust_context: config_context,
                    emit_project_trust: Some(emitter),
                    on_extension_error: Some(Arc::new(move |message: &str| {
                        lock_diagnostics(&diagnostics).push(AgentSessionRuntimeDiagnostic::new(
                            DiagnosticKind::Warning,
                            message.to_string(),
                        ));
                    })),
                })
                .await;
                let trusted = match resolved {
                    Ok(trusted) => trusted,
                    Err(error) => {
                        // TS 在这里抛出；记录首个错误，由 `create_runtime_factory`
                        // 在 reload 返回后转成 createRuntime 的拒绝（不写 `Aborted`
                        // 类诊断，也不缓存该 cwd 的信任结果）。
                        let mut slot = lock_option(&trust_error);
                        if slot.is_none() {
                            *slot = Some(error.to_string());
                        }
                        return false;
                    }
                };
                if trusted {
                    migrate_project_extension_system(Path::new(&trust_cwd));
                }
                lock_map(&project_trust_by_cwd).insert(trust_cwd, trusted);
                trusted
            })
        })),
    }
}
