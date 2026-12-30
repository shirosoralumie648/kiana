//! 处理 Kiana 账号的登录、登出和状态查询，按调用环境选择交互方式和输出格式。

use super::auth_dispatch::auth_command_settings;
use crate::cli::args::Args;
use crate::cli::auth_check::create_auth_check_model_runtime;
use crate::cli::auth_check::create_auth_model_runtime;
use crate::cli::auth_command::AccountAuthOptions;
use crate::cli::auth_command::AuthCommandKind;
use crate::cli::auth_command::TerminalAuthInteraction;
use crate::cli::auth_command::logout_provider;
use crate::cli::auth_status::AuthStatus;
use crate::cli::auth_status::AuthStatusError;
use crate::cli::auth_status::check_auth_status;
use crate::cli::auth_status::format_auth_status_text;
use crate::cli::auth_status::public_status_value;
use crate::cli::auth_status::read_auth_json;
use crate::cli::auth_status::store_error;
use crate::cli::provider_login;
use crate::cli::setup::Output;
use crate::credential_store_factory::InvocationCredentialStore;
use crate::ephemeral::{
    EphemeralSessionGuard, ReadApiKeyError, clear_credential, read_api_key_from_stdin,
};
use kiana_ai::auth::login::LoginMethod;
use kiana_ai::auth::types::AuthOperationOptions;
use kiana_ai::utils::abort::AbortScope;
use kiana_config::models::resolver::ResolveCliModelOptions;
use kiana_config::models::resolver::resolve_cli_model;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Arc;

use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::auth::types::{ApiKeyCredential, AuthInteraction, AuthType, Credential};
use kiana_config::auth::account_bindings::{AccountBindingsStore, BOUND_ACCOUNT_PROVIDER};
use kiana_config::auth::storage::default_auth_path;
use kiana_config::models::runtime::ModelRuntimeError;
use kiana_config::settings::CredentialsStoreMode;

pub(super) fn account_auth_context(
    settings: &SettingsManager,
) -> Arc<dyn kiana_ai::auth::types::AuthContext> {
    use kiana_ai::auth::context::default_provider_auth_context;
    use kiana_ai::auth::resolve::overlay_env_auth_context;
    use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};

    let (layers, _, profile) = settings.resolved_with_layers();
    let environment = EffectiveEnv::from_layers(
        &layers,
        profile.map(|(_, source)| source),
        &EnvSnapshot::from_process(),
    );
    overlay_env_auth_context(default_provider_auth_context(), environment.auth_overlay())
}

