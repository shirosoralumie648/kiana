//! 解析设置文件回滚与备份子命令，并将存储层结果转换为 CLI 输出和退出码。

use std::path::Path;

use kiana_config::settings::FileSettingsStorage;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::permissions::local_settings_path;
use kiana_config::settings::versioning::{RollbackError, list_backups, rollback_file};
use kiana_core::config::APP_NAME;
use kiana_core::paths::{PathInputOptions, resolve_path};
use tokio_util::sync::CancellationToken;

use crate::cli::Output;
use crate::package_manager_cli::PackageCommandRuntimeOptions;

/// 设置文件子命令的处理结果。未接管的参数由现有资源配置入口处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCommandOutcome {
    NotHandled,
    Handled { exit_code: i32 },
}

#[derive(Clone, Copy)]
enum ConfigCommand {
    Rollback,
    Backups,
}

impl ConfigCommand {
    fn usage(self) -> String {
        let options = match self {
            Self::Rollback => "rollback --scope user|project|local [--to <version>] [--force]",
            Self::Backups => "backups --scope user|project|local",
        };
        format!("Usage: {APP_NAME} config {options}")
    }
}

struct ConfigArgs {
    scope: ConfigLayerSource,
    version: Option<u64>,
    force: bool,
}

fn parse_config_args(command: ConfigCommand, args: &[String]) -> Result<ConfigArgs, String> {
    let mut args = args.iter().map(String::as_str);
    let mut scope = None;
    let mut version = None;
    let mut force = false;
    while let Some(arg) = args.next() {
        match arg {
            "--scope" => {
                scope = Some(match args.next() {
                    Some("user") => ConfigLayerSource::User,
                    Some("project") => ConfigLayerSource::Project,
                    Some("local") => ConfigLayerSource::Local,
                    Some(value) => return Err(format!("Unsupported --scope value {value:?}.")),
                    None => return Err("Missing value for --scope.".to_string()),
                });
            }
            "--to" if matches!(command, ConfigCommand::Rollback) => {
                let value = args
                    .next()
                    .ok_or_else(|| "Missing value for --to.".to_string())?;
                version = Some(
                    value
                        .parse()
                        .map_err(|_| format!("Invalid settings version {value:?}."))?,
                );
            }
            "--force" if matches!(command, ConfigCommand::Rollback) => force = true,
            _ => return Err(format!("Unexpected argument {arg:?}.")),
        }
    }
    Ok(ConfigArgs {
        scope: scope.ok_or_else(|| "Missing required --scope.".to_string())?,
        version,
        force,
    })
}

/// 只接管 `config rollback` 和 `config backups`，通过注入的输出通道写出结果。
pub fn handle_settings_config_command(
    args: &[String],
    options: &PackageCommandRuntimeOptions,
) -> ConfigCommandOutcome {
    handle_settings_config_command_with_policy(args, options, SettingsLoadPolicy::default())
}

pub(crate) fn handle_settings_config_command_with_policy(
    args: &[String],
    options: &PackageCommandRuntimeOptions,
    policy: SettingsLoadPolicy,
) -> ConfigCommandOutcome {
    let [config, command, rest @ ..] = args else {
        return ConfigCommandOutcome::NotHandled;
    };
    let command = match (config.as_str(), command.as_str()) {
        ("config", "rollback") => ConfigCommand::Rollback,
        ("config", "backups") => ConfigCommand::Backups,
        _ => return ConfigCommandOutcome::NotHandled,
    };
    let output = &options.output;
    if rest
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(&command.usage());
        return ConfigCommandOutcome::Handled { exit_code: 0 };
    }
    if matches!(command, ConfigCommand::Rollback) && policy.read_only {
        output.write_line_stderr("settings are read-only (--no-config)");
        return ConfigCommandOutcome::Handled { exit_code: 1 };
    }
    let args = match parse_config_args(command, rest) {
        Ok(args) => args,
        Err(error) => {
            output.write_line_stderr(&error);
            output.write_line_stderr(&command.usage());
            return ConfigCommandOutcome::Handled { exit_code: 3 };
        }
    };

    let storage = FileSettingsStorage::new(&options.cwd, &options.agent_dir);
    let path = match args.scope {
        ConfigLayerSource::User => Path::new(storage.global_settings_path()).to_path_buf(),
        ConfigLayerSource::Project => Path::new(storage.project_settings_path()).to_path_buf(),
        ConfigLayerSource::Local => {
            let cwd = resolve_path(&options.cwd, ".", &PathInputOptions::default());
            local_settings_path(Path::new(&cwd))
        }
        _ => unreachable!("scope checked by parse_config_args"),
    };
    let exit_code = match command {
        ConfigCommand::Rollback => {
            let cancel = CancellationToken::new();
            match rollback_file(
                &path,
                Path::new(&options.agent_dir),
                args.scope,
                args.version,
                args.force,
                &cancel,
            ) {
                Ok(backup) => {
                    output.write_line_stdout(&format!("Restored {path:?} from {:?}.", backup.path));
                    0
                }
                Err(error) => report_rollback_error(error, output),
            }
        }
        ConfigCommand::Backups => match list_backups(&path) {
            Ok(backups) => {
                for backup in backups {
                    let line = serde_json::json!({
                        "version": backup.version,
                        "path": backup.path.to_string_lossy(),
                        "createdAt": backup.created_at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
                        "sha256": backup.sha256,
                    });
                    output.write_line_stdout(&kiana_json::stringify(&line));
                }
                0
            }
            Err(error) => {
                output.write_line_stderr(&format!("Failed to list backups for {path:?}: {error}"));
                1
            }
        },
    };
    ConfigCommandOutcome::Handled { exit_code }
}

fn report_rollback_error(error: RollbackError, output: &Output) -> i32 {
    match error {
        RollbackError::NoBackup {
            requested: Some(requested),
            available,
        } => {
            output.write_line_stderr(&format!("No backup for version {requested}."));
            let versions = if available.is_empty() {
                "(none)".to_string()
            } else {
                available
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            output.write_line_stderr(&format!("Available versions: {versions}"));
            3
        }
        RollbackError::NoBackup {
            requested: None, ..
        } => {
            output.write_line_stderr("No settings backups found.");
            3
        }
        error @ RollbackError::Conflict { .. } => {
            output.write_line_stderr(&error.to_string());
            2
        }
        error => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}
