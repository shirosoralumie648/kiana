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
use crate::cli::setup::Output;
use crate::credential_store_factory::InvocationCredentialStore;
use crate::ephemeral::{
    EphemeralSessionGuard, ReadApiKeyError, clear_credential, read_api_key_from_stdin,
};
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
use kiana_ai::auth::types::{
    ApiKeyCredential, AuthInteraction, AuthType, Credential, LoginOptions,
};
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
    options: AccountAuthOptions,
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
    let default_provider = settings
        .get_default_provider()
        .filter(|provider| !provider.is_empty())
        .unwrap_or_else(|| "anthropic".into());
    let provider = parsed
        .provider
        .as_deref()
        .map(kiana_json::js_trim)
        .unwrap_or(&default_provider);
    let auth_path = default_auth_path();
    let mode = if parsed.ephemeral {
        CredentialsStoreMode::Ephemeral
    } else {
        settings.get_credentials_store()
    };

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
    let known_provider =
        !matches!(model, Some(None)) && catalog.get_provider(selected_provider).is_some();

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
        return 2;
    }

    if kind == AuthCommandKind::Login && !options.api_key_stdin {
        if headless_login() {
            output.write_line_stderr("当前环境可能没有浏览器。登录 Kiana 云端可用 kiana login --device-code，在其他设备确认。模型渠道密钥可通过 --api-key-stdin 输入。");
        }
        if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
            output.write_line_stderr("no tty: pass --api-key-stdin");
            return 1;
        }
        if (options.console || options.claudeai) && selected_provider != "anthropic" {
            output.write_line_stderr("--console and --claudeai select an Anthropic login");
            return 2;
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

fn headless_login() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    set("SSH_CONNECTION")
        || set("SSH_TTY")
        || set("SSH_CLIENT")
        || (cfg!(target_os = "linux") && !set("DISPLAY") && !set("WAYLAND_DISPLAY"))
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
            if logout_invocation(auth_path, mode, provider).await? {
                output.write_line_stdout(&format!("Logged out of {provider}"));
            } else {
                output.write_line_stdout("Not logged in");
            }
            return Ok(());
        }

        let key = if options.api_key_stdin {
            Some(read_api_key_from_stdin().await.map_err(|error| {
                let code = match error {
                    ReadApiKeyError::Empty => "empty_api_key",
                    _ => "invalid_api_key",
                };
                AuthStatusError::new(code, error.to_string())
            })?)
        } else {
            None
        };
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
                console: options.console,
            };
            runtime
                .login(
                    provider,
                    AuthType::OAuth,
                    &interaction as &dyn AuthInteraction,
                    LoginOptions::default(),
                )
                .await
                .map_err(|error| match error {
                    ModelRuntimeError::Auth(error) if error.error_code.is_some() => {
                        store_error(&error)
                    }
                    _ => AuthStatusError::new(
                        "invalid_api_key",
                        "OAuth login failed for this provider. To use a key, pass --api-key-stdin",
                    ),
                })?;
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
