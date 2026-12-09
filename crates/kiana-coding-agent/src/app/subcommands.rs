use super::support::clone_inline_extensions;
use super::support::process_cwd;
use crate::cli::setup::Output;
use crate::package_manager_cli::PackageCommandRuntimeOptions;
use crate::package_manager_cli::handle_config_command;
use crate::package_manager_cli::handle_package_command;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::SettingsManagerCreateOptions;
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
    )
}

pub(super) fn normalize_global_flags(args: &mut [String]) {
    let prefix = args
        .iter()
        .take_while(|arg| matches!(arg.as_str(), "--ephemeral" | "--offline" | "--no-config"))
        .count();
    if prefix == 0 {
        return;
    }
    let rest = &args[prefix..];
    let command_len = match rest.first().map(String::as_str) {
        Some("sync" | "connect") => 1,
        Some("login") if device_code_flag(&rest[1..]).is_some() => 1,
        Some("auth") => rest.len().min(2),
        Some(command) if blocked_in_ephemeral(command) => 1,
        _ => return,
    };
    args[..prefix + command_len].rotate_left(prefix);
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

pub(super) async fn dispatch_top_level(args: &[String], ephemeral: bool) -> Option<i32> {
    let output = Output::process();
    let command = args.first().map(String::as_str);
    if let Some("connect") = command {
        return Some(crate::connect_cli::run(&args[1..], ephemeral, &output).await);
    }
    if command == Some("auth") && args.get(1).is_some_and(|arg| arg == "device-code") {
        return Some(crate::device_auth_cli::run(&args[2..], true, &output).await);
    }
    if command == Some("login")
        && let Some(flag) = device_code_flag(&args[1..])
    {
        let mut options = args[1..].to_vec();
        options.remove(flag);
        return Some(crate::device_auth_cli::run(&options, ephemeral, &output).await);
    }
    if ephemeral && command.is_some_and(blocked_in_ephemeral) {
        output.write_line_stderr("Error: this subcommand is unavailable with --ephemeral");
        return Some(1);
    }
    // Doctor 在加载配置和初始化日志前返回。
    let print_doctor = parse_headless_doctor_args(args);
    if crate::doctor::is_doctor_command(args) || print_doctor.is_some() {
        let doctor_args = print_doctor.as_deref().unwrap_or(args);
        return Some(
            match crate::doctor::run_doctor_command(doctor_args, &Output::process()).await {
                Ok(code) => code,
                Err(exit) => exit.code,
            },
        );
    }
    match command {
        Some("sync") => Some(crate::sync_cli::run(
            &args[1..],
            ephemeral,
            &get_agent_dir(),
            &output,
        )),
        Some("work") => Some(crate::work_cli::run(&args[1..], &output).await),
        Some("worktree") => Some(crate::worktree_cli::run(&args[1..], &output).await),
        Some("sessions") if args.get(1).is_none_or(|arg| arg != "purge") => {
            Some(crate::sessions_cli::run_read_only(
                &args[1..],
                &process_cwd(),
                &get_agent_dir(),
                &output,
            ))
        }
        Some("sessions") => {
            let cwd = process_cwd();
            let agent_dir = get_agent_dir();
            let settings = SettingsManager::create_with_policy_and_options(
                &cwd,
                &agent_dir.to_string_lossy(),
                SettingsLoadPolicy {
                    read_only: true,
                    ..SettingsLoadPolicy::default()
                },
                SettingsManagerCreateOptions::default(),
            );
            Some(crate::sessions_cli::purge(
                &args[2..],
                &agent_dir,
                &settings,
                &output,
                &CancellationToken::new(),
            ))
        }
        Some("stats") => Some(
            match crate::stats_cli::run(
                &args[1..],
                &get_agent_dir(),
                &output,
                &CancellationToken::new(),
            ) {
                Ok(code) => code,
                Err(exit) => exit.code,
            },
        ),
        Some("protocol") => Some(crate::protocol_cli::run(
            &args[1..],
            &get_agent_dir(),
            &output,
        )),
        Some("update") if crate::package_manager_cli::is_native_update(args) => Some(
            handle_package_command(
                args,
                PackageCommandRuntimeOptions {
                    cwd: process_cwd(),
                    agent_dir: get_agent_dir().to_string_lossy().into_owned(),
                    extension_factories: Vec::new(),
                    output,
                },
            )
            .await
            .exit_code,
        ),
        _ => None,
    }
}

pub(super) async fn dispatch_resource_commands(
    args: &[String],
    cwd: &str,
    agent_dir: &str,
    extension_factories: &[InlineExtension],
    output: &Output,
) -> Option<i32> {
    // 8. package 命令。
    let package_outcome = handle_package_command(
        args,
        PackageCommandRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            extension_factories: clone_inline_extensions(extension_factories),
            output: output.clone(),
        },
    )
    .await;
    if package_outcome.handled {
        // TS 在 win32 上让成功的 `kiana update` 自然 drain；Rust 侧同样只是返回 0。
        return Some(package_outcome.exit_code);
    }

    // 9. 资源配置入口：`packages` 为正式名，`config` 为弃用别名。
    let config_outcome = handle_config_command(
        args,
        PackageCommandRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            extension_factories: clone_inline_extensions(extension_factories),
            output: output.clone(),
        },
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
        let outcome = crate::memory_cli::handle_memory_command(args[1..].to_vec(), options).await;
        return Some(outcome.exit_code);
    }
    None
}
