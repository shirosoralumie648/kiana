//! 为当前项目组装资源加载器和工具工厂，将 MCP、IDE 和工作区能力交给会话服务。

use super::account_auth::account_auth_context;
use super::extension_host::{ExtensionSources, HostedResources};
use super::mcp_permissions::prepare_mcp_extension;
use super::permissions::mcp_sandbox;
use super::runtime_project::RuntimeProject;
use super::session_runtime::CreateRuntimeCaptures;
use super::session_runtime::IdeRuntimes;
use super::support::abort_scope_with_timeout;
use super::support::lock_map;
use super::support::lock_option;
use super::support::process_cwd;
use crate::cli::args::Args;
use crate::cli::auth_status::read_auth_json;
use kiana_config::auth::models_store::InMemoryCodingAgentModelsStore;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};
use kiana_config::settings::IdeSettings;
use kiana_config::settings::SettingsManager;
use kiana_ext_api::types::{ExtensionFactory, InlineExtension};
use kiana_extensions::builtins::{
    McpExtensionOptions, XlsxFormGuard, create_mcp_extension, create_xlsx_form_extension_with_guard,
};
use kiana_resources::loader::DefaultResourceLoaderOptions;
use kiana_session::agent_session::sandbox_config::SandboxEnvSnapshot;
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::agent_session_services::CreateAgentSessionServicesOptions;
use kiana_session::agent_session_services::create_agent_session_services;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

type RedirectEvaluator = Arc<
    Mutex<
        Option<
            Arc<
                dyn Fn(&kiana_policy::PermissionRequest) -> Option<kiana_policy::PermissionDecision>
                    + Send
                    + Sync,
            >,
        >,
    >,
>;

pub(super) struct RuntimeIntegrations {
    pub(super) redirect_evaluator: RedirectEvaluator,
    pub(super) ide_runtime: Arc<OnceLock<Arc<crate::ide::IdeRuntime>>>,
}

pub(super) async fn load_runtime_services(
    captures: &mut CreateRuntimeCaptures,
    project: &mut RuntimeProject,
    cwd: &str,
    agent_dir: &str,
    xlsx_guard: Option<XlsxFormGuard>,
) -> Result<(AgentSessionServices, RuntimeIntegrations), AgentSessionRuntimeError> {
    let runtime_settings_manager = project.settings_manager.clone();
    let should_resolve_project_trust = project.should_resolve_project_trust;
    let (extension_factories, integrations) =
        runtime_extensions(captures, cwd, &runtime_settings_manager, xlsx_guard);
    let credential_settings = runtime_settings_manager.clone();
    let credential_agent_dir = kiana_core::paths::resolve_path(
        agent_dir,
        &process_cwd(),
        &kiana_core::paths::PathInputOptions::default(),
    );
    let auth_path = Path::new(&credential_agent_dir)
        .join("auth.json")
        .to_string_lossy()
        .into_owned();
    let ephemeral = captures.parsed.ephemeral;
    let validate_auth_file = || {
        use kiana_config::settings::CredentialsStoreMode::{Auto, File};

        if !ephemeral && matches!(credential_settings.get_credentials_store(), File | Auto) {
            read_auth_json(Path::new(&auth_path))
                .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
        }
        Ok::<_, AgentSessionRuntimeError>(())
    };
    if !should_resolve_project_trust {
        validate_auth_file()?;
    }
    let model_runtime = if let Some(credentials) = captures.temporary_credentials.clone() {
        Some(
            ModelRuntime::create(CreateModelRuntimeOptions {
                credentials: Some(credentials),
                auth_context: Some(account_auth_context(&runtime_settings_manager)),
                models_path: ModelsPathOption::Disabled,
                models_store: Some(Arc::new(InMemoryCodingAgentModelsStore::new())),
                ..Default::default()
            })
            .await
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?,
        )
    } else {
        None
    };
    let parsed = &captures.parsed;
    let extension_host = (!parsed.ephemeral).then(|| {
        let sources = ExtensionSources::new(
            cwd,
            agent_dir,
            runtime_settings_manager.clone(),
            !parsed.no_extensions,
            &captures.resolved_extension_paths,
        );
        let host = sources
            .prepare_runtime_host(!parsed.help && !parsed.version && parsed.list_models.is_none());
        (sources, host)
    });
    let mut reload_options = project.resource_loader_reload_options.take();
    if let Some((sources, host)) = &extension_host {
        reload_options = sources.with_project_trust(host, reload_options);
    }
    // Keep resource loading out of the credential scope's inline future state.
    let create_services = Box::pin(create_agent_session_services(
        CreateAgentSessionServicesOptions {
            cwd: cwd.to_owned(),
            agent_dir: Some(agent_dir.to_owned()),
            settings_manager: Some(runtime_settings_manager),
            model_runtime,
            model_runtime_signal: None,
            model_runtime_signal_factory: Some(|| abort_scope_with_timeout(15_000)),
            extension_flag_values: Some(captures.parsed.unknown_flags.clone()),
            resource_loader_options: Some(runtime_resource_options(captures, extension_factories)),
            resource_loader_reload_options: reload_options,
        },
    ));
    let services = ModelRuntime::with_credential_settings(
        auth_path.clone(),
        credential_settings.clone(),
        create_services,
    )
    .await;
    // 项目信任解析抛错优先于 reload 自身的失败（TS 在 reload 中途抛出，后续步骤不再执行）。
    if let Some(message) = lock_option(&project.error).take() {
        return Err(AgentSessionRuntimeError::Other(message));
    }
    if should_resolve_project_trust {
        validate_auth_file()?;
    }
    let mut services =
        services.map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    if let Some((sources, host)) = extension_host {
        services.resource_loader = HostedResources::wrap(sources, host, services.resource_loader);
    }
    Ok((services, integrations))
}

