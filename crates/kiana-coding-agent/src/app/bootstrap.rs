//! 串联参数、工作树、设置与运行时。无需对话的子命令经 `CliExit` 提前返回，ACP 单独接收工厂。

use super::MainOptions;
use super::acp_runtime::run_acp_mode;
use super::auth_dispatch::run_auth_command;
use super::modes::run_modes;
use super::modes::{AgentTabExtensions, ModeStartup};
use super::runtime_models::TemporaryApiKey;
use super::startup_args::StartupArgs;
use super::startup_args::StartupMode;
use super::startup_args::parse_startup_args;
use super::startup_args::prepare_startup_mode;
use super::startup_args::prepare_worktree;
use super::startup_session::StartupRuntime;
use super::startup_session::StartupRuntimeOptions;
use super::startup_session::StartupSettings;
use super::startup_session::StartupSettingsOptions;
use super::startup_session::build_startup_runtime;
use super::startup_session::create_startup_factory;
use super::startup_session::load_startup_settings;
use super::startup_session::open_startup_session;
use super::startup_session::run_startup_migrations;
use super::stdin::reset_prompt_stdin;
use super::subcommands::{GlobalFlags, dispatch_resource_commands};
use super::support::process_cwd;
use crate::cli::args::Mode;
use crate::cli::config_cli::ConfigCommandOutcome;
use crate::cli::config_cli::handle_settings_config_command_with_policy;
use crate::cli::settings_command::SettingsCommandOutcome;
use crate::cli::settings_command::handle_settings_subcommand_with_policy;
use crate::cli::setup::CliExit;
use crate::cli::setup::CliResult;
use crate::cli::setup::Output;
use crate::cli::setup::Style;
use crate::ephemeral::{EphemeralSessionGuard, ProcessArgs};
use crate::package_manager_cli::PackageCommandRuntimeOptions;
use crate::package_manager_cli::cleanup_managed_install;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_core::config::VERSION;
use kiana_core::config::get_agent_dir;
use kiana_core::config::get_package_dir;
use kiana_core::config::offline_override_enabled;
use kiana_core::timings::TimingLabel;
use kiana_core::timings::reset_timings;
use kiana_ext_api::types::InlineExtension;
use kiana_tui::theme::set_theme_json_validator;
use kiana_tui::theme::validate_theme_json;

