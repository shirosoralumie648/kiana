use super::mcp_permissions::{McpPermissionSession, attach_mcp_permission_tool};
use super::permissions::{
    HEADLESS_PLAN_WARNING, apply_cli_permission_overrides, legacy_settings_plan_diagnostic,
    should_start_in_plan_mode,
};
use super::runtime_models::{
    BuiltSessionOptions, TemporaryApiKey, build_session_options, resolve_runtime_model_scope,
};
use super::runtime_project::{RuntimeProject, prepare_runtime_project};
use super::runtime_services::{RuntimeIntegrations, load_runtime_services, session_ide_runtime};
use super::support::{js_truthy, lock_diagnostics, settings_diagnostics_to_runtime};
use crate::cli::args::Args;
use crate::cli::project_trust::{should_warn_untrusted_project, warn_untrusted_project};
use crate::cli::setup::{Output, Style};
use crate::ephemeral::{SecretString, clear_credential};
use kiana_ai::auth::types::{ApiKeyCredential, AuthOperationOptions, Credential, CredentialStore};
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::utils::abort::AbortScope;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::diagnostics::{DiagnosticKind, collect_settings_diagnostics};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayersError};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::strict::StrictDiagnostic;
use kiana_config::settings::{
    IdeSettings, MigrationFileOutcome, PlanMode, ProfileSelector, SettingsManager,
};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_config::trust::project_trust::AppMode;
use kiana_ext_api::events::SessionStartEvent;
use kiana_ext_api::types::InlineExtension;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntimeError, CreateAgentSessionRuntimeFactoryOptions,
    CreateAgentSessionRuntimeResult,
};
use kiana_session::agent_session_services::{
    AgentSessionRuntimeDiagnostic, AgentSessionServices, BudgetOverrides,
    CreateAgentSessionFromServicesOptions, LoopGuardOverrides, SessionRuntimeExtensions,
    create_agent_session_from_services_with_continuity_default,
};
use kiana_session::integrations::ide::IdeIntegration;
use kiana_session_core::session_manager::SessionManager;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// `createRuntime` 的捕获状态。
///
/// runtime 创建工厂可能被调用多次（初次创建与每次会话替换），闭包每次调用都从这里按值
/// 复制一份输入：`Args`/`Output`/四组路径列表相互独立，而 `project_trust_by_cwd`、
/// `trust_store`、`startup_settings_manager` 通过 `Arc`/内部共享在多次调用之间保持一致。
pub(super) struct CreateRuntimeCaptures {
    pub(super) parsed: Args,
    pub(super) temporary_api_key: Option<Arc<TemporaryApiKey>>,
    pub(super) temporary_credentials: Option<Arc<dyn CredentialStore>>,
    pub(super) project_trust_by_cwd: Arc<Mutex<HashMap<String, bool>>>,
    pub(super) trust_store: ProjectTrustStore,
    pub(super) startup_settings_manager: SettingsManager,
    pub(super) settings_policy: SettingsLoadPolicy,
    pub(super) cli_layer: Option<Arc<ConfigLayer>>,
    pub(super) profile_selector: Option<ProfileSelector>,
    pub(super) profile_warning_reported: Arc<AtomicBool>,
    pub(super) extension_factories: Vec<InlineExtension>,
    pub(super) output: Output,
    pub(super) resolved_extension_paths: Vec<String>,
    pub(super) resolved_skill_paths: Vec<String>,
    pub(super) resolved_prompt_template_paths: Vec<String>,
    pub(super) resolved_theme_paths: Vec<String>,
    pub(super) app_mode: AppMode,
    pub(super) trust_prompt_mode: AppMode,
    pub(super) headless_plan: bool,
    pub(super) structured_output_schema: Option<serde_json::Value>,
    pub(super) mcp_permission_session: Option<McpPermissionSession>,
    pub(super) ide_runtimes: IdeRuntimes,
}

pub(super) type IdeRuntimes =
    Arc<Mutex<HashMap<String, (IdeSettings, Weak<crate::ide::IdeRuntime>)>>>;