fn runtime_resource_options(
    captures: &mut CreateRuntimeCaptures,
    extension_factories: Vec<InlineExtension>,
) -> DefaultResourceLoaderOptions {
    DefaultResourceLoaderOptions {
        additional_extension_paths: std::mem::take(&mut captures.resolved_extension_paths),
        additional_skill_paths: std::mem::take(&mut captures.resolved_skill_paths),
        additional_prompt_template_paths: std::mem::take(
            &mut captures.resolved_prompt_template_paths,
        ),
        additional_theme_paths: std::mem::take(&mut captures.resolved_theme_paths),
        additional_instruction_dirs: captures.parsed.add_dirs.clone(),
        no_extensions: captures.parsed.no_extensions,
        disabled_builtin_extensions: if captures.parsed.no_mcp {
            vec!["mcp".to_string()]
        } else {
            Vec::new()
        },
        no_skills: captures.parsed.no_skills,
        no_prompt_templates: captures.parsed.no_prompt_templates,
        no_themes: captures.parsed.no_themes,
        no_context_files: captures.parsed.no_context_files,
        system_prompt: captures.parsed.system_prompt.clone(),
        append_system_prompt: captures.parsed.append_system_prompt.clone(),
        extension_factories,
        ..Default::default()
    }
}

pub(super) fn remote_workspace_enabled(args: &Args) -> bool {
    args.remote.is_some()
        && crate::cli::args::remote_availability_error(args).is_none()
        && !args.help
        && args.list_models.is_none()
}

