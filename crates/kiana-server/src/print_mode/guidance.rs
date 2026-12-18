//! Human-facing CLI guidance. The SDK and RPC keep the original error display
//! for compatibility, including its legacy slash commands and package paths.
use kiana_session::agent_session::AgentSessionError;

/// Work can still manage personal records locally without an inference model.
pub const NO_MODELS_HELP: &str = "No models available.\n\
    Sign in with kiana auth login --provider PROVIDER (for example, openai) or configure a local model.\n\
    Run kiana --list-models, then use --model PROVIDER/MODEL_ID with the listed names.";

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