/// TS `createRuntime` 函数体。
/// 默认 continuity 策略：仅纯交互模式启用 `checkpoints_only`，headless/serve/help/list-models 保持关闭。
pub fn default_interactive_continuity(
    app_mode: AppMode,
    serve: bool,
    help: bool,
    has_list_models: bool,
    agent_dir: &Path,
) -> Option<kiana_session::continuity::ContinuityOptions> {
    (app_mode == AppMode::Interactive && !serve && !help && !has_list_models).then(|| {
        kiana_session::continuity::ContinuityOptions::checkpoints_only(agent_dir.join("continuity"))
    })
}

pub(super) async fn create_runtime_factory(
    options: CreateAgentSessionRuntimeFactoryOptions,
    mut captures: CreateRuntimeCaptures,
) -> Result<CreateAgentSessionRuntimeResult, AgentSessionRuntimeError> {
    let CreateAgentSessionRuntimeFactoryOptions {
        cwd,
        agent_dir,
        session_manager,
        session_start_event,
        project_trust_context,
    } = options;
    // 阶段 1：项目信任。`is_initial_runtime` 区分首次创建与会话替换
    // （`session_start_event.is_none()`）；两个共享槽位分别收集
    // 信任回调产生的 Warning 诊断与无法通过回调签名返回的错误（见下方说明）。
    let is_initial_runtime = session_start_event.is_none();

    let mut project = prepare_runtime_project(
        &captures,
        &cwd,
        &agent_dir,
        is_initial_runtime,
        project_trust_context,
    )
    .await?;
    let (services, integrations) =
        load_runtime_services(&mut captures, &mut project, &cwd, &agent_dir).await?;
    let settings_manager = services.settings_manager.clone();
    let SessionPlanning {
        plan_mode,
        legacy_settings_diagnostic,
    } = configure_session_planning(
        &settings_manager,
        &captures,
        is_initial_runtime,
        project.has_trust_requiring_resources,
    )?;
    let legacy_settings_plan = legacy_settings_diagnostic.is_some();
    let model_runtime = services.model_runtime.clone();
    let resource_loader = Arc::clone(&services.resource_loader);
    let mut diagnostics = runtime_diagnostics(
        &services,
        &settings_manager,
        &project,
        resource_loader.as_ref(),
        legacy_settings_diagnostic,
        &cwd,
    );
    let scoped_models = resolve_runtime_model_scope(
        &captures.parsed,
        &settings_manager,
        &model_runtime,
        &captures.output,
    )
    .await?;
    // 阶段 6：决定会话的模型/思考级别/工具过滤（规则见 `build_session_options`），并把
    // 它产生的诊断并入列表。`has_existing_session` 以“会话上下文是否已有消息”判断。
    let has_existing_session = !session_manager.build_session_context().messages.is_empty();
    let inline_api_key = captures
        .temporary_api_key
        .as_ref()
        .map(|key| key.as_str())
        .or(captures.parsed.api_key.as_deref())
        .and_then(|key| js_truthy(Some(key)));
    let mut built = build_session_options(
        &captures.parsed,
        &scoped_models,
        has_existing_session,
        inline_api_key.is_some(),
        &model_runtime,
        &settings_manager,
    );
    diagnostics.append(&mut built.diagnostics);

    // 阶段 7：`--api-key` 只能设置到已经选出的模型上；没有模型时只产生一条错误诊断，
    // 不会设置任何密钥。
    if let Some(api_key) = inline_api_key {
        match built.model.as_ref() {
            None => diagnostics.push(AgentSessionRuntimeDiagnostic::new(
                DiagnosticKind::Error,
                "--api-key requires a model to be specified via --model, --provider/--model, or --models",
            )),
            Some(model) => {
                set_inline_api_key(&model_runtime, captures.temporary_credentials.as_deref(), &model.provider, api_key).await?;
            }
        }
    }

    let result = create_runtime_session(RuntimeSessionOptions {
        captures,
        cwd,
        agent_dir,
        session_manager,
        session_start_event,
        services,
        built,
        diagnostics,
        integrations,
        plan_mode,
        legacy_settings_plan,
    })
    .await?;
    Ok(result)
}