pub(super) async fn run_main(
    mut args: ProcessArgs,
    command_offset: usize,
    flags: GlobalFlags,
    options: Option<MainOptions>,
) -> CliResult<i32> {
    let output = Output::process();

    // 先在调用目录解析启动参数。切换工作树后，迁移、设置和会话都使用新的 cwd。
    let Bootstrap {
        cwd,
        agent_dir,
        no_config,
        settings_policy,
        offline_mode,
        extension_factories,
    } = Box::pin(initialize(&args[command_offset..], flags, options, &output)).await?;
    let StartupArgs {
        mut parsed,
        cli_layer,
        settings_from_stdin,
    } = parse_startup_args(&args, &cwd, &output)?;
    super::terminal_auto::enter(&args.0, &parsed, settings_from_stdin, &output).await?;
    // Work forces these settings off for its own session after argument parsing.
    let agent_tab_extensions = AgentTabExtensions {
        no_mcp: parsed.no_mcp,
        no_extensions: parsed.no_extensions,
    };
    let cwd =
        super::personal_desk::workspace(&mut parsed, cwd, &agent_dir, settings_policy, &output)?;
    let temporary_api_key = TemporaryApiKey::take_from_args(&mut parsed, &mut args);
    let temporary_api_key = if parsed.api_key_stdin && !parsed.help {
        Some(TemporaryApiKey::read_stdin().await.map_err(|message| {
            output.write_line_stderr(&format!("Error: {message}"));
            CliExit::new(1)
        })?)
    } else {
        temporary_api_key
    };
    let StartupMode {
        app_mode,
        headless_plan,
        cli_layer: runtime_cli_layer,
        last_message,
        structured_output_schema,
        mcp_permission_session,
        extension_factories,
    } = prepare_startup_mode(&parsed, cli_layer.as_ref(), extension_factories, &output)?;
    // 必须持有守卫直到运行结束，包括后续启动失败和 ACP 提前返回。
    let (cwd, _restore_directory) =
        prepare_worktree(&mut parsed, cwd, &agent_dir, no_config, &output).await?;
    let migrations = if parsed.ephemeral {
        Default::default()
    } else {
        run_startup_migrations(&cwd, no_config)
    };
    let StartupSettings {
        startup_settings_manager,
        profile_selector,
        startup_profile_warning,
        startup_settings_diagnostics,
    } = load_startup_settings(StartupSettingsOptions {
        parsed: &parsed,
        cwd: &cwd,
        agent_dir: &agent_dir,
        settings_policy,
        cli_layer: runtime_cli_layer.as_ref(),
        no_config,
        app_mode,
        output: &output,
    })
    .await?;
    cleanup_expired_output_files(&startup_settings_manager);
    let runtime_options = StartupRuntimeOptions {
        parsed: &parsed,
        temporary_api_key,
        cwd: &cwd,
        agent_dir: &agent_dir,
        startup_settings_manager: &startup_settings_manager,
        settings_policy,
        cli_layer: runtime_cli_layer,
        profile_selector,
        startup_profile_warning: startup_profile_warning.is_some(),
        extension_factories: &extension_factories,
        output: &output,
        app_mode,
        headless_plan,
        structured_output_schema,
        mcp_permission_session,
    };
    if parsed.mode == Some(Mode::Acp) && !parsed.help && parsed.list_models.is_none() {
        let factory = create_startup_factory(runtime_options, Default::default());
        return Ok(run_acp_mode(factory, &agent_dir, &output).await);
    }
    let session_manager =
        open_startup_session(&parsed, &cwd, app_mode, &startup_settings_manager, &output).await?;
    let StartupRuntime {
        runtime,
        session_cwd,
        ide_runtimes,
    } = build_startup_runtime(runtime_options, session_manager).await?;
    let offline_mode = offline_mode || parsed.offline;
    Box::pin(run_modes(ModeStartup {
        parsed,
        agent_tab_extensions,
        runtime,
        migrations,
        app_mode,
        startup_settings_diagnostics,
        settings_from_stdin,
        offline_mode,
        no_config,
        agent_dir,
        session_cwd,
        ide_runtimes,
        output,
        last_message,
    }))
    .await
}

// 启动时顺手清理过保留期的完整输出文件；被锁（正在使用）的文件由清理函数跳过。
fn cleanup_expired_output_files(settings_manager: &kiana_config::settings::SettingsManager) {
    let retention_days = settings_manager
        .resolved()
        .value()
        .get("sessionRetention")
        .map(kiana_session_core::session_retention::parse_session_retention)
        .and_then(Result::ok)
        .map(|settings| settings.cleanup_period_days)
        .unwrap_or(kiana_core::output_files::DEFAULT_OUTPUT_RETENTION_DAYS);
    if retention_days == 0 {
        return;
    }
    let max_age = std::time::Duration::from_secs(u64::from(retention_days) * 86_400);
    let _ = kiana_core::output_files::cleanup_old_output_files(
        &kiana_core::output_files::output_files_dir(),
        max_age,
    );
}

struct Bootstrap {
    cwd: String,
    agent_dir: String,
    no_config: bool,
    settings_policy: SettingsLoadPolicy,
    offline_mode: bool,
    extension_factories: Vec<InlineExtension>,
}

