//! Run an approved MCP model request with the session's provider and authentication.

use std::sync::Arc;

use kiana_ai::api::{azure_openai_responses, openai_completions, openai_responses};
use kiana_ai::types::{AssistantMessage, Context, Model, SimpleStreamOptions, StreamOptions};
use kiana_ai::utils::transcript::normalize_context;
use kiana_config::models::runtime::{ModelRuntime, ResolveModelOptions};
use kiana_extensions::ExtensionRunner;
use kiana_extensions::builtins::McpSamplingError;
use kiana_session_core::virtual_models::{ModelRouteReason, is_virtual_model};

use super::{AgentSession, helpers::apply_session_request_policy};

impl AgentSession {
    pub(super) fn bind_mcp_sampling(&self, runner: &ExtensionRunner) {
        let runtime = self.core.model_runtime.clone();
        runner.bind_mcp_sampling(Arc::new(move |model, context, options| {
            let runtime = runtime.clone();
            Box::pin(async move { sample(&runtime, model, context, options).await })
        }));
    }
}

async fn sample(
    runtime: &ModelRuntime,
    mut model: Model,
    context: Context,
    mut options: SimpleStreamOptions,
) -> Result<AssistantMessage, McpSamplingError> {
    use McpSamplingError::{ModelRequestFailed, TokenLimitUnavailable};

    let transcript = normalize_context(&context);
    if is_virtual_model(&model) {
        model = runtime
            .resolve_model(
                &model,
                &transcript.as_context().messages,
                ResolveModelOptions {
                    reason: ModelRouteReason::Direct,
                    thinking_level: Default::default(),
                    signal: options.base.signal.clone().map(Into::into),
                    failed: None,
                    state: None,
                },
            )
            .await
            .map_err(|_| ModelRequestFailed)?
            .model;
    }
    let approved = options
        .base
        .max_tokens
        .filter(|limit| *limit > 0)
        .ok_or(TokenLimitUnavailable)?;
    let transcript =
        kiana_ai::api::input_projection::project_transcript_for_model(&model, transcript);
    apply_session_request_policy(&model, &transcript, &mut options)
        .map_err(|_| ModelRequestFailed)?;
    // The shared request policy may raise an ordinary model limit to its configured floor.
    let max_tokens = approved.min(options.base.max_tokens.unwrap_or(approved));
    options.base.max_tokens =
        Some(max_tokens.min(model.max_tokens.filter(|n| *n > 0).unwrap_or(approved)));

    // Model defaults merge after the named output limit in some provider adapters.
    let custom_limit = (model.api == "openai-completions")
        .then(|| openai_completions::get_compat(&model).max_tokens_field);
    let keep = |key: &String, _: &mut kiana_ai::types::JsonValue| {
        custom_limit.as_deref() != Some(key.as_str())
            && !matches!(
                key.as_str(),
                "max_tokens"
                    | "max_completion_tokens"
                    | "max_output_tokens"
                    | "maxTokens"
                    | "maxOutputTokens"
            )
    };
    if let Some(params) = &mut model.sampling_params {
        params.retain(keep);
    }
    if let Some(params) = &mut model.sampling_params_by_thinking_level {
        for params in params.values_mut() {
            params.retain(keep);
        }
    }

    let prepared = runtime
        .prepare_request(&model, options.base.into())
        .await
        .map_err(|_| ModelRequestFailed)?;
    if !can_honor_token_limit(&prepared.model, &prepared.options) {
        return Err(TokenLimitUnavailable);
    }
    options.base = prepared.options;
    let stream = prepared
        .provider
        .stream_simple(&prepared.model, &transcript, options);
    stream.result().await.map_err(|_| ModelRequestFailed)
}

fn can_honor_token_limit(model: &Model, options: &StreamOptions) -> bool {
    let Some(limit) = options.max_tokens.filter(|limit| *limit > 0) else {
        return false;
    };
    match model.api.as_str() {
        "openai-codex-responses" => false,
        "azure-openai-responses" => {
            limit >= azure_openai_responses::OPENAI_RESPONSES_MIN_OUTPUT_TOKENS
        }
        "openai-responses" => {
            limit >= openai_responses::OPENAI_RESPONSES_MIN_OUTPUT_TOKENS
                && openai_responses::get_compat(model).supports_max_output_tokens
                && !openai_responses::is_chatgpt_sign_in(model, options)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests;
