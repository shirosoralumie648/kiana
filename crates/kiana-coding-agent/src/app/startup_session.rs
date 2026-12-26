//! 依次装载启动设置、打开会话、创建可复用工厂。恢复会话时还要处理原目录已不存在的情况。

use super::http_startup::configure_startup_http;
use super::mcp_permissions::McpPermissionSession;
use super::runtime_models::TemporaryApiKey;
use super::session_runtime::{CreateRuntimeCaptures, IdeRuntimes, create_runtime_factory};
use super::session_selection::report_session_error;
use super::support::{clone_inline_extensions, settings_diagnostics_to_runtime};
use super::{create_session_manager, resolve_session_dir};
use crate::cli::args::{Args, normalize_session_name};
use crate::cli::setup::{CliExit, CliResult, Output, Style};
use crate::cli::startup_ui::{StartupSelectorOption, show_startup_selector};
use crate::migrations::{
    MigrationResult, migrate_extension_system_with_project, migrate_keybindings_config_file,
    migrate_sessions_from_agent_root, migrate_tools_to_bin, run_migrations_with_project,
};
use kiana_config::settings::diagnostics::collect_settings_diagnostics;
use kiana_config::settings::layers::{ConfigLayer, ConfigLayersError};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::versioning::migrate_to_current;
use kiana_config::settings::{ProfileSelector, SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_config::trust::project_trust::AppMode;
use kiana_core::config::get_agent_dir;
use kiana_core::timings::{TimingLabel, time};
use kiana_ext_api::types::InlineExtension;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, CreateAgentSessionRuntimeFactory, CreateAgentSessionRuntimeFactoryOptions,
    create_agent_session_runtime,
};
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use kiana_session_core::session_cwd::{
    MissingSessionCwdError, format_missing_session_cwd_prompt, get_missing_session_cwd_issue,
};
use kiana_session_core::session_manager::SessionManager;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub(super) fn log_startup_step(step: &str, started: std::time::Instant) {
    kiana_core::tracing::info!(
        target: "kiana::app",
        "startup_step={step} elapsed_ms={}",
        started.elapsed().as_millis()
    );
}

pub(super) fn run_startup_migrations(cwd: &str, no_config: bool) -> MigrationResult {
    let started = std::time::Instant::now();
    // 17. 迁移。
    //
    // 全局迁移在设置与会话创建前运行；项目迁移延至运行期信任确定后、资源扫描前。
    // 凭据和旧目录的迁移警告在交互模式启动时展示。
    let migrations = if no_config || !allows_legacy_auth_migration(&get_agent_dir()) {
        // 旧凭据迁移会直接删除 User 文件的 apiKeys，跳过只读设置文件。
        migrate_sessions_from_agent_root();
        migrate_tools_to_bin();
        migrate_keybindings_config_file();
        MigrationResult {
            deprecation_warnings: migrate_extension_system_with_project(Path::new(cwd), false),
            ..Default::default()
        }
    } else {
        run_migrations_with_project(Path::new(cwd), false)
    };
    time("runMigrations", TimingLabel::Main);
    log_startup_step("runMigrations", started);
    migrations
}

fn allows_legacy_auth_migration(agent_dir: &Path) -> bool {
    if agent_dir.join("auth.json").exists() {
        return true;
    }
    let Ok(bytes) = std::fs::read(agent_dir.join("settings.json")) else {
        return true;
    };
    let text = kiana_core::text::strip_bom(&String::from_utf8_lossy(&bytes));
    let Ok(mut value) = kiana_json::parse(&text) else {
        return true;
    };
    // apiKeys 是对象或数组时，旧凭据迁移才可能改写设置文件。
    let can_rewrite_settings = value
        .get("apiKeys")
        .is_some_and(|keys| keys.is_object() || keys.is_array());
    !can_rewrite_settings
        || value.get("settingsVersion").is_none()
        || migrate_to_current(&mut value).is_ok()
}

pub(super) struct StartupSettings {
    pub(super) startup_settings_manager: SettingsManager,
    pub(super) profile_selector: Option<ProfileSelector>,
    pub(super) startup_profile_warning: Option<String>,
    pub(super) startup_settings_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
}