async fn set_inline_api_key(
    runtime: &ModelRuntime,
    temporary_store: Option<&dyn CredentialStore>,
    provider: &str,
    api_key: &str,
) -> Result<(), AgentSessionRuntimeError> {
    let options = AuthOperationOptions::default();
    let Some(store) = temporary_store else {
        return runtime
            .set_runtime_api_key(provider, api_key, options)
            .await
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()));
    };
    let key = SecretString::from(api_key.to_owned());
    let saved = store
        .modify(
            provider,
            Box::new(move |previous| {
                previous.into_iter().for_each(clear_credential);
                Box::pin(async move {
                    Ok(Some(Credential::ApiKey(ApiKeyCredential {
                        key: Some(key.into_inner()),
                        ..Default::default()
                    })))
                })
            }),
            options,
        )
        .await
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    saved.into_iter().for_each(clear_credential);
    runtime
        .refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
        .map(|_| ())
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))
}

struct SessionPlanning {
    plan_mode: PlanMode,
    legacy_settings_diagnostic: Option<StrictDiagnostic>,
}

fn configure_session_planning(
    settings_manager: &SettingsManager,
    captures: &CreateRuntimeCaptures,
    is_initial_runtime: bool,
    has_trust_requiring_resources: bool,
) -> Result<SessionPlanning, AgentSessionRuntimeError> {
    if let Some(error @ ConfigLayersError::UnknownPolicyPlanningKey(_)) =
        settings_manager.resolve_error()
    {
        return Err(AgentSessionRuntimeError::Other(error.to_string()));
    }
    let legacy_settings_diagnostic = legacy_settings_plan_diagnostic(settings_manager);
    let plan_mode = settings_manager.get_planning_settings().plan_mode;
    if is_initial_runtime {
        let style = Style::detect();
        if let Some(diagnostic) = &legacy_settings_diagnostic {
            captures
                .output
                .write_line_stderr(&style.yellow(&diagnostic.message));
        }
        if captures.headless_plan && plan_mode == PlanMode::Advisory {
            captures
                .output
                .write_line_stderr(&style.yellow(HEADLESS_PLAN_WARNING));
        }
    }
    if should_warn_untrusted_project(
        is_initial_runtime,
        captures.app_mode,
        captures.parsed.help,
        captures.parsed.list_models.is_some(),
        has_trust_requiring_resources,
        settings_manager.is_project_trusted(),
    ) {
        warn_untrusted_project(&captures.output);
    }
    // 只在 CLI 首次进入交互会话时写回迁移。此时项目信任已确定，只有受信项目的 Local
    // 设置可写。doctor、SDK、非交互模式、元数据命令和会话替换沿用内存迁移结果。
    if is_initial_runtime
        && captures.trust_prompt_mode == AppMode::Interactive
        && !captures.parsed.serve
        && !captures.settings_policy.read_only
    {
        match settings_manager.migrate_files(&AbortScope::new().token()) {
            Ok(reports) => {
                for report in reports {
                    if let MigrationFileOutcome::SkippedTooNew { found, supported } = report.outcome
                    {
                        captures.output.write_line_stderr(&format!(
                            "Warning: skipped settings migration for {} (settingsVersion {found}, supported {supported})",
                            report.path.display(),
                        ));
                    }
                }
            }
            Err(error) => captures
                .output
                .write_line_stderr(&format!("Warning: settings migration failed: {error}")),
        }
    }
    if let Some(error) = settings_manager.profile_error() {
        return Err(AgentSessionRuntimeError::Other(error.to_string()));
    }
    if let Some(warning) = settings_manager.profile_warning()
        && !captures
            .profile_warning_reported
            .swap(true, Ordering::Relaxed)
    {
        captures
            .output
            .write_line_stderr(&Style::detect().yellow(&format!("Warning: {warning}")));
    }
    Ok(SessionPlanning {
        plan_mode,
        legacy_settings_diagnostic,
    })
}

