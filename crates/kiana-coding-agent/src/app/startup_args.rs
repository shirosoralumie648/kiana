//! 解析启动参数与输入来源，校验互斥选项。在会话初始化前确定输出协议和工作树目录。

use super::mcp_permissions::McpPermissionSession;
use super::permissions::apply_planning_overrides;
use super::support::js_truthy;
use crate::cli::args::DiagnosticKind as ArgsDiagnosticKind;
use crate::cli::args::Mode;
use crate::cli::args::OutputFormat;
use crate::cli::args::PLAN_ALIAS_DEPRECATION;
use crate::cli::args::parse_args;
use crate::cli::args::settings_stdin_policy;
use crate::cli::args::{Args, InputFormat};
use crate::cli::json_schema::load_and_validate_json_schema;
use crate::cli::setup::CliExit;
use crate::cli::setup::CliResult;
use crate::cli::setup::Output;
use crate::cli::setup::Style;
use crate::ephemeral::EphemeralPolicy;
use kiana_config::settings::cli_overrides::CliConfigSource;
use kiana_config::settings::cli_overrides::build_cli_layer;
use kiana_config::settings::layers::ConfigLayer;
use kiana_config::trust::project_trust::AppMode;
use kiana_core::config::VERSION;
use kiana_core::output_guard;
use kiana_core::timings::TimingLabel;
use kiana_core::timings::time;
use kiana_ext_api::types::InlineExtension;
use kiana_server::last_message::LastMessageWriter;
use kiana_server::mcp_permission::McpPermissionStartupError;
use std::io::IsTerminal;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

pub(super) struct StartupArgs {
    pub(super) parsed: Args,
    pub(super) cli_layer: Option<Arc<ConfigLayer>>,
    pub(super) settings_from_stdin: bool,
}

pub(super) fn parse_startup_args(
    args: &[String],
    cwd: &str,
    output: &Output,
) -> CliResult<StartupArgs> {
    // 11. 参数解析与诊断。
    let mut parsed = parse_args(args);
    if parsed.fallback_model_usage_error {
        output
            .write_line_stderr("Usage: kiana --fallback-model <provider/model> (requires a value)");
        return Err(CliExit::new(2));
    }
    validate_recover_args(&parsed, output)?;
    super::session_runtime::account::check_explicit_selection(&parsed).map_err(|message| {
        output.write_line_stderr(message);
        CliExit::new(2)
    })?;
    if !parsed.diagnostics.is_empty() {
        let style = Style::detect();
        for diagnostic in &parsed.diagnostics {
            output.write_line_stderr(&match (&diagnostic.kind, diagnostic.message.as_str()) {
                (ArgsDiagnosticKind::Error, message) => style.red(&format!("Error: {message}")),
                (ArgsDiagnosticKind::Warning, PLAN_ALIAS_DEPRECATION) => {
                    style.yellow(&format!("warning: {PLAN_ALIAS_DEPRECATION}"))
                }
                (ArgsDiagnosticKind::Warning, message) => {
                    style.yellow(&format!("Warning: {message}"))
                }
            });
        }
        if parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == ArgsDiagnosticKind::Error)
        {
            return Err(CliExit::new(if parsed.worktree_usage_error {
                5
            } else if parsed.planning_usage_error {
                2
            } else {
                1
            }));
        }
    }
    time("parseArgs", TimingLabel::Main);

    if parsed.remote_cwd.is_some() && parsed.remote.is_none() {
        output.write_line_stderr("Error: --remote-cwd requires --remote");
        return Err(CliExit::new(1));
    }
    if parsed.remote.is_some() && parsed.worktree.is_some() {
        output.write_line_stderr("Error: --remote cannot be combined with --worktree");
        return Err(CliExit::new(1));
    }
    validate_ephemeral_args(&mut parsed, output)?;

    // Dedicated sandbox flags override the corresponding keys in the CLI settings layer.
    if let Some(overlay) = parsed.sandbox_cli_overlay() {
        parsed.config_assignments.push(
            CliConfigSource::ConfigJson {
                raw: kiana_json::stringify(&overlay),
            }
            .into(),
        );
    }
    let settings_from_stdin = parsed
        .config_assignments
        .iter()
        .any(|input| input.reads_stdin());
    let cli_layer = if parsed.config_assignments.is_empty() {
        None
    } else {
        let stdin = std::io::stdin();
        if settings_from_stdin {
            if matches!(parsed.mode, Some(Mode::Rpc | Mode::Acp)) {
                output.write_line_stderr(
                    &Style::detect()
                        .red("Error: --settings - cannot share stdin with the RPC protocol (RPC or ACP mode)"),
                );
                return Err(CliExit::new(1));
            }
            let prompt_from_stdin = parsed.messages.is_empty()
                && parsed.file_args.is_empty()
                && !parsed.version
                && !parsed.help
                && parsed.list_models.is_none()
                && js_truthy(parsed.export.as_deref()).is_none();
            if let Err(error) = settings_stdin_policy(stdin.is_terminal(), prompt_from_stdin) {
                output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
                return Err(CliExit::new(1));
            }
        }

        match build_cli_layer(&parsed.config_assignments, Path::new(cwd), stdin.lock()) {
            Ok(layer) => Some(Arc::new(layer)),
            Err(error) => {
                output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
                return Err(CliExit::new(1));
            }
        }
    };
    handle_version_or_export(&parsed, output)?;
    Ok(StartupArgs {
        parsed,
        cli_layer,
        settings_from_stdin,
    })
}