async fn initialize(
    args: &[String],
    mut flags: GlobalFlags,
    options: Option<MainOptions>,
    output: &Output,
) -> CliResult<Bootstrap> {
    let started = std::time::Instant::now();
    // `main` 可以在同一进程内多次调用（SDK/测试）；每次启动重置 `promptConfirm` 的状态。
    reset_prompt_stdin();

    // 计时基准属于本次调用，主题校验器要在资源加载前就绪。
    reset_timings(TimingLabel::Main);
    set_theme_json_validator(Box::new(validate_theme_json));
    let ephemeral = EphemeralSessionGuard::active_store().is_some();

    // 单键设置命令自行解析参数，避免全局开关将设置值误认成启动选项。
    if args.first().is_some_and(|arg| arg == "config")
        && let SettingsCommandOutcome::Handled { exit_code } =
            handle_settings_subcommand_with_policy(
                args,
                &PackageCommandRuntimeOptions {
                    output: output.clone(),
                    ..PackageCommandRuntimeOptions::default()
                },
                flags.settings_policy(),
            )
    {
        return Err(CliExit::new(exit_code));
    }

    flags.no_config |= no_config_flag(args, output)?;
    let no_config = flags.no_config;
    let settings_policy = flags.settings_policy();

    // 临时会话同时跳过内置和嵌入方注入的扩展。
    let extension_factories = if ephemeral {
        Vec::new()
    } else {
        startup_extensions(options)
    };

    let offline_mode = offline_override_enabled();

    // 3.5 通用滚动日志（`<agentDir>/logs/kiana.log`，级别由 `KIANA_LOG` 控制）。
    //
    // 日志初始化放在这里：doctor 已在 1.5 返回，不受影响；而 auth/package/config/mcp
    // 等子命令也能记录启动信息。日志**只写元数据**（版本、平台、模式、退出码、诊断
    // 计数），绝不写对话内容、文件内容或凭据。TUI/打印模式下 logger 也只写文件，不碰
    // stdout。初始化失败时 `enabled == false`，`tracing` 事件不会写文件，不影响启动。
    if ephemeral {
        kiana_config::logging::init_with_level(
            get_agent_dir(),
            kiana_config::logging::LogLevel::Off,
        );
    } else {
        log_startup(args.len(), offline_mode);
    }

    // 4. auth 子命令短路。
    if let Some(code) = run_auth_command(args, output, settings_policy, flags.ephemeral).await? {
        return Err(CliExit::new(code));
    }

    // 5/6. Windows 自更新隔离清理 + managed 安装清理。
    if !ephemeral {
        if cfg!(target_os = "windows") {
            kiana_core::changelog::cleanup_windows_self_update_quarantine(&get_package_dir());
        }
        cleanup_managed_install();
    }

    // 7. cwd / agentDir。
    let cwd = process_cwd();
    let agent_dir = get_agent_dir().to_string_lossy().into_owned();
    // 设置文件子命令结束后直接退出，避免启动流程重新迁移刚恢复的文件。
    if let ConfigCommandOutcome::Handled { exit_code } = handle_settings_config_command_with_policy(
        args,
        &PackageCommandRuntimeOptions {
            cwd: cwd.clone(),
            agent_dir: agent_dir.clone(),
            extension_factories: Vec::new(),
            output: output.clone(),
        },
        settings_policy,
    ) {
        return Err(CliExit::new(exit_code));
    }
    if !ephemeral
        && let Some(code) = dispatch_resource_commands(
            args,
            &cwd,
            &agent_dir,
            &extension_factories,
            settings_policy,
            output,
        )
        .await
    {
        return Err(CliExit::new(code));
    }

    super::startup_session::log_startup_step("initialize", started);
    Ok(Bootstrap {
        cwd,
        agent_dir,
        no_config,
        settings_policy,
        offline_mode,
        extension_factories,
    })
}

fn no_config_flag(args: &[String], output: &Output) -> CliResult<bool> {
    let mut no_config = false;
    for arg in args.iter().take_while(|arg| arg.as_str() != "--") {
        if arg.starts_with("--no-config=") {
            output.write_line_stderr(
                &Style::detect().red("Error: --no-config does not take a value"),
            );
            return Err(CliExit::new(1));
        }
        no_config |= arg == "--no-config";
    }
    Ok(no_config)
}

fn startup_extensions(options: Option<MainOptions>) -> Vec<InlineExtension> {
    let mut factories = kiana_extensions::builtins::builtin_extensions();
    // WebFetch 默认启用。搜索后端在工具加载前按会话配置决定是否激活。
    factories.push(crate::web::web_tools_extension());
    if let Some(options) = options {
        factories.extend(options.extension_factories);
    }
    factories
}

fn log_startup(arg_count: usize, offline_mode: bool) {
    let log_init = kiana_config::logging::init_from_env(get_agent_dir());
    kiana_core::tracing::info!(
        target: "kiana::app",
        "start version={} os={} arch={} pid={} arg_count={} offline={} level={} log={}",
        VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id(),
        arg_count,
        offline_mode,
        log_init.level.as_str(),
        log_init.path.display(),
    );
}