pub(super) async fn run_account_auth_command(
    kind: AuthCommandKind,
    parsed: Args,
    mut options: AccountAuthOptions,
    output: &Output,
    settings_policy: SettingsLoadPolicy,
) -> i32 {
    let settings = match auth_command_settings(&parsed, settings_policy) {
        Ok(settings) => settings,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return 2;
        }
    };
    if kind == AuthCommandKind::SwitchAccount {
        return switch_account(parsed, options, &settings, output).await;
    }
    let default_provider = settings
        .get_default_provider()
        .filter(|provider| !provider.is_empty())
        .unwrap_or_else(|| "anthropic".into());
    let provider = parsed
        .provider
        .as_deref()
        .map(kiana_json::js_trim)
        .unwrap_or(&default_provider);
    options.offline = parsed.offline || kiana_core::config::is_offline_mode_enabled();
    let auth_path = default_auth_path();
    let mode = if parsed.ephemeral {
        CredentialsStoreMode::Ephemeral
    } else {
        settings.get_credentials_store()
    };

    if !named_login_supported(&parsed, &options, mode) {
        output.write_line_stderr("Use kiana auth login --provider openrouter --account ALIAS --api-key-stdin with a persistent credential store and network access.");
        return 2;
    }

    // Resolve the target before opening a writable store. Unknown providers and usage failures
    // must leave existing credentials untouched.
    let catalog = create_auth_check_model_runtime(Arc::new(InMemoryCredentialStore::new())).await;
    let catalog = match catalog {
        Ok(catalog) => catalog,
        Err(_) => {
            let error =
                AuthStatusError::new("unknown_provider", "Could not load the provider catalog");
            if kind == AuthCommandKind::Status {
                let mut status = AuthStatus::logged_out(provider, mode);
                status.error = Some(error);
                return write_account_status(status, options.json, output);
            }
            output.write_line_stderr(&format!("Error: {error}"));
            return 1;
        }
    };
    let model = parsed.model.as_ref().map(|model| {
        resolve_cli_model(&ResolveCliModelOptions {
            cli_provider: parsed.provider.clone(),
            cli_model: Some(model.clone()),
            cli_thinking: None,
            inline_api_key: false,
            model_runtime: &catalog,
        })
        .model
    });
    let selected_provider = match &model {
        Some(Some(model)) => &model.provider,
        _ => provider,
    };
    let known_provider = !matches!(model, Some(None))
        && (catalog.get_provider(selected_provider).is_some()
            || matches!(
                LoginMethod::for_provider(selected_provider),
                LoginMethod::Local | LoginMethod::Legacy
            ));
    if kind == AuthCommandKind::Status {
        return run_account_status(
            &settings,
            &options,
            output,
            &auth_path,
            mode,
            selected_provider,
            known_provider,
        )
        .await;
    }
    if !known_provider {
        return unknown_provider(&catalog, output);
    }
    if kind == AuthCommandKind::Login {
        let method = catalog.provider_login_method(selected_provider);
        if method.cloud() && !options.api_key_stdin {
            output.write_line_stderr(method.guidance());
            return run_account_status(
                &settings,
                &options,
                output,
                &auth_path,
                mode,
                selected_provider,
                true,
            )
            .await;
        }
        if let Some(code) = check_login(method, &options, output) {
            return code;
        }
    }
    login_or_logout(
        kind,
        &settings,
        &options,
        output,
        (&auth_path, mode),
        (&catalog, selected_provider),
    )
    .await
}

fn named_login_supported(
    parsed: &Args,
    options: &AccountAuthOptions,
    mode: CredentialsStoreMode,
) -> bool {
    options.account.is_none()
        || (parsed.provider.as_deref() == Some(BOUND_ACCOUNT_PROVIDER)
            && mode != CredentialsStoreMode::Ephemeral
            && options.api_key_stdin
            && !options.offline)
}

