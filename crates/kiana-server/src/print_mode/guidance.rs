//! Human-facing CLI guidance. The SDK and RPC keep the original error display
//! for compatibility, including its legacy slash commands and package paths.
use kiana_config::models::config_file::{
    format_models_error_with_location, primary_models_json_error,
};
use kiana_config::models::runtime::ModelRuntime;
use kiana_session::agent_session::AgentSessionError;

/// Work can still manage personal records locally without an inference model.
pub const NO_MODELS_HELP: &str = "No models available.\n\
    Sign in with kiana auth login --provider PROVIDER (for example, openai) or configure a local model.\n\
    Run kiana --list-models, then use --model PROVIDER/MODEL_ID with the listed names.";

/// models.json 读不了时的提示；不引导登录，先让用户修文件。
pub const MODELS_CONFIG_UNAVAILABLE_HELP: &str = "No models available. Fix models.json and retry.";

/// 模型配置损坏时，把 `models.json` 的文件/行列错误放在最前面。
pub fn models_config_error(runtime_error: Option<&str>) -> Option<String> {
    runtime_error.and_then(primary_models_json_error)
}

/// Prefer a structured overlay diagnostic when no complete configuration error exists.
pub fn models_config_error_for_runtime(runtime: &ModelRuntime) -> Option<String> {
    let error = runtime.get_error();
    if let Some(error) = models_config_error(error.as_deref()) {
        return Some(error);
    }
    let diagnostic = runtime.model_config_diagnostics().into_iter().next()?;
    if matches!(diagnostic.location.as_str(), "file" | "models.d") {
        return Some(format!("Failed to load models.json: {diagnostic}"));
    }
    // The locator uses dot-separated keys; don't claim a location for IDs that
    // cannot be represented unambiguously in that format.
    let ambiguous = [
        diagnostic.provider_id.as_deref(),
        diagnostic.model_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|id| {
        id.chars()
            .any(|ch| matches!(ch, '.' | '[' | ']' | '"' | '\\'))
    });
    if ambiguous {
        return Some(format!(
            "Invalid models.json schema:\n  - {}: {}\n\nFile: {}",
            diagnostic.location,
            diagnostic.message,
            diagnostic.file.display()
        ));
    }
    let path = diagnostic
        .location
        .replace("[\"", ".")
        .replace("\"]", "")
        .replace('[', ".")
        .replace(']', "");
    let error = format!(
        "Invalid models.json schema:\n  - {path}: {}\n\nFile: {}",
        diagnostic.message,
        diagnostic.file.display()
    );
    Some(format_models_error_with_location(&error))
}

/// `terminal_prompt_error` 的配置错误优先版本：模型没选中/没有 key 且 models.json 损坏时，
/// 先报告文件坏在哪一行，不再给登录引导。
pub fn terminal_prompt_error_for_runtime(
    error: &AgentSessionError,
    runtime_error: Option<&str>,
) -> String {
    let model_unavailable = match error {
        AgentSessionError::NoModelSelected => true,
        AgentSessionError::NoApiKey { provider } => provider == "unknown",
        _ => false,
    };
    if model_unavailable && let Some(message) = runtime_error.and_then(primary_models_json_error) {
        return format!("{message}\n\n{MODELS_CONFIG_UNAVAILABLE_HELP}");
    }
    terminal_prompt_error(error)
}

pub fn terminal_prompt_error(error: &AgentSessionError) -> String {
    match error {
        AgentSessionError::NoModelSelected => NO_MODELS_HELP.to_owned(),
        AgentSessionError::NoApiKey { provider } if provider == "unknown" => {
            format!("No API key found for the selected model.\n{NO_MODELS_HELP}")
        }
        AgentSessionError::NoApiKey { provider } => {
            format!(
                "No API key found for {provider}.\nRun kiana auth login --provider PROVIDER with the provider name, then kiana --list-models."
            )
        }
        AgentSessionError::AuthenticationFailed { provider } => {
            format!(
                "Authentication failed for {provider}. Check your connection and run kiana auth status, then kiana auth login --provider PROVIDER with the provider name."
            )
        }
        _ => error.to_string(),
    }
}

/// Called after local commands have run. Keep configuration errors ahead of
/// model selection, even when another provider remains usable.
pub(super) fn prompt_error(session: &dyn super::PrintSession, error: &AgentSessionError) -> String {
    let runtime_error = session.model_runtime_error();
    if (matches!(error, AgentSessionError::NoModelSelected)
        || matches!(error, AgentSessionError::NoApiKey {provider} if provider == "unknown"))
        && models_config_error(runtime_error.as_deref()).is_none()
        && let Some(hint) = session.model_selection_hint()
    {
        return hint;
    }
    terminal_prompt_error_for_runtime(error, runtime_error.as_deref())
}