pub(super) struct StartupSettingsOptions<'a> {
    pub(super) parsed: &'a Args,
    pub(super) cwd: &'a str,
    pub(super) agent_dir: &'a str,
    pub(super) settings_policy: SettingsLoadPolicy,
    pub(super) cli_layer: Option<&'a Arc<ConfigLayer>>,
    pub(super) no_config: bool,
    pub(super) app_mode: AppMode,
    pub(super) output: &'a Output,
}

pub(super) async fn load_startup_settings(
    options: StartupSettingsOptions<'_>,
) -> CliResult<StartupSettings> {
    let started = std::time::Instant::now();
    let StartupSettingsOptions {
        parsed,
        cwd,
        agent_dir,
        settings_policy,
        cli_layer,
        no_config,
        app_mode,
        output,
    } = options;
    // 18. 启动设置与诊断。
    //
    // 信任未决时，启动设置仅加载可信层，Profile 的告警和报错推迟到运行期。
    let profile_selector =
        ProfileSelector::from_inputs(parsed.profile.clone(), std::env::var("KIANA_PROFILE").ok());
    let settings_cwd = cwd.to_owned();
    let settings_agent_dir = agent_dir.to_owned();
    let trust_override = parsed.project_trust_override;
    let (startup_project_trust, startup_settings_manager) =
        tokio::task::spawn_blocking(move || {
            let project_trust = trust_override.or_else(|| {
                (!has_trust_requiring_project_resources(&settings_cwd)).then_some(true)
            });
            let settings = SettingsManager::create_with_policy_and_options(
                &settings_cwd,
                &settings_agent_dir,
                settings_policy,
                SettingsManagerCreateOptions {
                    project_trusted: Some(project_trust.unwrap_or(false)),
                },
            );
            (project_trust, settings)
        })
        .await
        .map_err(|error| {
            output.write_line_stderr(
                &Style::detect().red(&format!("Error loading settings: {error}")),
            );
            CliExit::new(1)
        })?;
    if let Some(error @ ConfigLayersError::UnknownPolicyPlanningKey(_)) =
        startup_settings_manager.resolve_error()
    {
        output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
        return Err(CliExit::new(1));
    }
    if let Some(layer) = cli_layer {
        startup_settings_manager.set_cli_overrides(layer.value.clone());
    }
    startup_settings_manager.set_profile_selector(profile_selector.clone());
    if startup_project_trust.is_some()
        && let Some(error) = startup_settings_manager.profile_error()
    {
        output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
        return Err(CliExit::new(1));
    }
    let startup_profile_warning =
        startup_project_trust.and_then(|_| startup_settings_manager.profile_warning());
    if let Some(warning) = &startup_profile_warning {
        output.write_line_stderr(&Style::detect().yellow(&format!("Warning: {warning}")));
    }
    let startup_settings_diagnostics =
        settings_diagnostics_to_runtime(collect_settings_diagnostics(&startup_settings_manager));
    let diagnostics = startup_settings_diagnostics.len();
    if diagnostics == 0 {
        kiana_core::tracing::info!(target: "kiana::app", "settings_diagnostics={diagnostics}");
    } else {
        kiana_core::tracing::warn!(target: "kiana::app", "settings_diagnostics={diagnostics}");
    }

    configure_startup_http(
        &startup_settings_manager,
        cli_layer,
        parsed.ephemeral,
        output,
    )?;

    // 19. 首次设置。
    // Interactive Cockpit mode handles first-run setup in-place via `cockpit_first_run.rs`,
    // so skip the legacy pre-TUI setup modal to avoid forcing two sequential wizards.
    let _ = no_config;

    // 20. `--use-theme` 覆盖。
    if app_mode == AppMode::Interactive
        && let Some(theme) = parsed.use_theme.clone()
    {
        startup_settings_manager.push_session_layer(serde_json::json!({ "theme": theme }));
    }

    log_startup_step("loadSettings", started);
    Ok(StartupSettings {
        startup_settings_manager,
        profile_selector,
        startup_profile_warning,
        startup_settings_diagnostics,
    })
}

