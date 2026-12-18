//! 提前分派渠道认证命令，按本次加载策略读取设置并将检查结果转换为退出码。

use super::account_auth::run_account_auth_command;
use super::support::abort_scope_with_timeout;
use super::support::process_cwd;
use crate::cli::args::Args;
use crate::cli::args::parse_args;
use crate::cli::auth_check::AuthCheckOptions;
use crate::cli::auth_check::AuthCheckReason;
use crate::cli::auth_check::AuthCheckResult;
use crate::cli::auth_check::AuthCheckStatus;
use crate::cli::auth_check::check_provider_auth;
use crate::cli::auth_check::create_auth_check_model_runtime;
use crate::cli::auth_check::get_provider_credential;
use crate::cli::auth_command::AuthCommand;
use crate::cli::auth_command::AuthCommandError;
use crate::cli::auth_command::AuthCommandKind;
use crate::cli::auth_command::auth_command_help_text;
use crate::cli::auth_command::get_auth_command_name;
use crate::cli::auth_command::get_auth_command_usage;
use crate::cli::auth_command::is_account_command;
use crate::cli::auth_command::is_auth_command_help;
use crate::cli::auth_command::parse_account_auth_args;
use crate::cli::auth_command::parse_auth_command;
use crate::cli::auth_command::print_auth_command_help;
use crate::cli::auth_command::validate_auth_command_args;
use crate::cli::credential_print::resolve_credential_for_print;
use crate::cli::setup::CliResult;
use crate::cli::setup::Output;
use crate::cli::setup::Style;
use crate::credential_store_factory::InvocationCredentialStore;
use kiana_config::auth::models_store::InMemoryCodingAgentModelsStore;
use kiana_config::models::runtime::CreateModelRuntimeOptions;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::models::runtime::ModelsPathOption;
use kiana_config::settings::ProfileSelector;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::SettingsManagerCreateOptions;
use kiana_config::settings::cli_overrides::build_cli_layer;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::trust::manager::has_trust_requiring_project_resources;
use kiana_core::config::APP_NAME;
use kiana_core::config::get_agent_dir;
use std::path::Path;
use std::sync::Arc;

/// `runAuthCommand(args)`：`Some(code)` 表示已处理。
pub(super) async fn run_auth_command(
    args: &[String],
    output: &Output,
    settings_policy: SettingsLoadPolicy,
    ephemeral: bool,
) -> CliResult<Option<i32>> {
    let style = Style::detect();
    if is_auth_command_help(args) {
        match args.get(1).map(String::as_str) {
            Some("check" | "print-api-key" | "print-bearer-token") => {
                output.write_stdout(&auth_command_help_text());
            }
            _ => print_auth_command_help(output),
        }
        return Ok(Some(0));
    }

    let command = match parse_auth_command(args) {
        Ok(Some(command)) => command,
        Ok(None) => return Ok(None),
        Err(error) => {
            output.write_line_stderr(&style.red(&format!("Error: {error}")));
            return Ok(Some(1));
        }
    };

    if is_account_command(command.kind) {
        let parsed = parse_account_auth_args(&command);
        let code = match parsed {
            Ok((mut parsed, options)) => {
                parsed.ephemeral |= ephemeral;
                run_account_auth_command(command.kind, parsed, options, output, settings_policy)
                    .await
            }
            Err(error) => {
                output.write_line_stderr(&error.message);
                2
            }
        };
        return Ok(Some(code));
    }

    let mut parsed = parse_args(&command.args);
    parsed.ephemeral |= ephemeral;
    if let Some(option) = parsed.unknown_flags.keys().next() {
        output.write_line_stderr(&style.red(&format!(
            "Unknown option --{option} for \"{}\".",
            get_auth_command_name(command.kind)
        )));
        output.write_line_stderr(&style.dim(&format!(
            "Use \"{APP_NAME} --help\" or \"{}\".",
            get_auth_command_usage(command.kind)
        )));
        return Ok(Some(1));
    }

    match execute_auth_command(&command, parsed, output, settings_policy).await {
        Ok(code) => Ok(Some(code)),
        Err(error) => {
            output.write_line_stderr(&style.red(&format!("Error: {error}")));
            let code = if command.kind == AuthCommandKind::Check {
                2
            } else {
                1
            };
            Ok(Some(code))
        }
    }
}