fn runtime_diagnostics(
    services: &AgentSessionServices,
    settings_manager: &SettingsManager,
    project: &RuntimeProject,
    resource_loader: &dyn kiana_resources::loader::ResourceLoader,
    legacy_settings_diagnostic: Option<StrictDiagnostic>,
    cwd: &str,
) -> Vec<AgentSessionRuntimeDiagnostic> {
    // 阶段 4：汇总诊断。顺序为信任回调 Warning → 服务诊断 → 设置诊断 → 扩展加载
    // error/warning；`main` 会把这份列表与启动设置诊断合并去重后展示。
    let mut diagnostics: Vec<AgentSessionRuntimeDiagnostic> =
        lock_diagnostics(&project.diagnostics).clone();
    diagnostics.extend(services.diagnostics.iter().cloned());
    diagnostics.extend(settings_diagnostics_to_runtime(
        collect_settings_diagnostics(settings_manager),
    ));
    // 配置分层（System/Managed/Enterprise/User/Project/Local）的加载与严格诊断。
    // 与 `Core::new` 的权限/执行策略接线共用同一套层组装逻辑；这里只负责让启动时
    // 就能看到 managed 文件错误与未知字段，而不是等第一次权限判断才暴露。
    let legacy_settings_message =
        legacy_settings_diagnostic.map(|diagnostic| diagnostic.to_string());
    diagnostics.extend(
        kiana_session::agent_session::session_config_diagnostics(settings_manager, cwd)
            .into_iter()
            .filter(|message| Some(message.as_str()) != legacy_settings_message.as_deref())
            .map(|message| AgentSessionRuntimeDiagnostic::new(DiagnosticKind::Warning, message)),
    );
    let extensions = resource_loader.get_extensions();
    for error in &extensions.errors {
        diagnostics.push(AgentSessionRuntimeDiagnostic::new(
            DiagnosticKind::Error,
            format!(
                "Failed to load extension \"{}\": {}",
                error.path, error.error
            ),
        ));
    }
    if let Some(warnings) = &extensions.warnings {
        for warning in warnings {
            diagnostics.push(AgentSessionRuntimeDiagnostic::new(
                DiagnosticKind::Warning,
                format!(
                    "Extension package \"{}\": {}",
                    warning.path, warning.warning
                ),
            ));
        }
    }
    diagnostics
}

struct RuntimeSessionOptions {
    captures: CreateRuntimeCaptures,
    cwd: String,
    agent_dir: String,
    session_manager: SessionManager,
    session_start_event: Option<SessionStartEvent>,
    services: AgentSessionServices,
    built: BuiltSessionOptions,
    diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
    integrations: RuntimeIntegrations,
    plan_mode: PlanMode,
    legacy_settings_plan: bool,
}

async fn create_runtime_session(
    options: RuntimeSessionOptions,
) -> Result<CreateAgentSessionRuntimeResult, AgentSessionRuntimeError> {
    let RuntimeSessionOptions {
        captures,
        cwd,
        agent_dir,
        session_manager,
        session_start_event,
        services,
        built,
        mut diagnostics,
        integrations,
        plan_mode,
        legacy_settings_plan,
    } = options;
    let settings_manager = services.settings_manager.clone();
    // 阶段 8：创建会话本身。服务按值交给会话构造入口，
    // 因此先 clone 一份用于返回结果；会话创建失败同样以 `AgentSessionRuntimeError` 上抛。
    let cli_agent_definitions = match captures.parsed.agents.as_deref() {
        Some(spec) => kiana_session::agent_definition::parse_cli_agents_spec(spec)
            .map_err(|error| AgentSessionRuntimeError::Other(error.message))?,
        None => Vec::new(),
    };
    let services_for_result = services.clone();
    let mcp_permission_tool = captures
        .parsed
        .permission_prompt_tool
        .as_deref()
        .filter(|name| name.starts_with("mcp__"));
    let remote_tools =
        super::remote_workspace::connect_remote_workspace(&captures.parsed, &captures.output)
            .await?;
    let (ide_runtime, git_status_snapshot) =
        runtime_workspace_integrations(&captures, &cwd, &settings_manager, &integrations).await;
    let continuity_default = if captures.parsed.ephemeral || captures.parsed.remote.is_some() {
        None
    } else {
        default_interactive_continuity(
            captures.app_mode,
            captures.parsed.serve,
            captures.parsed.help,
            captures.parsed.list_models.is_some(),
            Path::new(&agent_dir),
        )
    };
    let created = create_agent_session_from_services_with_continuity_default(
        CreateAgentSessionFromServicesOptions {
            services,
            session_manager,
            session_start_event: session_start_event.clone(),
            model: built.model,
            thinking_level: built.thinking_level,
            scoped_models: built.scoped_models,
            tools: built.tools,
            exclude_tools: built.exclude_tools,
            no_tools: built.no_tools,
            custom_tools: Vec::new(),
            loop_guard: None,
            budget_config: None,
            budget_overrides: Some(BudgetOverrides {
                max_turns: captures.parsed.max_turns,
                max_tokens: captures.parsed.max_tokens,
                max_cost_usd: captures.parsed.max_cost_usd,
                max_wall_clock_ms: captures.parsed.max_wall_clock_ms,
            }),
            loop_guard_overrides: Some(LoopGuardOverrides {
                enabled: captures.parsed.no_loop_guard.then_some(false),
                stop_on_detection: captures.parsed.loop_guard_stop.then_some(true),
                ..Default::default()
            }),
        },
        SessionRuntimeExtensions {
            remote_tools,
            memory_enabled_override: captures.parsed.memory,
            cli_agent_definitions,
            structured_output_schema: captures.structured_output_schema,
            host_only_tool_names: mcp_permission_tool.into_iter().map(str::to_owned).collect(),
            ide_runtime,
            git_status_snapshot,
        },
        continuity_default,
    )
    .await
    .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    diagnostics.extend(configure_created_session(
        &created.session,
        &captures.parsed,
        built.cli_thinking_from_model,
        plan_mode,
        legacy_settings_plan,
    ));
    *integrations
        .redirect_evaluator
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some(created.session.permission_evaluator());

    if let (Some(name), Some(owner)) = (mcp_permission_tool, captures.mcp_permission_session) {
        attach_mcp_permission_tool(
            name,
            owner,
            &created.session,
            session_start_event,
            captures.app_mode,
        )
        .await?;
    }

    Ok(CreateAgentSessionRuntimeResult {
        session: created.session,
        extensions_result: created.extensions_result,
        model_fallback_message: created.model_fallback_message,
        services: services_for_result,
        diagnostics,
    })
}

