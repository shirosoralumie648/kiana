//! 提取命令名前的全局选项。顶层子命令直接返回，依赖项目资源的命令稍后由引导流程调用。

use super::support::clone_inline_extensions;
use super::support::process_cwd;
use crate::cli::setup::Output;
use crate::package_manager_cli::PackageCommandRuntimeOptions;
use crate::package_manager_cli::handle_config_command_with_policy;
use crate::package_manager_cli::handle_package_command_with_policy;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_core::config::get_agent_dir;
use kiana_ext_api::types::InlineExtension;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn device_code_flag(args: &[String]) -> Option<usize> {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .position(|arg| arg == "--device-code")
}

fn blocked_in_ephemeral(command: &str) -> bool {
    matches!(
        command,
        "work"
            | "worktree"
            | "sessions"
            | "stats"
            | "protocol"
            | "update"
            | "install"
            | "remove"
            | "uninstall"
            | "list"
            | "config"
            | "packages"
            | "mcp"
            | "memory"
            | "doctor"
            | "import"
            | "ide"
    )
}

#[derive(Clone, Copy, Default)]
pub(super) struct GlobalFlags {
    pub(super) ephemeral: bool,
    pub(super) offline: bool,
    pub(super) no_config: bool,
}

impl GlobalFlags {
    pub(super) fn parse(mut args: &[String]) -> (Self, &[String]) {
        let mut flags = Self::default();
        while let Some((arg, rest)) = args.split_first() {
            match arg.as_str() {
                "--ephemeral" => flags.ephemeral = true,
                "--offline" => flags.offline = true,
                "--no-config" => flags.no_config = true,
                _ => break,
            }
            args = rest;
        }
        (flags, args)
    }

    pub(super) fn settings_policy(self) -> SettingsLoadPolicy {
        SettingsLoadPolicy {
            skip_user_project_local: self.no_config || self.ephemeral,
            read_only: self.no_config || self.ephemeral,
        }
    }
}

fn parse_headless_doctor_args(args: &[String]) -> Option<Vec<String>> {
    let mut has_print = false;
    let mut prompt: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-p" | "--print" => has_print = true,
            "--no-session" => {}
            "--mode" => {
                if args.get(i + 1).map(String::as_str) != Some("text") {
                    return None;
                }
                i += 1;
            }
            arg if arg.starts_with('-') => return None,
            arg => {
                if prompt.is_some() {
                    return None;
                }
                prompt = Some(arg);
            }
        }
        i += 1;
    }
    if !has_print {
        return None;
    }
    let mut words = prompt?.split_whitespace();
    let command = words.next().filter(|word| *word == "/doctor")?;
    Some(
        std::iter::once(command)
            .chain(words)
            .map(str::to_owned)
            .collect(),
    )
}

async fn dispatch_cloud_commands(
    args: &[String],
    flags: GlobalFlags,
    output: &Output,
) -> Option<i32> {
    let command = args.first().map(String::as_str);
    if let Some("connect") = command {
        return Some(
            crate::connect_cli::run(&args[1..], flags.ephemeral || flags.no_config, output).await,
        );
    }
    if command == Some("auth") && args.get(1).is_some_and(|arg| arg == "device-code") {
        return Some(crate::device_auth_cli::run(&args[2..], true, output).await);
    }
    if command == Some("devices") {
        return Some(
            crate::device_auth_cli::devices(&args[1..], flags.ephemeral || flags.no_config, output)
                .await,
        );
    }
    if command == Some("login") && (args.len() == 1 || device_code_flag(&args[1..]).is_some()) {
        let mut options = args[1..].to_vec();
        if let Some(flag) = device_code_flag(&options) {
            options.remove(flag);
        }
        if flags.no_config && !flags.ephemeral && !options.iter().any(|a| a == "--ephemeral") {
            output.write_line_stderr("使用 --no-config 时无法保存设备，请选 --ephemeral");
            return Some(1);
        }
        if flags.offline {
            options.push("--offline".into());
        }
        return Some(crate::device_auth_cli::run(&options, flags.ephemeral, output).await);
    }
    None
}

async fn run_cloud_command(args: &[String], flags: GlobalFlags, output: &Output) -> i32 {
    crate::cloud_cli::run(args, flags.ephemeral, flags.no_config, output).await
}

fn dispatch_protocol(args: &[String], output: &Output) -> i32 {
    crate::protocol_cli::run(&args[1..], &get_agent_dir(), output)
}

fn dispatch_import(args: &[String], flags: GlobalFlags, output: &Output) -> i32 {
    crate::import_cli::run(
        &args[1..],
        &process_cwd(),
        &get_agent_dir().to_string_lossy(),
        flags.no_config,
        output,
    )
}