pub(super) fn auth_command_settings(
    parsed: &Args,
    settings_policy: SettingsLoadPolicy,
) -> Result<SettingsManager, AuthCommandError> {
    if !parsed.diagnostics.is_empty() {
        return Err(AuthCommandError::new(
            parsed
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }

    let cwd = process_cwd();
    let agent_dir = get_agent_dir().to_string_lossy().into_owned();
    let settings = SettingsManager::create_with_policy_and_options(
        &cwd,
        &agent_dir,
        settings_policy,
        SettingsManagerCreateOptions {
            project_trusted: Some(
                !parsed.ephemeral
                    && parsed
                        .project_trust_override
                        .unwrap_or_else(|| !has_trust_requiring_project_resources(&cwd)),
            ),
        },
    );
    if !parsed.config_assignments.is_empty() {
        let layer = build_cli_layer(
            &parsed.config_assignments,
            Path::new(&cwd),
            std::io::stdin().lock(),
        )
        .map_err(|error| AuthCommandError::new(error.to_string()))?;
        settings.set_cli_overrides(layer.value);
    }
    settings.set_profile_selector(ProfileSelector::from_inputs(
        parsed.profile.clone(),
        std::env::var("KIANA_PROFILE").ok(),
    ));

    Ok(settings)
}

/// `runAuthCommand` 的 try 块；错误由调用方按 TS 的 catch 处理。
async fn execute_auth_command(
    command: &AuthCommand,
    parsed: Args,
    output: &Output,
    settings_policy: SettingsLoadPolicy,
) -> Result<i32, AuthCommandError> {
    let settings = auth_command_settings(&parsed, settings_policy)?;

    let kind = command.kind;
    // 两条分支共用本函数：非 `check` 子命令解析并打印凭据；`check` 需要构造凭据存储、
    // 做一次 auth 检查，并把结果映射成退出码 0/1/2（ready/not_ready/invalid）。
    if kind != AuthCommandKind::Check {
        let signal = abort_scope_with_timeout(15_000);
        let credentials = InvocationCredentialStore::open(&settings, false)
            .await
            .map_err(|_| AuthCommandError::new("Failed to resolve credential"))?;
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(credentials.store()),
            models_path: if parsed.ephemeral {
                ModelsPathOption::Disabled
            } else {
                ModelsPathOption::Default
            },
            models_store: parsed
                .ephemeral
                .then(|| Arc::new(InMemoryCodingAgentModelsStore::new()) as _),
            allow_model_network: false,
            signal: Some(signal.clone()),
            ..Default::default()
        })
        .await
        // TS 的外层 catch：非 `AuthCommandError` 一律折叠成固定文案
        // `Failed to resolve credential`（`ModelRuntime.create` 的失败属于这一类）。
        .map_err(|_| AuthCommandError::new("Failed to resolve credential"))?;
        let credential = resolve_credential_for_print(
            &parsed,
            &model_runtime,
            kind,
            command.min_expiry_ms,
            Some(signal),
        )
        .await?;
        output.write_stdout(&format!("{credential}\n"));
        return Ok(0);
    }
    execute_auth_check(command, &parsed, &settings, output).await
}

async fn execute_auth_check(
    command: &AuthCommand,
    parsed: &Args,
    settings: &SettingsManager,
    output: &Output,
) -> Result<i32, AuthCommandError> {
    let kind = command.kind;

    // `check`
    let requested_auth = validate_auth_command_args(parsed, kind)?;
    // TS 内层 catch 的 provider 来源：`requestedAuth.provider ?? requestedAuth.model!`。
    let requested_provider = requested_auth
        .provider
        .clone()
        .or_else(|| requested_auth.model.clone())
        .unwrap_or_default();
    let credentials = InvocationCredentialStore::open(settings, command.no_refresh)
        .await
        .map_err(|error| AuthCommandError::new(error.message))?
        .store();

    let mut result: AuthCheckResult;
    let mut credential: Option<String> = None;
    // `check` 的失败折叠规则：model runtime 创建失败、`checkProviderAuth` 失败、
    // `getProviderCredential` 失败都视为 invalid（退出码 2）；provider 不存在
    // （`provider_not_found`）与缺少凭据（`credentials_not_configured`，含空串凭据）是
    // not_ready（退出码 1）。
    match create_auth_check_model_runtime(Arc::clone(&credentials)).await {
        Ok(model_runtime) => {
            match check_provider_auth(
                parsed,
                &model_runtime,
                AuthCheckOptions {
                    refresh: !command.no_refresh,
                },
            )
            .await
            {
                Ok(found) => {
                    result = found;
                    if command.credentials && result.status == AuthCheckStatus::Ready {
                        match get_provider_credential(
                            &result.provider,
                            &model_runtime,
                            credentials.as_ref(),
                            AuthCheckOptions {
                                refresh: !command.no_refresh,
                            },
                        )
                        .await
                        {
                            Ok(found_credential) => match found_credential {
                                Some(found_credential) => {
                                    // TS 用 `if (!credential)` 判断：空串是假值，状态改为
                                    // `not_ready`，但变量本身仍是 `""`（非 `--json` 输出打印
                                    // 空行；JSON 的 `credential ? {...} : {}` 省略字段）。
                                    if found_credential.is_empty() {
                                        result = AuthCheckResult {
                                            status: AuthCheckStatus::NotReady,
                                            provider: result.provider,
                                            reason: Some(AuthCheckReason::CredentialNotAvailable),
                                            auth_type: None,
                                        };
                                    }
                                    credential = Some(found_credential);
                                }
                                None => {
                                    result = AuthCheckResult {
                                        status: AuthCheckStatus::NotReady,
                                        provider: result.provider,
                                        reason: Some(AuthCheckReason::CredentialNotAvailable),
                                        auth_type: None,
                                    };
                                }
                            },
                            Err(_) => {
                                // TS 的内层 try/catch 把 getProviderCredential 的**任何**异常
                                // 映射为 `{status:"invalid", reason:"invalid_state"}`（退出码 2），
                                // 只有返回空凭据才是 not_ready。
                                result = invalid_auth_result(requested_provider.clone());
                            }
                        }
                    }
                }
                Err(_) => {
                    result = invalid_auth_result(requested_provider.clone());
                }
            }
        }
        Err(_) => {
            result = invalid_auth_result(requested_provider.clone());
        }
    }

    let text = if command.json {
        crate::cli::auth_check::AuthCheckJson::from_result(
            &result,
            credential
                .as_deref()
                .filter(|credential| !credential.is_empty()),
        )
        .to_json()
    } else {
        credential
            .clone()
            .unwrap_or_else(|| result.status.as_str().to_string())
    };
    output.write_stdout(&format!("{text}\n"));
    Ok(match result.status {
        AuthCheckStatus::Ready => 0,
        AuthCheckStatus::NotReady => 1,
        AuthCheckStatus::Invalid => 2,
    })
}

/// `{status:"invalid", provider, reason:"invalid_state"}`。
fn invalid_auth_result(provider: String) -> AuthCheckResult {
    AuthCheckResult {
        status: AuthCheckStatus::Invalid,
        provider,
        reason: Some(AuthCheckReason::InvalidState),
        auth_type: None,
    }
}