fn recover_conflict(parsed: &Args) -> Option<&'static str> {
    if parsed.recover_usage_error {
        return Some("取值只能是 continue 或 discard，且不能重复或缺省取值");
    }
    if !parsed.r#continue {
        return Some("必须与 --continue（或 -c）一起使用");
    }
    if parsed.resume {
        return Some("不能与 --resume/-r 同用");
    }
    if parsed.session.is_some() || parsed.session_id.is_some() {
        return Some("不能与 --session/--session-id 同用");
    }
    if parsed.fork.is_some() {
        return Some("不能与 --fork 同用");
    }
    if parsed.worktree.is_some() || parsed.worktree_usage_error {
        return Some("不能与 --worktree 同用");
    }
    if parsed.ephemeral {
        return Some("不能与 --ephemeral 同用");
    }
    if parsed.serve
        || parsed.serve_control
        || parsed.pm_web
        || parsed.pm_desk
        || parsed.pm_classic
        || parsed.pm_handoff.is_some()
    {
        return Some("不能与 --serve/--serve-control/--pm-web/--pm-desk 等服务模式同用");
    }
    if !parsed.file_args.is_empty() {
        return Some("不能与 @文件 参数同用");
    }
    if !parsed.messages.is_empty() {
        return Some("不能与位置提示词同用");
    }
    if matches!(parsed.input_format, Some(InputFormat::StreamJson)) {
        return Some("不能与 --input-format stream-json 同用");
    }
    if matches!(parsed.mode, Some(Mode::Rpc | Mode::Acp)) {
        return Some("不能与 --mode rpc/--mode acp（含 --acp）同用");
    }
    if parsed
        .config_assignments
        .iter()
        .any(|input| input.reads_stdin())
        || parsed.api_key_stdin
    {
        return Some("不能与从 stdin 读取的配置（如 --settings -、--api-key-stdin）同用");
    }
    None
}

fn validate_recover_args(parsed: &Args, output: &Output) -> CliResult<()> {
    if parsed.recover.is_none() && !parsed.recover_usage_error {
        return Ok(());
    }
    if (parsed.help || parsed.version) && !parsed.recover_usage_error {
        return Ok(());
    }
    if let Some(reason) = recover_conflict(parsed) {
        output.write_line_stderr(&format!("Error: --recover {reason}"));
        return Err(CliExit::new(2));
    }
    Ok(())
}

fn validate_ephemeral_args(parsed: &mut Args, output: &Output) -> CliResult<()> {
    if !parsed.ephemeral {
        return Ok(());
    }
    if parsed.export.is_some()
        || parsed.output_last_message.is_some()
        || parsed.worktree.is_some()
        || parsed.serve
        || parsed.permission_prompt_tool.is_some()
    {
        output.write_line_stderr("Error: --ephemeral cannot be combined with --export, --output-last-message, --worktree, --serve or --permission-prompt-tool");
        return Err(CliExit::new(1));
    }
    EphemeralPolicy::apply_args(parsed);
    Ok(())
}

fn handle_version_or_export(parsed: &Args, output: &Output) -> CliResult<()> {
    // 12. `--version`。
    if parsed.version {
        output.write_line_stdout(VERSION);
        return Err(CliExit::new(0));
    }

    // 13. `--export`。
    if let Some(export_path) = js_truthy(parsed.export.as_deref()).map(str::to_string) {
        let output_path = parsed.messages.first().cloned();
        match kiana_session_core::export::export_from_file(
            &export_path,
            Some(kiana_session_core::export::ExportOptions {
                output_path,
                theme_resolver: Some(kiana_session::export_adapter::theme_export_colors_from_theme),
                ..Default::default()
            }),
        ) {
            Ok(result) => {
                output.write_line_stdout(&format!("Exported to: {result}"));
                return Err(CliExit::new(0));
            }
            Err(error) => {
                output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
                return Err(CliExit::new(1));
            }
        }
    }
    Ok(())
}