pub(super) async fn open_startup_session(
    parsed: &Args,
    cwd: &str,
    app_mode: AppMode,
    startup_settings_manager: &SettingsManager,
    output: &Output,
) -> CliResult<SessionManager> {
    let started = std::time::Instant::now();
    // 21. sessionDir 优先级：`--session-dir` > 环境变量 > 设置。
    //
    // TS: `const envSessionDir = process.env[ENV_SESSION_DIR]; ... (envSessionDir ? ... : undefined)`
    // ——导出的空串是假值，必须按“未设置”处理并继续回退到 `getSessionDir()`；
    // 否则 `Some("")` 会短路后续回退，并让 listAll 走 `listAllIn("")`。
    let session_dir = resolve_session_dir(parsed.session_dir.as_deref(), startup_settings_manager);

    // 22. 会话选择。
    let mut session_manager = create_session_manager(
        parsed,
        cwd,
        session_dir.as_deref(),
        startup_settings_manager,
        output,
    )
    .await?;

    // 23. stored cwd 缺失。
    if let Some(issue) = get_missing_session_cwd_issue(&session_manager, cwd) {
        if app_mode == AppMode::Interactive {
            let selected_cwd =
                prompt_for_missing_session_cwd(&issue, startup_settings_manager).await;
            let Some(selected_cwd) = selected_cwd else {
                return Err(CliExit::new(0));
            };
            let session_file = issue.session_file.clone().unwrap_or_default();
            session_manager = if session_manager.is_read_only() {
                SessionManager::open_read_only(
                    &session_file,
                    session_dir.as_deref(),
                    Some(&selected_cwd),
                )
            } else {
                SessionManager::open(&session_file, session_dir.as_deref(), Some(&selected_cwd))
            }
            .map_err(|error| report_session_error(output, &error))?;
        } else {
            output.write_line_stderr(
                &Style::detect().red(&MissingSessionCwdError { issue }.to_string()),
            );
            return Err(CliExit::new(1));
        }
    }

    // 24. `--name`。
    if let Some(raw_name) = parsed.name.clone() {
        let Some(name) = normalize_session_name(&raw_name) else {
            output.write_line_stderr(
                &Style::detect().red("Error: --name requires a non-empty value"),
            );
            return Err(CliExit::new(1));
        };
        if session_manager.is_read_only() {
            output
                .write_line_stderr(&Style::detect().red(
                    "Error: 会话正在另一个窗口使用，当前为只读，不能改名。请先接手这个会话。",
                ));
            return Err(CliExit::new(1));
        }
        if let Err(error) = session_manager.append_session_info(&name) {
            return Err(report_session_error(output, &error));
        }
    }
    time("createSessionManager", TimingLabel::Main);
    log_startup_step("createSessionManager", started);
    Ok(session_manager)
}

/// `promptForMissingSessionCwd(issue, settingsManager)`。
///
/// 返回选中的 cwd：`Continue` 给出 `issue.fallback_cwd`；`Cancel` 与选择器返回 `None`
/// 都折叠成 `None`，调用方在交互模式下据此以 0 退出。
async fn prompt_for_missing_session_cwd(
    issue: &kiana_session_core::session_cwd::SessionCwdIssue,
    settings_manager: &SettingsManager,
) -> Option<String> {
    show_startup_selector(
        settings_manager,
        &format_missing_session_cwd_prompt(issue),
        vec![
            StartupSelectorOption {
                label: "Continue".to_string(),
                value: Some(issue.fallback_cwd.clone()),
            },
            StartupSelectorOption {
                label: "Cancel".to_string(),
                value: None,
            },
        ],
    )
    .await
    .flatten()
}

pub(super) struct StartupRuntime {
    pub(super) runtime: AgentSessionRuntime,
    pub(super) session_cwd: String,
    pub(super) ide_runtimes: IdeRuntimes,
}

pub(super) struct StartupRuntimeOptions<'a> {
    pub(super) parsed: &'a Args,
    pub(super) temporary_api_key: Option<Arc<TemporaryApiKey>>,
    pub(super) cwd: &'a str,
    pub(super) agent_dir: &'a str,
    pub(super) startup_settings_manager: &'a SettingsManager,
    pub(super) settings_policy: SettingsLoadPolicy,
    pub(super) cli_layer: Option<Arc<ConfigLayer>>,
    pub(super) profile_selector: Option<ProfileSelector>,
    pub(super) startup_profile_warning: bool,
    pub(super) extension_factories: &'a [InlineExtension],
    pub(super) output: &'a Output,
    pub(super) app_mode: AppMode,
    pub(super) headless_plan: bool,
    pub(super) structured_output_schema: Option<serde_json::Value>,
    pub(super) mcp_permission_session: Option<McpPermissionSession>,
}

