//! CLI 创建会话后，按参数和输入选择交互、RPC、无界面或守护进程模式。
//! `run_modes` 先合并诊断并处理元信息请求，再准备 stdin、初始消息和扩展运行时。
//! 守护进程可与 Cron 共存，退出后释放会话运行时。作用域退出时由守卫取消 IDE 连接任务。
//! 启动校验用 `CliExit` 返回失败。模式处理器返回退出码，无界面及守护进程路径负责恢复 stdout。

use super::background::{
    collect_startup_doctor_checks, connect_startup_ide, maybe_start_cron,
    recover_interrupted_prompt, refresh_rpc_catalog, run_daemon_mode,
};
use super::session_runtime::IdeRuntimes;
use super::stdin::{PipedStdin, read_piped_stdin};
use super::support::{abort_scope_with_timeout, is_truthy_env_flag, report_diagnostics};
use crate::cli::args::{Args, InputFormat, ListModelsArg, OutputFormat, print_help};
use crate::cli::file_processor::{ProcessFileOptions, process_file_arguments};
use crate::cli::initial_message::{
    InitialMessageInput, InitialMessageResult, build_initial_message,
};
use crate::cli::list_models::list_models;
use crate::cli::setup::{CliExit, CliResult, Output, Style};
use crate::migrations::{
    MigrationResult, project_extension_deprecation_warnings, show_deprecation_warnings,
};
use kiana_config::auth_guidance::format_no_models_available_message;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::diagnostics::{DiagnosticKind, deduplicate_diagnostics};
use kiana_config::trust::project_trust::AppMode;
use kiana_core::config::VERSION;
use kiana_core::output_guard;
use kiana_core::timings::{TimingLabel, print_timings, time};
use kiana_ext_api::types::ExtensionFlag;
use kiana_interactive::{InteractiveMode, InteractiveModeOptions};
use kiana_server::last_message::LastMessageWriter;
use kiana_server::stdio_control::StdioControl;
use kiana_server::{
    HeadlessStreamOptions, PrintModeOptions, PrintOutputMode, global_raw_stdout,
    run_headless_stream_mode, run_print_mode_with_last_message_and_doctor, run_rpc_mode,
};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use kiana_tui::set_capability_overrides;
use kiana_tui::theme::{init_theme, stop_theme_watcher};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(super) struct ModeStartup {
    pub(super) parsed: Args,
    pub(super) runtime: AgentSessionRuntime,
    pub(super) migrations: MigrationResult,
    pub(super) app_mode: AppMode,
    pub(super) startup_settings_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
    pub(super) settings_from_stdin: bool,
    pub(super) offline_mode: bool,
    pub(super) no_config: bool,
    pub(super) agent_dir: String,
    pub(super) session_cwd: String,
    pub(super) auto_trust_on_reload_cwd: Option<String>,
    pub(super) ide_runtimes: IdeRuntimes,
    pub(super) output: Output,
    pub(super) last_message: Option<LastMessageWriter>,
}