pub(super) struct StartupMode {
    pub(super) app_mode: AppMode,
    pub(super) headless_plan: bool,
    pub(super) cli_layer: Option<Arc<ConfigLayer>>,
    pub(super) last_message: Option<LastMessageWriter>,
    pub(super) structured_output_schema: Option<serde_json::Value>,
    pub(super) mcp_permission_session: Option<McpPermissionSession>,
    pub(super) extension_factories: Vec<InlineExtension>,
}

pub(super) fn prepare_startup_mode(
    parsed: &Args,
    cli_layer: Option<&Arc<ConfigLayer>>,
    extension_factories: Vec<InlineExtension>,
    output: &Output,
) -> CliResult<StartupMode> {
    // 在创建会话之前校验结构化输出和审批参数，并绑定末条消息文件。
    let mcp_permission_tool = parsed
        .permission_prompt_tool
        .as_deref()
        .filter(|name| *name != "stdio");
    if let Some(name) = mcp_permission_tool
        && !name.starts_with("mcp__")
    {
        let error = McpPermissionStartupError::NotMcp { name: name.into() };
        output.write_line_stderr(&error.to_string());
        return Err(CliExit::new(1));
    }
    let structured_output_schema = parsed
        .json_schema
        .as_deref()
        .map(load_and_validate_json_schema)
        .transpose()
        .map_err(|error| {
            output.write_line_stderr(&format!("Error: {error}"));
            CliExit::new(1)
        })?;
    let last_message = parsed
        .output_last_message
        .as_deref()
        .map(|path| LastMessageWriter::open(Path::new(path)))
        .transpose()
        .map_err(|error| {
            output.write_line_stderr(&error.error_line());
            CliExit::new(1)
        })?;
    let mcp_permission_session = mcp_permission_tool.map(|_| Arc::new(Mutex::new(None)));

    // 14. 模式判定与 stdout 接管。
    //
    // `--help`/`--list-models`（且未显式指定 mode、未加 `--print`）保留真实 stdout：
    // 它们输出的是用户主动请求的元数据。其余非交互模式接管 stdout，普通文本被改道
    // stderr，print/RPC 的协议字节因此独占 fd 1。
    let app_mode = resolve_app_mode(
        parsed,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    );
    let headless_plan = parsed.start_in_plan_mode
        && !parsed.help
        && parsed.list_models.is_none()
        && (app_mode != AppMode::Interactive || parsed.serve);
    let cli_layer = apply_planning_overrides(parsed, cli_layer, headless_plan);
    let should_take_over_stdout = app_mode != AppMode::Interactive
        && !is_plain_runtime_metadata_command(parsed)
        && !(parsed.help && parsed.recover.is_some());
    if should_take_over_stdout {
        output_guard::take_over_stdout();
    }
    kiana_config::logging::log(
        kiana_config::logging::LogLevel::Info,
        "kiana::app",
        &format!(
            "mode={} take_over_stdout={should_take_over_stdout}",
            app_mode_label(app_mode)
        ),
    );

    // 15. RPC 模式拒绝 `@file`。
    if parsed.mode == Some(Mode::Rpc) && !parsed.file_args.is_empty() {
        output.write_line_stderr(
            &Style::detect().red("Error: @file arguments are not supported in RPC mode"),
        );
        return Err(CliExit::new(1));
    }
    Ok(StartupMode {
        app_mode,
        headless_plan,
        cli_layer,
        last_message,
        structured_output_schema,
        mcp_permission_session,
        extension_factories,
    })
}

/// RPC 与 ACP 共用启动期协议分类。其余请求优先看生效的输出格式。
/// 只有文本输出、未要求无头运行且两端都连接终端时才进入交互模式。
pub(super) fn resolve_app_mode(parsed: &Args, stdin_is_tty: bool, stdout_is_tty: bool) -> AppMode {
    if matches!(parsed.mode, Some(Mode::Rpc | Mode::Acp)) {
        return AppMode::Rpc;
    }
    if parsed.effective_output_format() != OutputFormat::Text {
        return AppMode::Json;
    }
    if parsed.print || parsed.implies_non_interactive() || !stdin_is_tty || !stdout_is_tty {
        return AppMode::Print;
    }
    AppMode::Interactive
}

