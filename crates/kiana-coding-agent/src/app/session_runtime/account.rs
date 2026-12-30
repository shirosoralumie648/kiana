//! Restrict the first account-bound entry point to a local Agent text request.

use super::{
    AgentSessionRuntimeError, AgentSessionServices, AppMode, Args, BuiltSessionOptions,
    CreateRuntimeCaptures, Path, SessionManager,
};
use crate::cli::args::{Application, InputFormat, Mode};
use kiana_config::auth::account_bindings::{
    AccountBindingsStore, BOUND_ACCOUNT_PROVIDER, SessionAccountBinding,
};
use kiana_config::settings::CredentialsStoreMode;
use kiana_session::{continuity::ContinuityOptions, sdk::NoTools};

const USAGE: &str = "固定账号会话请用 kiana -p --app agent --provider openrouter --model MODEL --no-tools --no-extensions --no-mcp --no-memory。首次绑定或切换时加 --account ALIAS。";

fn supports_account(args: &Args) -> bool {
    args.print
        && args.application == Some(Application::Agent)
        && args.provider.as_deref() == Some(BOUND_ACCOUNT_PROVIDER)
        && args.model.is_some()
        && args.no_tools
        && args.no_extensions
        && args.no_mcp
        && args.memory == Some(false)
        && args.mode.is_none_or(|mode| mode == Mode::Text)
        && args.input_format != Some(InputFormat::StreamJson)
        && args
            .output_format
            .is_none_or(|format| format == crate::cli::args::OutputFormat::Text)
        && args.list_models.is_none()
        && args.tools.is_none()
        && args.extensions.is_none()
        && args.agents.is_none()
        && args.models.is_none()
        && args.fallback_models.is_empty()
        && !args.help
        && !args.version
        && !args.ephemeral
        && !args.no_session
        && !args.pm_desk
        && !args.serve
        && args.pm_handoff.is_none()
        && args.recover.is_none()
        && args.fork.is_none()
        && args.remote.is_none()
        && args.permission_prompt_tool.is_none()
        && args.api_key.is_none()
        && !args.api_key_stdin
        && !args
            .messages
            .iter()
            .any(|message| message.trim_start().starts_with(['/', '!', ':']))
}

pub(crate) fn check_explicit_selection(args: &Args) -> Result<(), &'static str> {
    if args.account.is_some() && !supports_account(args) {
        Err(USAGE)
    } else {
        Ok(())
    }
}

pub(super) async fn prepare(
    captures: &CreateRuntimeCaptures,
    services: &AgentSessionServices,
    manager: &mut SessionManager,
    has_custom_extensions: bool,
) -> Result<Option<(BuiltSessionOptions, SessionAccountBinding)>, AgentSessionRuntimeError> {
    let parsed = &captures.parsed;
    let bindings = AccountBindingsStore::for_agent_dir(Path::new(&services.agent_dir));
    let session_id = manager.get_session_id().to_owned();
    let has_selection = if parsed.account.is_some() {
        true
    } else {
        let bindings = bindings.clone();
        let session_id = session_id.clone();
        tokio::task::spawn_blocking(move || bindings.has_scope(&session_id))
            .await
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?
            .map_err(|error| AgentSessionRuntimeError::Other(error.message))?
    };
    if !has_selection {
        return Ok(None);
    }
    if !supports_account(parsed)
        || captures.app_mode != AppMode::Print
        || has_custom_extensions
        || captures.temporary_api_key.is_some()
        || captures.temporary_credentials.is_some()
        || manager.get_session_file().is_none()
        || manager.is_read_only()
        || services.settings_manager.get_credentials_store() == CredentialsStoreMode::Ephemeral
    {
        return Err(AgentSessionRuntimeError::Other(USAGE.into()));
    }
    let continuity = services.settings_manager.get_settings().raw("continuity");
    if ContinuityOptions::from_settings(continuity.as_ref()).is_some()
        || (continuity.is_none() && ContinuityOptions::from_env().is_some())
    {
        return Err(AgentSessionRuntimeError::Other(
            "固定账号请求已暂停：当前仅支持未开启连续性的 Agent 文本会话".into(),
        ));
    }
    let model = parsed
        .model
        .as_deref()
        .and_then(|id| services.model_runtime.get_model(BOUND_ACCOUNT_PROVIDER, id))
        .ok_or_else(|| {
            AgentSessionRuntimeError::Other("请指定完整的内置 OpenRouter 模型 ID".into())
        })?;
    services
        .model_runtime
        .validate_account_model(&model)
        .map_err(|error| AgentSessionRuntimeError::Other(error.message))?;
    manager
        .acquire_existing_writer_lease()
        .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    let output = captures.output.clone();
    let binding = services
        .model_runtime
        .session_account_binding(bindings, &session_id)
        .with_observer(move |summary| output.write_line_stderr(&summary.display_line()));
    let alias = parsed.account.clone();
    let selected = binding.clone();
    tokio::task::spawn_blocking(move || match alias {
        Some(alias) => selected.select(&alias),
        None => selected.summary(),
    })
    .await
    .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?
    .map_err(|error| AgentSessionRuntimeError::Other(error.message))?;
    Ok(Some((
        BuiltSessionOptions {
            model: Some(model),
            thinking_level: parsed.thinking,
            scoped_models: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: Some(NoTools::All),
            cli_thinking_from_model: false,
            defer_model_selection: true,
            diagnostics: Vec::new(),
        },
        binding,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::args::parse_args;

    #[test]
    fn explicit_account_needs_the_supported_agent_entry() {
        let argv = "-p --app agent --provider openrouter --model openai/gpt-6-luna --no-tools --no-extensions --no-mcp --no-memory --account work"
            .split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let args = parse_args(&argv);
        assert_eq!(args.account.as_deref(), Some("work"));
        assert!(check_explicit_selection(&args).is_ok());
        for extra in ["--no-session", "--api-key-stdin", "--serve", "/agents"] {
            let mut rejected = argv.clone();
            rejected.push(extra.into());
            let rejected = parse_args(&rejected);
            assert!(
                !rejected.diagnostics.is_empty() || check_explicit_selection(&rejected).is_err()
            );
        }
    }
}