pub(super) async fn run_modes(startup: ModeStartup) -> CliResult<i32> {
    let ModeStartup {
        mut parsed,
        runtime,
        mut migrations,
        mut app_mode,
        startup_settings_diagnostics,
        settings_from_stdin,
        offline_mode,
        no_config,
        agent_dir,
        session_cwd,
        auto_trust_on_reload_cwd,
        ide_runtimes,
        output,
        last_message,
    } = startup;
    // 29. 运行期服务。
    let services = runtime.services();
    let session = runtime.session();
    let model_fallback_message = runtime.model_fallback_message();
    let settings_manager = services.settings_manager.clone();
    let model_runtime = services.model_runtime.clone();
    let resource_loader = Arc::clone(&services.resource_loader);
    set_capability_overrides(settings_manager.get_terminal_capability_overrides());
    let diagnostics = consolidate_diagnostics(&runtime, startup_settings_diagnostics);
    if let Some(code) = show_runtime_metadata(
        &parsed,
        &output,
        &diagnostics.startup_diagnostics,
        resource_loader.as_ref(),
        &model_runtime,
    )
    .await
    {
        return Ok(code);
    }
    let ModeInput {
        stream_input,
        initial,
    } = initialize_mode_input(
        &mut parsed,
        &mut app_mode,
        settings_from_stdin,
        &settings_manager,
    )
    .await?;
    let startup_benchmark = validate_mode_startup(
        &mut migrations,
        app_mode,
        &settings_manager,
        &session_cwd,
        &diagnostics,
        app_mode != AppMode::Interactive && !parsed.serve && session.model().is_none(),
        &output,
    )
    .await?;
    // The extension runner dispatches before_agent_start through JS even when
    // the handler list is empty. Metadata exits above without needing it.
    let extension_host = super::extension_host::require_host().map_err(|error| {
        output.write_line_stderr(&format!(
            "Error: cannot initialize extension runtime: {error}"
        ));
        CliExit::new(1)
    })?;
    // Normal runtimes already retain the host through their resource loader.
    let _ephemeral_extension_host = parsed.ephemeral.then_some(extension_host);
    refresh_rpc_catalog(app_mode, offline_mode || parsed.ephemeral, &model_runtime);
    recover_interrupted_prompt(app_mode, &session, &output).await;
    let _cron_shutdown = if parsed.ephemeral {
        None
    } else {
        maybe_start_cron(app_mode, &services, &parsed, &output).await
    };
    let ide_cancel = CancellationToken::new();
    let _cancel_ide_on_exit = ide_cancel.clone().drop_guard();
    let ide_connection = connect_startup_ide(
        offline_mode || parsed.ephemeral,
        &ide_runtimes,
        &session,
        &settings_manager,
        &output,
        ide_cancel,
    );
    if (app_mode != AppMode::Interactive || parsed.serve)
        && let Some(connection) = ide_connection
    {
        let _ = connection.await;
    }

    if parsed.serve {
        return run_startup_daemon(runtime, session, &parsed, output).await;
    }

    // InteractiveMode already reports installs from a background task.
    if app_mode != AppMode::Interactive && !no_config && !parsed.ephemeral {
        crate::install_telemetry::report_install(Path::new(&agent_dir), &settings_manager, VERSION)
            .await;
    }
    Box::pin(dispatch_mode(ModeDispatch {
        app_mode,
        runtime,
        output,
        parsed,
        migrations,
        startup_diagnostics: diagnostics.startup_diagnostics,
        model_fallback_message,
        auto_trust_on_reload_cwd,
        initial,
        startup_benchmark,
        stream_input,
        last_message,
        agent_dir,
        session_cwd,
    }))
    .await
}

async fn run_startup_daemon(
    runtime: AgentSessionRuntime,
    session: AgentSession,
    parsed: &Args,
    output: Output,
) -> CliResult<i32> {
    // Cron 已经启动，daemon 与无人值守任务可以同时工作。
    print_timings();
    let result = run_daemon_mode(session, parsed, output).await;
    // daemon 退出（正常/Ctrl-C/错误）都必须走 AgentSessionRuntime::dispose：
    // SessionEnd hook、扩展 shutdown、遥测 flush 与 CacheWarmer 引用环清理都在里面。
    runtime.dispose().await;
    output_guard::restore_stdout();
    result
}

struct RuntimeDiagnostics {
    startup_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
    runtime_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
    has_runtime_errors: bool,
}

fn consolidate_diagnostics(
    runtime: &AgentSessionRuntime,
    startup_settings_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
) -> RuntimeDiagnostics {
    // 30. 合并诊断。
    //
    // 顺序固定为“启动设置诊断 → runtime 诊断”，再去重。注意 `has_runtime_errors` 只看
    // runtime 的原始诊断（不含设置诊断）：设置错误会随 `startup_diagnostics` 展示，但
    // 不会在这里终止启动，这与 TS 的 `runtime.diagnostics.some(...)` 一致。
    let runtime_diagnostics = runtime.diagnostics();
    let mut combined_diagnostics = startup_settings_diagnostics;
    combined_diagnostics.extend(runtime_diagnostics.iter().cloned());
    let startup_diagnostics = deduplicate_diagnostics(&combined_diagnostics);
    let has_runtime_errors = runtime_diagnostics
        .iter()
        .any(|diagnostic| diagnostic.kind == DiagnosticKind::Error);
    RuntimeDiagnostics {
        startup_diagnostics,
        runtime_diagnostics,
        has_runtime_errors,
    }
}