/// 日志里的模式名（`AppMode` 在 `kiana-config` 里没有 `as_str`，避免为日志扩大公开面）。
fn app_mode_label(mode: AppMode) -> &'static str {
    match mode {
        AppMode::Interactive => "interactive",
        AppMode::Print => "print",
        AppMode::Json => "json",
        AppMode::Rpc => "rpc",
    }
}

/// `isPlainRuntimeMetadataCommand(parsed)`。
///
/// 仅当 `--help` 或 `--list-models` 生效、且没有 `--print`/显式 `--mode` 时为真：
/// 这两类输出属于用户请求的元数据，不应触发 stdout 接管。
pub(super) fn is_plain_runtime_metadata_command(parsed: &Args) -> bool {
    !parsed.print && parsed.mode.is_none() && (parsed.help || parsed.list_models.is_some())
}

pub(super) async fn prepare_worktree(
    parsed: &mut Args,
    cwd: String,
    agent_dir: &str,
    no_config: bool,
    output: &Output,
) -> CliResult<(String, Option<crate::worktree_cli::RestoreDirectory>)> {
    // 16. flag 冲突校验。
    let (cwd, restore_directory) = if let Some(name) = &parsed.worktree
        && !parsed.help
        && !parsed.version
        && parsed.list_models.is_none()
    {
        if parsed.resume
            || parsed.r#continue
            || parsed.session.is_some()
            || parsed.session_id.is_some()
            || parsed.fork.is_some()
        {
            output.write_line_stderr(
                "Error: --worktree cannot be combined with session selection or resume",
            );
            return Err(CliExit::new(5));
        }
        match crate::worktree_cli::prepare_startup(
            Path::new(&cwd),
            name,
            Path::new(agent_dir),
            no_config,
        )
        .await
        {
            Ok((path, inherited_trust, lease)) => {
                if let Err(error) = std::env::set_current_dir(&path) {
                    output.write_line_stderr(&format!("Error: could not enter worktree: {error}"));
                    return Err(CliExit::new(1));
                }
                parsed.project_trust_override =
                    Some(inherited_trust && parsed.project_trust_override != Some(false));
                (
                    path.to_string_lossy().into_owned(),
                    Some(crate::worktree_cli::RestoreDirectory(
                        PathBuf::from(cwd),
                        lease,
                    )),
                )
            }
            Err(error) => {
                output.write_line_stderr(&format!("Error: {error}"));
                return Err(CliExit::new(1));
            }
        }
    } else {
        (cwd, None)
    };
    validate_fork_flags(parsed, output)?;
    validate_session_id_flags(parsed, output)?;
    Ok((cwd, restore_directory))
}

/// `validateForkFlags(parsed)`。
pub(super) fn validate_fork_flags(parsed: &Args, output: &Output) -> CliResult<()> {
    // TS: `if (!parsed.fork) return;` —— 空串是假值，等价于未提供。
    if js_truthy(parsed.fork.as_deref()).is_none() {
        return Ok(());
    }
    let conflicting = [
        // TS 用真值判断：`parsed.session ? "--session" : undefined`，空串不算提供。
        js_truthy(parsed.session.as_deref()).map(|_| "--session"),
        parsed.r#continue.then_some("--continue"),
        parsed.resume.then_some("--resume"),
        parsed.no_session.then_some("--no-session"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if conflicting.is_empty() {
        return Ok(());
    }
    output.write_line_stderr(&Style::detect().red(&format!(
        "Error: --fork cannot be combined with {}",
        conflicting.join(", ")
    )));
    Err(CliExit::new(1))
}

/// `validateSessionIdFlags(parsed)`。
pub(super) fn validate_session_id_flags(parsed: &Args, output: &Output) -> CliResult<()> {
    let Some(session_id) = parsed.session_id.as_deref() else {
        return Ok(());
    };
    let conflicting = [
        // TS 用真值判断：`parsed.session ? "--session" : undefined`，空串不算提供。
        js_truthy(parsed.session.as_deref()).map(|_| "--session"),
        parsed.r#continue.then_some("--continue"),
        parsed.resume.then_some("--resume"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if !conflicting.is_empty() {
        output.write_line_stderr(&Style::detect().red(&format!(
            "Error: --session-id cannot be combined with {}",
            conflicting.join(", ")
        )));
        return Err(CliExit::new(1));
    }
    match kiana_session_core::session_manager::assert_valid_session_id(session_id) {
        Ok(()) => Ok(()),
        Err(error) => {
            output.write_line_stderr(&Style::detect().red(&format!("Error: {error}")));
            Err(CliExit::new(1))
        }
    }
}