async fn switch_account(
    parsed: Args,
    options: AccountAuthOptions,
    settings: &SettingsManager,
    output: &Output,
) -> i32 {
    let (Some(session_id), Some(alias)) = (parsed.session_id, options.account) else {
        output
            .write_line_stderr("Usage: kiana auth switch-account --session-id ID --account ALIAS");
        return 2;
    };
    if parsed.ephemeral || parsed.provider.is_some() {
        output.write_line_stderr("Account switching supports saved OpenRouter Agent sessions");
        return 2;
    }
    let bindings = AccountBindingsStore::for_agent_dir(&settings.agent_dir());
    let result =
        tokio::task::spawn_blocking(move || bindings.switch_openrouter_scope(&session_id, &alias))
            .await;
    match result {
        Ok(Ok(view)) => {
            output.write_line_stdout(&view.display_line());
            0
        }
        Ok(Err(error)) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}

fn unknown_provider(catalog: &kiana_config::models::runtime::ModelRuntime, output: &Output) -> i32 {
    let mut providers: Vec<_> = catalog
        .get_providers()
        .iter()
        .filter_map(|provider| public_status_value(provider.id(), &[]))
        .collect();
    providers.sort();
    output.write_line_stderr(&format!(
        "Error: unknown_provider: Unknown provider. Available providers: {}",
        providers.join(", ")
    ));
    2
}

fn check_login(method: LoginMethod, options: &AccountAuthOptions, output: &Output) -> Option<i32> {
    if method == LoginMethod::Legacy {
        output.write_line_stderr(method.guidance());
        return Some(2);
    }
    if method == LoginMethod::Local {
        output.write_line_stdout(method.guidance());
        return Some(0);
    }
    if options.api_key_stdin {
        return None;
    }
    if provider_login::headless() {
        output.write_line_stderr("SSH 可在其他设备打开链接，再粘贴完整回调地址或确认设备码。Kiana 云账号请用 kiana login --device-code。");
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        output.write_line_stderr("no tty: pass --api-key-stdin");
        return Some(1);
    }
    if method.interactive() && options.offline {
        output.write_line_stderr("当前处于离线模式，无法打开账号授权。");
        return Some(1);
    }
    None
}

async fn read_key(
    options: &AccountAuthOptions,
    catalog: &kiana_config::models::runtime::ModelRuntime,
    provider: &str,
    output: &Output,
) -> Result<Option<crate::ephemeral::SecretString>, AuthStatusError> {
    let key = if options.api_key_stdin {
        Some(read_api_key_from_stdin().await.map_err(|error| {
            let code = match error {
                ReadApiKeyError::Empty => "empty_api_key",
                _ => "invalid_api_key",
            };
            AuthStatusError::new(code, error.to_string())
        })?)
    } else if catalog.provider_login_method(provider).interactive() {
        None
    } else {
        let page = provider_login::setup_link(catalog, provider);
        let read = kiana_ai::cli::read_terminal_answer(|| {
            output.write_line_stderr(&format!("{provider} · API 密钥（输入隐藏）\n{page}"));
        });
        let key = tokio::select! {
            value=read=>value.ok().flatten(),
            _=tokio::signal::ctrl_c()=>None,
        }
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(|| AuthStatusError::new("empty_api_key", "No API key entered"))?;
        Some(key.trim().to_owned().into())
    };
    Ok(key)
}

async fn run_account_status(
    settings: &SettingsManager,
    options: &AccountAuthOptions,
    output: &Output,
    auth_path: &str,
    mode: CredentialsStoreMode,
    selected_provider: &str,
    known_provider: bool,
) -> i32 {
    let mut status = AuthStatus::logged_out(selected_provider, mode);
    let check = async {
        if EphemeralSessionGuard::active_store().is_none() {
            read_auth_json(Path::new(auth_path))?;
        }
        if !known_provider {
            return Err(AuthStatusError::new(
                "unknown_provider",
                "Could not resolve an auth provider",
            ));
        }
        let configured = InvocationCredentialStore::open(settings, false)
            .await
            .map_err(|error| store_error(&error))?;
        let credentials = configured.store();
        let runtime = create_auth_model_runtime(
            Arc::clone(&credentials),
            Some(account_auth_context(settings)),
        )
        .await
        .map_err(|_| {
            AuthStatusError::new(
                "invalid_api_key",
                "Could not initialize provider authentication",
            )
        })?;
        let result = check_auth_status(
            &mut status,
            selected_provider,
            &runtime,
            credentials.as_ref(),
            options.offline,
        )
        .await;
        status.credential_store = configured.effective_store().into();
        status.warnings = configured
            .warnings()
            .into_iter()
            .map(|warning| {
                if warning.starts_with("keyring unavailable: ") {
                    "keyring unavailable: using file credentials".into()
                } else {
                    warning
                }
            })
            .collect();
        result
    }
    .await;
    if let Err(error) = check {
        status.logged_in = false;
        status.auth_method = crate::cli::auth_status::AuthMethod::None;
        status.error = Some(error);
    }
    write_account_status(status, options.json, output)
}

async fn login_or_logout(
    kind: AuthCommandKind,
    settings: &SettingsManager,
    options: &AccountAuthOptions,
    output: &Output,
    (auth_path, mode): (&str, CredentialsStoreMode),
    (catalog, provider): (&kiana_config::models::runtime::ModelRuntime, &str),
) -> i32 {
    let result = async {
        if kind == AuthCommandKind::Logout {
            let warning =
                provider_login::revocation_warning(settings, provider, options.offline).await;
            if logout_invocation(auth_path, mode, provider).await? {
                if let Some(warning) = warning {
                    output.write_line_stderr(warning);
                }
                output.write_line_stdout(&format!("Logged out of {provider}"));
            } else {
                output.write_line_stdout("Not logged in");
            }
            return Ok(());
        }

        let key = read_key(options, catalog, provider, output).await?;
        if matches!(
            mode,
            CredentialsStoreMode::File | CredentialsStoreMode::Auto
        ) {
            read_auth_json(Path::new(auth_path))?;
        }
        if let Some(key) = &key {
            catalog
                .verify_provider_key(provider, key)
                .await
                .map_err(|err| {
                    let reason = crate::terminal_ui::model_catalog::probe_error(err);
                    AuthStatusError::new("invalid_api_key", format!("{reason} 未保存密钥。"))
                })?;
        }
        let credentials = InvocationCredentialStore::open(settings, false)
            .await
            .map_err(|error| store_error(&error))?
            .store();
        if let Some(alias) = &options.account {
            return save_named_openrouter_key(settings, alias, key, credentials, output).await;
        }
        if let Some(key) = key {
            let saved = credentials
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
                    AuthOperationOptions::default(),
                )
                .await
                .map_err(|error| store_error(&error))?;
            saved.into_iter().for_each(clear_credential);
        } else {
            let runtime =
                create_auth_model_runtime(credentials, Some(account_auth_context(settings)))
                    .await
                    .map_err(|_| {
                        AuthStatusError::new(
                            "invalid_api_key",
                            "Could not initialize provider authentication",
                        )
                    })?;
            let interaction = TerminalAuthInteraction {
                output: output.clone(),
                signal: AbortScope::new(),
            };
            let result = runtime.login(
                provider,
                AuthType::OAuth,
                &interaction as &dyn AuthInteraction,
                provider_login::options(mode),
            );
            tokio::pin!(result);
            let credential = tokio::select! {
                done=&mut result=>done,
                _=tokio::signal::ctrl_c()=>{
                    interaction.signal.abort();
                    result.await
                }
            }
            .map_err(|error| match error {
                ModelRuntimeError::Auth(error) if error.error_code.is_some() => store_error(&error),
                _ => AuthStatusError::new(
                    "invalid_api_key",
                    "账号授权失败或已取消。重新授权，或用 --api-key-stdin 输入密钥。",
                ),
            })?;
            let summary = provider_login::signed_in(&credential);
            clear_credential(credential);
            output.write_line_stdout(&format!("Logged in to {provider} · {summary}"));
            return Ok(());
        }
        output.write_line_stdout(&format!("Logged in to {provider}"));
        Ok::<_, AuthStatusError>(())
    }
    .await;

    match result {
        Ok(()) => 0,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}

async fn save_named_openrouter_key(
    settings: &SettingsManager,
    alias: &str,
    key: Option<crate::ephemeral::SecretString>,
    credentials: Arc<dyn kiana_ai::auth::types::CredentialStore>,
    output: &Output,
) -> Result<(), AuthStatusError> {
    let key =
        key.ok_or_else(|| AuthStatusError::new("empty_api_key", "OpenRouter API key is missing"))?;
    let summary = AccountBindingsStore::for_agent_dir(&settings.agent_dir())
        .save_openrouter_key(credentials, alias, key.into_inner())
        .await
        .map_err(|error| store_error(&error))?;
    output.write_line_stdout(&summary.display_line());
    Ok(())
}

async fn logout_invocation(
    auth_path: &str,
    mode: CredentialsStoreMode,
    provider: &str,
) -> Result<bool, AuthStatusError> {
    if let Some(store) = EphemeralSessionGuard::active_store() {
        store
            .delete(provider, AuthOperationOptions::default())
            .await
            .map_err(|error| store_error(&error))?;
        return Ok(false);
    }
    logout_provider(Path::new(auth_path), mode, provider).await
}

fn write_account_status(status: AuthStatus, json: bool, output: &Output) -> i32 {
    if let Some(error) = &status.error {
        output.write_line_stderr(&format!("Warning: {error}"));
    }
    let text = if json {
        status.to_json()
    } else {
        format_auth_status_text(&status)
    };
    output.write_line_stdout(&text);
    i32::from(!status.logged_in)
}