async fn show_runtime_metadata(
    parsed: &Args,
    output: &Output,
    startup_diagnostics: &[AgentSessionRuntimeDiagnostic],
    resource_loader: &dyn kiana_resources::loader::ResourceLoader,
    model_runtime: &ModelRuntime,
) -> Option<i32> {
    if parsed.help {
        report_diagnostics(startup_diagnostics, output);
        let extension_flags: Vec<ExtensionFlag> = resource_loader
            .get_extensions()
            .extensions
            .iter()
            .flat_map(|extension| extension.flags.values().cloned())
            .collect();
        print_help(Some(&extension_flags));
        return Some(0);
    }

    if let Some(list_models_arg) = parsed.list_models.clone() {
        report_diagnostics(startup_diagnostics, output);
        let search_pattern = match &list_models_arg {
            ListModelsArg::Search(pattern) => Some(pattern.as_str()),
            ListModelsArg::True => None,
        };
        if let Err(error) = list_models(
            model_runtime,
            search_pattern,
            Some(abort_scope_with_timeout(15_000)),
        )
        .await
        {
            output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
            return Some(1);
        }
        return Some(0);
    }
    None
}

struct ModeInput {
    stream_input: bool,
    initial: InitialMessageResult,
}

async fn initialize_mode_input(
    parsed: &mut Args,
    app_mode: &mut AppMode,
    settings_from_stdin: bool,
    settings_manager: &SettingsManager,
) -> CliResult<ModeInput> {
    let stream_input = parsed.input_format == Some(InputFormat::StreamJson);
    let mut stdin_content = None;
    if *app_mode != AppMode::Rpc
        && !parsed.serve
        && !parsed.api_key_stdin
        && !stream_input
        && !settings_from_stdin
    {
        match read_piped_stdin().await {
            // TS: `promptConfirm` 的 `rl.close()` 已经关闭 stdin；之后调用 `readPipedStdin`
            // 时 `end` 不会再触发，promise 永不 resolve，Node 事件循环耗尽后静默退出 0。
            PipedStdin::ClosedByPrompt => return Err(CliExit::new(0)),
            PipedStdin::Content(content) => {
                stdin_content = content;
                if stdin_content.is_some() && *app_mode == AppMode::Interactive {
                    *app_mode = AppMode::Print;
                }
            }
        }
    }
    time("readPipedStdin", TimingLabel::Main);

    let initial = prepare_initial_message(parsed, stdin_content).await?;
    if parsed.ephemeral
        && matches!(*app_mode, AppMode::Print | AppMode::Json)
        && to_print_output_mode(parsed, *app_mode) != PrintOutputMode::Json
        && let Some(command) = initial
            .initial_message
            .iter()
            .chain(&parsed.messages)
            .find_map(|text| crate::ephemeral::EphemeralPolicy::blocked_print_command(text))
    {
        Output::process().write_line_stderr(&format!("/{command} is unavailable with --ephemeral"));
        return Err(CliExit::new(2));
    }
    time("prepareInitialMessage", TimingLabel::Main);

    init_theme(
        settings_manager.get_theme().as_deref(),
        *app_mode == AppMode::Interactive && !parsed.ephemeral,
    );
    time("initTheme", TimingLabel::Main);
    Ok(ModeInput {
        stream_input,
        initial,
    })
}