fn configure_created_session(
    session: &kiana_session::agent_session::AgentSession,
    parsed: &Args,
    cli_thinking_from_model: bool,
    plan_mode: PlanMode,
    legacy_settings_plan: bool,
) -> Vec<AgentSessionRuntimeDiagnostic> {
    kiana_config::logging::log(
        kiana_config::logging::LogLevel::Info,
        "kiana::config",
        &format!(
            "config_fingerprint={} profile={}",
            session.settings_config_fingerprint(),
            session.config_profile().unwrap_or("-")
        ),
    );

    if !parsed.fallback_models.is_empty() {
        session.set_fallback_models_override(Some(parsed.fallback_models.clone()));
    }

    // 显式 `--thinking` 或由 `--model` 解析出的级别在会话创建后再应用一次；
    // `persist: None` 表示不把它写回设置的默认值。只在会话确实有模型时执行。
    let cli_thinking_override = parsed.thinking.is_some() || cli_thinking_from_model;
    if session.model().is_some() && cli_thinking_override {
        session.set_thinking_level(
            session.thinking_level(),
            kiana_session::agent_session::ModelMutationOptions { persist: None },
        );
    }

    // 命令行权限覆盖：`/new`、`/fork`、会话切换/导入都会经过这里重建会话，
    // 必须在工厂内应用，否则首次会话之外的会话会丢失 `--permission-mode` /
    // `--allow` / `--deny` / `--ask` / `--add-dir`。
    apply_cli_permission_overrides(
        session,
        parsed,
        should_start_in_plan_mode(parsed, plan_mode, legacy_settings_plan),
    )
}

async fn runtime_workspace_integrations(
    captures: &CreateRuntimeCaptures,
    cwd: &str,
    settings: &SettingsManager,
    integrations: &RuntimeIntegrations,
) -> (
    Option<kiana_session::integrations::ide::IdeRuntimeHandle>,
    Option<String>,
) {
    if captures.parsed.remote.is_some() {
        return (None, None);
    }
    let ide = maybe_initialize_ide(captures, cwd, settings, integrations);
    let git = if captures.parsed.ephemeral {
        None
    } else {
        super::remote_workspace::session_git_status(settings, cwd).await
    };
    (ide, git)
}

fn maybe_initialize_ide(
    captures: &CreateRuntimeCaptures,
    cwd: &str,
    settings_manager: &SettingsManager,
    integrations: &RuntimeIntegrations,
) -> Option<Arc<dyn IdeIntegration>> {
    (!captures.parsed.ephemeral).then(|| -> Arc<dyn IdeIntegration> {
        integrations
            .ide_runtime
            .get_or_init(|| {
                session_ide_runtime(
                    &captures.ide_runtimes,
                    cwd,
                    &settings_manager.get_ide_settings(),
                )
            })
            .clone()
    })
}