pub(super) async fn dispatch_top_level(args: &[String], flags: GlobalFlags) -> Option<i32> {
    let output = Output::process();
    let command = args.first().map(String::as_str);
    if let Some(code) =
        crate::pm_remote::dispatch(args, flags.ephemeral || flags.no_config, &output).await
    {
        return Some(code);
    }
    if command == Some("daemon") {
        return Some(
            crate::executor::cli(&args[1..], flags.no_config || flags.ephemeral, &output).await,
        );
    }
    if command == Some("backup") {
        return Some(
            crate::backup::cli(&args[1..], flags.no_config || flags.ephemeral, &output).await,
        );
    }
    if let Some(code) = crate::product::cli(args, flags.ephemeral || flags.no_config, &output) {
        return Some(code);
    }
    if let Some(code) = dispatch_cloud_commands(args, flags, &output).await {
        return Some(code);
    }
    let print_doctor = parse_headless_doctor_args(args);
    if flags.ephemeral && (command.is_some_and(blocked_in_ephemeral) || print_doctor.is_some()) {
        output.write_line_stderr("Error: this subcommand is unavailable with --ephemeral");
        return Some(1);
    }
    // Doctor 在加载配置和初始化日志前返回。
    if crate::doctor::is_doctor_command(args) || print_doctor.is_some() {
        let doctor_args = print_doctor.as_deref().unwrap_or(args);
        return Some(
            match crate::doctor::run_doctor_command_with_policy(
                doctor_args,
                flags.settings_policy(),
                &output,
            )
            .await
            {
                Ok(code) => code,
                Err(exit) => exit.code,
            },
        );
    }
    match command {
        Some("cloud") => Some(run_cloud_command(&args[1..], flags, &output).await),
        Some("sync") => Some(crate::sync_cli::run(
            &args[1..],
            flags.ephemeral,
            &get_agent_dir(),
            &output,
        )),
        Some("work") => Some(work_command(&args[1..], flags.settings_policy(), &output).await),
        Some("worktree") => {
            Some(crate::worktree_cli::run(&args[1..], flags.no_config, &output).await)
        }
        Some("flow") => Some(dispatch_flow(args, flags, &output).await),
        Some("sessions") if args.get(1).is_none_or(|arg| arg != "purge") => {
            Some(crate::sessions_cli::run_read_only(
                &args[1..],
                &process_cwd(),
                &get_agent_dir(),
                flags.settings_policy(),
                &output,
            ))
        }
        Some("sessions") => {
            let cwd = process_cwd();
            let agent_dir = get_agent_dir();
            let settings =
                crate::sessions_cli::read_only_settings(&cwd, &agent_dir, flags.settings_policy());
            Some(crate::sessions_cli::purge(
                &args[2..],
                &agent_dir,
                &settings,
                &output,
                &CancellationToken::new(),
            ))
        }
        Some("stats") => Some(
            match crate::stats_cli::run_with_policy(
                &args[1..],
                &get_agent_dir(),
                flags.settings_policy(),
                &output,
                &CancellationToken::new(),
            ) {
                Ok(code) => code,
                Err(exit) => exit.code,
            },
        ),
        Some("protocol") => Some(dispatch_protocol(args, &output)),
        Some("skill") => Some(super::skill_cli::run(
            &args[1..],
            &process_cwd(),
            &get_agent_dir().to_string_lossy(),
            &output,
        )),
        Some("import") => Some(dispatch_import(args, flags, &output)),
        Some("ide") => Some(crate::ide_cli::run(&args[1..], &output)),
        Some("update") if crate::package_manager_cli::is_native_update(args) => Some(
            handle_package_command_with_policy(
                args,
                PackageCommandRuntimeOptions {
                    cwd: process_cwd(),
                    agent_dir: get_agent_dir().to_string_lossy().into_owned(),
                    extension_factories: Vec::new(),
                    output,
                },
                flags.settings_policy(),
            )
            .await
            .exit_code,
        ),
        _ => None,
    }
}

async fn dispatch_flow(args: &[String], flags: GlobalFlags, output: &Output) -> i32 {
    crate::flow_cli::run(
        &args[1..],
        flags.no_config,
        flags.offline,
        flags.ephemeral,
        output,
    )
    .await
}

pub(super) async fn dispatch_resource_commands(
    args: &[String],
    cwd: &str,
    agent_dir: &str,
    extension_factories: &[InlineExtension],
    policy: SettingsLoadPolicy,
    output: &Output,
) -> Option<i32> {
    // 8. package 命令。
    let package_outcome = handle_package_command_with_policy(
        args,
        PackageCommandRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            extension_factories: clone_inline_extensions(extension_factories),
            output: output.clone(),
        },
        policy,
    )
    .await;
    if package_outcome.handled {
        // TS 在 win32 上让成功的 `kiana update` 自然 drain；Rust 侧同样只是返回 0。
        return Some(package_outcome.exit_code);
    }

    // 9. 资源配置入口：`packages` 为正式名，`config` 为弃用别名。
    let config_outcome = handle_config_command_with_policy(
        args,
        PackageCommandRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            extension_factories: clone_inline_extensions(extension_factories),
            output: output.clone(),
        },
        policy,
    )
    .await;
    if config_outcome.handled {
        return Some(config_outcome.exit_code);
    }

    // 10. `kiana mcp ...`。
    if args.first().map(String::as_str) == Some("mcp") {
        let log_output = output.clone();
        let error_output = output.clone();
        let options = kiana_extensions::builtins::McpCommandOptions {
            log: Some(Arc::new(move |message: &str| {
                log_output.write_line_stdout(message);
            })),
            error: Some(Arc::new(move |message: &str| {
                error_output.write_line_stderr(message);
            })),
            ..kiana_extensions::builtins::McpCommandOptions::new(cwd, agent_dir)
        };
        let code = kiana_extensions::builtins::run_mcp_command(args[1..].to_vec(), options).await;
        return Some(code);
    }

    // 10.5 `kiana memory ...`。
    if args.first().map(String::as_str) == Some("memory") {
        let options = PackageCommandRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            extension_factories: clone_inline_extensions(extension_factories),
            output: output.clone(),
        };
        let outcome = crate::memory_cli::handle_memory_command_with_policy(
            args[1..].to_vec(),
            options,
            policy,
        )
        .await;
        return Some(outcome.exit_code);
    }
    None
}

async fn work_command(args: &[String], policy: SettingsLoadPolicy, output: &Output) -> i32 {
    if args.first().is_some_and(|command| command == "auto") {
        return crate::work_cli::auto::run(&args[1..], policy, output).await;
    }
    crate::work_cli::run(args, policy, output).await
}