async fn validate_mode_startup(
    migrations: &mut MigrationResult,
    app_mode: AppMode,
    settings_manager: &SettingsManager,
    session_cwd: &str,
    diagnostics: &RuntimeDiagnostics,
    missing_required_model: bool,
    output: &Output,
) -> CliResult<bool> {
    // 36. 交互模式弃用警告。
    if app_mode == AppMode::Interactive {
        let mut warnings = std::mem::take(&mut migrations.deprecation_warnings);
        if settings_manager.is_project_trusted() {
            warnings.extend(project_extension_deprecation_warnings(Path::new(
                session_cwd,
            )));
        }
        show_deprecation_warnings(&warnings).await;
    }

    time("resolveModelScope", TimingLabel::Main);
    if app_mode != AppMode::Interactive || diagnostics.has_runtime_errors {
        report_diagnostics(&diagnostics.startup_diagnostics, output);
    }

    if diagnostics.has_runtime_errors {
        if diagnostics
            .runtime_diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("Failed to load extension"))
        {
            output.write_line_stderr(&Style::detect().yellow(EXTENSION_LOAD_FAILURE_HINT));
        }
        return Err(CliExit::new(1));
    }
    time("createAgentSession", TimingLabel::Main);

    if missing_required_model {
        output.write_line_stderr(&Style::detect().red(&format_no_models_available_message()));
        return Err(CliExit::new(1));
    }

    let startup_benchmark =
        is_truthy_env_flag(std::env::var("KIANA_STARTUP_BENCHMARK").ok().as_deref());
    if startup_benchmark && app_mode != AppMode::Interactive {
        output.write_line_stderr(
            &Style::detect().red("Error: KIANA_STARTUP_BENCHMARK only supports interactive mode"),
        );
        return Err(CliExit::new(1));
    }
    Ok(startup_benchmark)
}

struct ModeDispatch {
    app_mode: AppMode,
    runtime: AgentSessionRuntime,
    output: Output,
    parsed: Args,
    migrations: MigrationResult,
    startup_diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
    model_fallback_message: Option<String>,
    auto_trust_on_reload_cwd: Option<String>,
    initial: InitialMessageResult,
    startup_benchmark: bool,
    stream_input: bool,
    last_message: Option<LastMessageWriter>,
    agent_dir: String,
    session_cwd: String,
}

async fn dispatch_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    match dispatch.app_mode {
        AppMode::Rpc => {
            print_timings();
            if dispatch.parsed.ephemeral {
                return Ok(super::ephemeral_rpc::run(dispatch.runtime, &dispatch.output).await);
            }
            let exit_code = run_rpc_mode(dispatch.runtime, global_raw_stdout()).await;
            Ok(exit_code)
        }
        AppMode::Interactive if dispatch.parsed.ephemeral => {
            report_diagnostics(&dispatch.startup_diagnostics, &dispatch.output);
            Ok(super::ephemeral_terminal::run(
                dispatch.runtime,
                dispatch.initial,
                dispatch.parsed.messages,
                &dispatch.output,
            )
            .await)
        }
        AppMode::Interactive => Box::pin(run_interactive_mode(dispatch)).await,
        AppMode::Print | AppMode::Json => Box::pin(run_headless_mode(dispatch)).await,
    }
}

async fn run_interactive_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    let ModeDispatch {
        runtime,
        output,
        parsed,
        migrations,
        startup_diagnostics,
        model_fallback_message,
        auto_trust_on_reload_cwd,
        initial,
        startup_benchmark,
        agent_dir,
        session_cwd,
        ..
    } = dispatch;
    if !startup_benchmark {
        collect_startup_doctor_checks(agent_dir, session_cwd);
    }
    let sessions_root = super::resolve_session_dir(
        parsed.session_dir.as_deref(),
        &runtime.services().settings_manager,
    )
    .filter(|dir| !dir.is_empty())
    .map(std::path::PathBuf::from);
    let mut interactive_mode = InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            migrated_providers: Some(migrations.migrated_auth_providers.clone()),
            startup_diagnostics: Some(startup_diagnostics),
            // The interactive API accepts a fixed snapshot. Its /doctor command can
            // still show live configuration layers while the host checks run.
            doctor_checks: None,
            model_fallback_message,
            auto_trust_on_reload_cwd,
            initial_message: initial.initial_message,
            initial_images: initial.initial_images,
            initial_messages: Some(parsed.messages.clone()),
            verbose: Some(parsed.verbose),
            tui_mode: parsed.tui_mode,
            initial_theme_setting: parsed.use_theme.clone(),
            sessions_root,
            terminal: None,
        },
    );
    if startup_benchmark {
        interactive_mode.init().await;
        time("interactiveMode.init", TimingLabel::Main);
        // 给 TUI 的 stdin 处理器一点时间消费终端查询应答后再恢复终端。
        tokio::time::sleep(Duration::from_millis(150)).await;
        interactive_mode.stop();
        stop_theme_watcher();
        print_timings();
        output.flush().await;
        super::support::flush_stdio();
        return Ok(0);
    }
    print_timings();
    interactive_mode.run().await;
    stop_theme_watcher();
    output.flush().await;
    Ok(interactive_mode.exit_code())
}