pub(super) async fn build_startup_runtime(
    options: StartupRuntimeOptions<'_>,
    session_manager: SessionManager,
) -> CliResult<StartupRuntime> {
    let started = std::time::Instant::now();
    let session_cwd = session_manager.get_cwd().to_string();
    let agent_dir = options.agent_dir;
    let output = options.output;
    let ide_runtimes = IdeRuntimes::default();
    let create_runtime = create_startup_factory(options, Arc::clone(&ide_runtimes));
    let runtime = instantiate_runtime(create_runtime, session_manager, agent_dir, output).await?;
    log_startup_step("buildRuntime", started);
    Ok(StartupRuntime {
        runtime,
        session_cwd,
        ide_runtimes,
    })
}

pub(super) fn create_startup_factory(
    options: StartupRuntimeOptions<'_>,
    ide_runtimes: IdeRuntimes,
) -> CreateAgentSessionRuntimeFactory {
    let StartupRuntimeOptions {
        parsed,
        temporary_api_key,
        cwd,
        agent_dir,
        startup_settings_manager,
        settings_policy,
        cli_layer,
        profile_selector,
        startup_profile_warning,
        extension_factories,
        output,
        app_mode,
        headless_plan,
        structured_output_schema,
        mcp_permission_session,
    } = options;
    // 26. 信任存储与运行期状态。
    //
    // `trust_prompt_mode` 把 help/list-models 压成 Print：这两条路径没有 TUI，信任解析
    // 阶段因此不会弹选择器（`has_ui` 随之为 false）。
    let trust_store = ProjectTrustStore::new(agent_dir);
    let trust_prompt_mode = if parsed.help || parsed.list_models.is_some() {
        AppMode::Print
    } else {
        app_mode
    };
    let project_trust_by_cwd: Arc<Mutex<HashMap<String, bool>>> =
        Arc::new(Mutex::new(HashMap::new()));

    // 27. CLI 资源路径。
    let resolved_extension_paths = resolve_cli_paths(cwd, parsed.extensions.as_deref());
    let resolved_skill_paths = resolve_cli_paths(cwd, parsed.skills.as_deref());
    let resolved_prompt_template_paths = resolve_cli_paths(cwd, parsed.prompt_templates.as_deref());
    let resolved_theme_paths = resolve_cli_paths(cwd, parsed.themes.as_deref());

    // 28. `createRuntime` 工厂。
    let trust_override_cwd = parsed
        .project_trust_override
        .and_then(|_| Path::new(cwd).canonicalize().ok());
    time("createRuntime", TimingLabel::Main);
    let captures = CreateRuntimeCaptures {
        parsed: parsed.clone(),
        temporary_api_key,
        temporary_credentials: crate::ephemeral::EphemeralSessionGuard::active_store(),
        project_trust_by_cwd,
        trust_store,
        startup_settings_manager: startup_settings_manager.clone(),
        settings_policy,
        cli_layer,
        profile_selector,
        profile_warning_reported: Arc::new(AtomicBool::new(startup_profile_warning)),
        extension_factories: clone_inline_extensions(extension_factories),
        output: output.clone(),
        resolved_extension_paths,
        resolved_skill_paths,
        resolved_prompt_template_paths,
        resolved_theme_paths,
        app_mode,
        trust_prompt_mode,
        headless_plan,
        structured_output_schema,
        mcp_permission_session,
        ide_runtimes,
    };
    startup_runtime_factory(captures, trust_override_cwd)
}

fn scoped_project_trust(
    trust_override: Option<bool>,
    trust_override_cwd: Option<&Path>,
    cwd: &str,
) -> Option<bool> {
    let trust_override = trust_override?;
    let trust_override_cwd = trust_override_cwd?;
    let cwd = Path::new(cwd).canonicalize().ok()?;
    (cwd == trust_override_cwd).then_some(trust_override)
}