fn runtime_extensions(
    captures: &mut CreateRuntimeCaptures,
    cwd: &str,
    runtime_settings_manager: &SettingsManager,
    mut xlsx_guard: Option<XlsxFormGuard>,
) -> (Vec<InlineExtension>, RuntimeIntegrations) {
    // 阶段 3：创建会话服务（设置、模型运行时、资源加载器）。CLI 的扩展/技能/提示词/
    // 主题路径在这一步并入资源加载；`--no-mcp` 通过禁用内置 `"mcp"` 扩展实现。
    let redirect_evaluator: RedirectEvaluator = Arc::new(Mutex::new(None));
    if captures.parsed.ephemeral {
        return (
            Vec::new(),
            RuntimeIntegrations {
                redirect_evaluator,
                ide_runtime: Arc::new(OnceLock::new()),
            },
        );
    }
    let redirect_evaluator_for_web = Arc::clone(&redirect_evaluator);
    let redirect_cwd = PathBuf::from(cwd);
    let redirect_url_check: crate::web::http::RedirectUrlCheck = Arc::new(move |target| {
        let evaluator = redirect_evaluator_for_web
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(evaluator) = evaluator else {
            return Ok(());
        };
        let request = kiana_policy::PermissionRequest::from_tool_call(
            "web_fetch",
            &serde_json::json!({ "url": target.as_str() }),
            &redirect_cwd,
        );
        match evaluator(&request) {
            None | Some(kiana_policy::PermissionDecision::Allow { .. }) => Ok(()),
            Some(
                kiana_policy::PermissionDecision::Deny { reason, .. }
                | kiana_policy::PermissionDecision::Ask { reason, .. },
            ) => Err(reason),
        }
    });
    // `--remote` sessions run read/grep on the remote host, so web_fetch must not
    // advertise client-local saved files; mirror `connect_remote_workspace`.
    let remote_workspace = remote_workspace_enabled(&captures.parsed);
    let mut extension_factories: Vec<InlineExtension> =
        std::mem::take(&mut captures.extension_factories)
            .into_iter()
            .map(|mut extension| match &mut extension {
                InlineExtension::Named {
                    name,
                    factory,
                    builtin: Some(true),
                    ..
                } if name == "mcp" => {
                    *factory = mcp_factory(
                        captures.parsed.clone(),
                        runtime_settings_manager.clone(),
                        cwd.to_owned(),
                    );
                    extension
                }
                InlineExtension::Named {
                    name,
                    factory,
                    builtin: Some(true),
                    ..
                } if name == "xlsx-form" => {
                    *factory = create_xlsx_form_extension_with_guard(xlsx_guard.take());
                    extension
                }
                InlineExtension::Named { name, .. } if name == "web-tools" => {
                    // Configure the first model request before loadout selection.
                    // Extension hosts can also provide settings at SessionStart.
                    let mut runtime = crate::web::WebToolRuntime::default_with_redirect_check(
                        Some(Arc::clone(&redirect_url_check)),
                    );
                    if let Some(config) = runtime_settings_manager.get_web_search_settings() {
                        runtime.search_config = config.into();
                    }
                    runtime.remote_workspace = remote_workspace;
                    crate::web::web_tools_extension_with_runtime(runtime)
                }
                _ => extension,
            })
            .collect();
    if captures.mcp_permission_session.is_some() {
        prepare_mcp_extension(&mut extension_factories);
    }
    let ide_runtime = Arc::new(OnceLock::new());
    if let Some(factories) = workspace_tool_factories(
        &captures.parsed,
        cwd,
        runtime_settings_manager,
        &captures.ide_runtimes,
        &ide_runtime,
    ) {
        extension_factories.extend(factories);
    }
    extension_factories.push(integration_tool_factory(
        "internal-docs",
        crate::internal_docs::internal_docs_extension,
    ));
    (
        extension_factories,
        RuntimeIntegrations {
            redirect_evaluator,
            ide_runtime,
        },
    )
}