async fn run_headless_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    let ModeDispatch {
        app_mode,
        runtime,
        parsed,
        initial,
        stream_input,
        last_message,
        ..
    } = dispatch;
    print_timings();
    let mode = to_print_output_mode(&parsed, app_mode);
    let io = global_raw_stdout();
    let exit_code = if stream_input {
        let stdio_control =
            (parsed.permission_prompt_tool.as_deref() == Some("stdio")).then(|| {
                let io = Arc::clone(&io);
                StdioControl::new(Arc::new(move |line| {
                    io.write_raw(&line);
                    Ok(())
                }))
            });
        run_headless_stream_mode(
            runtime,
            HeadlessStreamOptions {
                mode,
                auto_approve_ask: parsed.yes,
                stdio_control,
                last_message,
            },
            tokio::io::stdin(),
            io,
        )
        .await
    } else {
        let doctor_policy = kiana_config::settings::load_policy::SettingsLoadPolicy {
            skip_user_project_local: parsed.no_config,
            read_only: true,
        };
        let doctor_hook = (!parsed.ephemeral).then(|| -> kiana_server::DoctorReportHook {
            Arc::new(move |doctor_args: String| {
                Box::pin(async move {
                    let argv = doctor_args
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    crate::doctor::render_headless_doctor_with_policy(&argv, doctor_policy).await
                })
            })
        });
        run_print_mode_with_last_message_and_doctor(
            runtime,
            PrintModeOptions {
                mode,
                messages: parsed.messages,
                initial_message: initial.initial_message,
                initial_images: initial.initial_images,
                auto_approve_ask: parsed.yes,
            },
            io,
            last_message,
            doctor_hook,
        )
        .await
    };
    stop_theme_watcher();
    output_guard::restore_stdout();
    Ok(exit_code)
}

async fn prepare_initial_message(
    parsed: &mut Args,
    stdin_content: Option<String>,
) -> CliResult<InitialMessageResult> {
    if parsed.file_args.is_empty() {
        return Ok(build_initial_message(
            parsed,
            InitialMessageInput {
                file_text: None,
                file_images: None,
                stdin_content,
            },
        ));
    }
    let processed = process_file_arguments(
        &parsed.file_args,
        ProcessFileOptions {
            auto_resize_images: Some(false),
        },
    )
    .await?;
    Ok(build_initial_message(
        parsed,
        InitialMessageInput {
            file_text: Some(processed.text),
            file_images: Some(processed.images),
            stdin_content,
        },
    ))
}

/// `toPrintOutputMode(appMode)`。
pub(super) fn to_print_output_mode(parsed: &Args, app_mode: AppMode) -> PrintOutputMode {
    match parsed.output_format {
        Some(OutputFormat::Text) => PrintOutputMode::Text,
        Some(OutputFormat::Json) => PrintOutputMode::JsonResult,
        Some(OutputFormat::StreamJson) => PrintOutputMode::Json,
        None if app_mode == AppMode::Json => PrintOutputMode::Json,
        None => PrintOutputMode::Text,
    }
}

/// `EXTENSION_LOAD_FAILURE_HINT`。
const EXTENSION_LOAD_FAILURE_HINT: &str = "Hint: Start without extensions using \"kiana -ne\".";