fn startup_runtime_factory(
    captures: CreateRuntimeCaptures,
    trust_override_cwd: Option<PathBuf>,
) -> CreateAgentSessionRuntimeFactory {
    // 工厂闭包捕获扩展工厂（`Arc<dyn Fn(...) -> LocalBoxFuture>`，没有 Send/Sync 超trait）；
    // 与 TS 一样只在同一个 LocalSet 线程上调用，`Arc` 只是 `CreateAgentSessionRuntimeFactory`
    // 的冻结形状（同 kiana-resources DefaultResourceLoader 的 allow）。
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "factory runs exclusively on the single-threaded LocalSet"
    )]
    Arc::new(move |options: CreateAgentSessionRuntimeFactoryOptions| {
        let mut parsed = captures.parsed.clone();
        // Resume, runtime switches, and protocol clients can select a different workspace.
        // The launch-time decision belongs only to the workspace where it was given.
        parsed.project_trust_override = scoped_project_trust(
            parsed.project_trust_override,
            trust_override_cwd.as_deref(),
            &options.cwd,
        );
        Box::pin(create_runtime_factory(
            options,
            CreateRuntimeCaptures {
                parsed,
                temporary_api_key: captures.temporary_api_key.clone(),
                temporary_credentials: captures.temporary_credentials.clone(),
                project_trust_by_cwd: Arc::clone(&captures.project_trust_by_cwd),
                trust_store: captures.trust_store.clone(),
                startup_settings_manager: captures.startup_settings_manager.clone(),
                settings_policy: captures.settings_policy,
                cli_layer: captures.cli_layer.clone(),
                profile_selector: captures.profile_selector.clone(),
                profile_warning_reported: Arc::clone(&captures.profile_warning_reported),
                extension_factories: clone_inline_extensions(&captures.extension_factories),
                output: captures.output.clone(),
                resolved_extension_paths: captures.resolved_extension_paths.clone(),
                resolved_skill_paths: captures.resolved_skill_paths.clone(),
                resolved_prompt_template_paths: captures.resolved_prompt_template_paths.clone(),
                resolved_theme_paths: captures.resolved_theme_paths.clone(),
                app_mode: captures.app_mode,
                trust_prompt_mode: captures.trust_prompt_mode,
                headless_plan: captures.headless_plan,
                structured_output_schema: captures.structured_output_schema.clone(),
                mcp_permission_session: captures.mcp_permission_session.clone(),
                ide_runtimes: Arc::clone(&captures.ide_runtimes),
            },
        ))
    })
}

async fn instantiate_runtime(
    create_runtime: CreateAgentSessionRuntimeFactory,
    session_manager: SessionManager,
    agent_dir: &str,
    output: &Output,
) -> CliResult<AgentSessionRuntime> {
    // 工厂内部的错误（信任存储读写、资源加载、model scope 解析等）会以
    // `AgentSessionRuntimeError` 回到这里：打印 `Error: ...` 并以 1 退出，等价 TS 中
    // `main()` 的 promise 被拒绝、Node 按未捕获异常退出 1。
    let runtime = create_agent_session_runtime(
        create_runtime,
        kiana_session::agent_session_runtime::CreateAgentSessionRuntimeOptions {
            cwd: session_manager.get_cwd().to_string(),
            agent_dir: agent_dir.to_owned(),
            session_manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(|error| {
        output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
        CliExit::new(1)
    })?;
    time("createAgentSessionRuntime", TimingLabel::Main);
    Ok(runtime)
}

/// `resolveCliPaths(cwd, paths?)`。
///
/// 对每一项，`kiana_core::paths::is_local_path` 为真时相对 `cwd` 解析为绝对路径；
/// 否则原样保留（带 `npm:`/`git:`/`github:`/`http(s):`/`ssh:`/`builtin:` 前缀的源）。
/// 未提供时返回空列表。
fn resolve_cli_paths(cwd: &str, paths: Option<&[String]>) -> Vec<String> {
    paths
        .unwrap_or_default()
        .iter()
        .map(|value| {
            if kiana_core::paths::is_local_path(value) {
                kiana_core::paths::resolve_path(
                    value,
                    cwd,
                    &kiana_core::paths::PathInputOptions::default(),
                )
            } else {
                value.clone()
            }
        })
        .collect()
}