fn workspace_tool_factories(
    args: &Args,
    cwd: &str,
    runtime_settings_manager: &SettingsManager,
    ide_runtimes: &IdeRuntimes,
    ide_runtime: &Arc<OnceLock<Arc<crate::ide::IdeRuntime>>>,
) -> Option<[InlineExtension; 2]> {
    if args.remote.is_some() {
        return None;
    }
    Some([
        integration_tool_factory("ide-tools", {
            let settings_manager = runtime_settings_manager.clone();
            let runtimes = Arc::clone(ide_runtimes);
            let ide_runtime = Arc::clone(ide_runtime);
            let cwd = cwd.to_owned();
            move || {
                let settings = settings_manager.get_ide_settings();
                let runtime =
                    ide_runtime.get_or_init(|| session_ide_runtime(&runtimes, &cwd, &settings));
                crate::ide::ide_tools_extension(
                    runtime.clone(),
                    settings.diagnostics.enabled,
                    settings.diagnostics.max_summary_chars,
                )
            }
        }),
        integration_tool_factory("git-tools", {
            let settings_manager = runtime_settings_manager.clone();
            let cwd = PathBuf::from(cwd);
            move || {
                crate::git_tools::git_tools_extension_for_cwd(
                    cwd.to_owned(),
                    &settings_manager.get_git_settings(),
                )
            }
        }),
    ])
}

fn mcp_factory(args: Args, settings: SettingsManager, cwd: String) -> ExtensionFactory {
    // The final built-in factory runs after workspace trust has been decided.
    Arc::new(move |api| {
        let (args, settings, cwd) = (args.clone(), settings.clone(), cwd.clone());
        Box::pin(async move {
            match tokio::task::spawn_blocking(move || {
                mcp_sandbox(&args, &settings, &cwd, SandboxEnvSnapshot::from_env())
            })
            .await
            {
                Ok(sandbox) => {
                    create_mcp_extension(McpExtensionOptions {
                        sandbox: Some(sandbox),
                        ..Default::default()
                    })(api)
                    .await
                }
                Err(error) => kiana_config::logging::log(
                    kiana_config::logging::LogLevel::Warn,
                    "mcp",
                    &format!("Cannot probe the MCP sandbox: {error}"),
                ),
            }
        })
    })
}

pub(super) fn session_ide_runtime(
    runtimes: &IdeRuntimes,
    cwd: &str,
    settings: &IdeSettings,
) -> Arc<crate::ide::IdeRuntime> {
    let mut runtimes = lock_map(runtimes);
    if let Some((previous, runtime)) = runtimes.get(cwd)
        && previous == settings
        && let Some(runtime) = runtime.upgrade()
    {
        return runtime;
    }
    let runtime = Arc::new(crate::ide::IdeRuntime::new(
        crate::ide::agent_ide_dir(),
        cwd,
        settings.clone(),
    ));
    runtimes.retain(|_, (_, runtime)| runtime.strong_count() > 0);
    runtimes.insert(cwd.to_owned(), (settings.clone(), Arc::downgrade(&runtime)));
    runtime
}

fn integration_tool_factory(
    name: &str,
    build: impl Fn() -> InlineExtension + 'static,
) -> InlineExtension {
    // 内置工厂在项目信任确定之后运行，可以读取最终生效的设置。
    InlineExtension::Named {
        name: name.to_owned(),
        factory: Arc::new(move |api| {
            let InlineExtension::Named { factory, .. } = build() else {
                unreachable!("integration tools must use a named extension");
            };
            factory(api)
        }),
        hidden: Some(true),
        replaceable: None,
        builtin: Some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_runtime_omits_local_git_and_ide_extensions() {
        let settings = SettingsManager::in_memory(Default::default());
        let runtimes = IdeRuntimes::default();
        let ide_runtime = Arc::new(OnceLock::new());
        let mut args = Args::default();
        let local = workspace_tool_factories(&args, ".", &settings, &runtimes, &ide_runtime)
            .expect("local workspace tools");
        assert_eq!(
            local.map(|extension| match extension {
                InlineExtension::Named { name, .. } => name,
                _ => panic!("expected a named workspace extension"),
            }),
            ["ide-tools", "git-tools"]
        );

        args.remote = Some("test-host:/workspace".into());
        assert!(workspace_tool_factories(&args, ".", &settings, &runtimes, &ide_runtime).is_none());
    }
}
