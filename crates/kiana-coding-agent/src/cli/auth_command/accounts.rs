//! Parser for account management commands.

use super::{
    Args, AuthCommand, AuthCommandError, AuthCommandKind, get_auth_command_name,
    get_auth_command_usage,
};

#[derive(Default)]
pub(crate) struct AccountAuthOptions {
    pub json: bool,
    pub api_key_stdin: bool,
    pub account: Option<String>,
    pub offline: bool,
}

pub(crate) fn parse_account_auth_args(
    command: &AuthCommand,
) -> Result<(Args, AccountAuthOptions), AuthCommandError> {
    use AuthCommandKind::{Login, Logout, Status, SwitchAccount};

    let mut options = AccountAuthOptions::default();
    let mut common = Vec::new();
    let mut args = command.args.iter();
    let mut positional = None;
    let mut explicit_provider = false;
    while let Some(arg) = args.next() {
        match (command.kind, arg.as_str()) {
            (Status, "--json") => options.json = true,
            (Status, "--text") => options.json = false,
            (Login, "--api-key-stdin") => options.api_key_stdin = true,
            (Login | SwitchAccount, "--account") if options.account.is_none() => {
                let alias = args
                    .next()
                    .filter(|value| !value.starts_with('-') && !value.trim().is_empty())
                    .ok_or_else(|| AuthCommandError::new("--account requires a non-empty alias"))?;
                options.account = Some(alias.trim().to_owned());
            }
            (Login, "--console" | "--claudeai") => {
                return Err(AuthCommandError::new(
                    "Anthropic requires an API key. Use kiana auth login --provider anthropic --api-key-stdin",
                ));
            }
            (Status, "--model")
            | (SwitchAccount, "--session-id")
            | (_, "--provider" | "--settings" | "--config" | "--config-json" | "--profile") => {
                let value = args
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| AuthCommandError::new(format!("{arg} requires a value")))?;
                explicit_provider |= arg == "--provider";
                common.extend([arg.clone(), value.clone()]);
            }
            (_, "--no-config" | "--approve" | "--no-approve" | "--offline" | "--ephemeral") => {
                common.push(arg.clone())
            }
            (Logout, provider) if !provider.starts_with('-') && positional.is_none() => {
                positional = Some(arg.clone());
            }
            _ => {
                return Err(AuthCommandError::new(format!(
                    "Invalid argument for {}. Usage: {}",
                    get_auth_command_name(command.kind),
                    get_auth_command_usage(command.kind)
                )));
            }
        }
    }
    if explicit_provider && positional.is_some() {
        return Err(AuthCommandError::new(
            "Specify the provider either positionally or with --provider",
        ));
    }
    let mut parsed = crate::cli::args::parse_args(&common);
    parsed.provider = parsed.provider.or(positional);
    Ok((parsed, options))
}
