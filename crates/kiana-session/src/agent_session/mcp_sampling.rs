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
mod tests {
    use kiana_ai::auth::types::{
        ApiKeyAuth, ApiKeyAuthInput, AuthError, AuthResult, ModelAuth, ProviderAuth,
    };
    use kiana_ai::models::provider::{CreateProviderOptions, ProviderApiImpl, create_provider};
    use kiana_ai::providers::faux::{
        FauxResponseStep, RegisterFauxProviderOptions, create_faux_core, faux_assistant_message,
    };
    use kiana_ai::types::{AnyModel, Message, UserContent, UserMessage};
    use kiana_config::auth::storage::AuthStorage;
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

    use super::*;

    struct ConfiguredKey;

    #[async_trait::async_trait]
    impl ApiKeyAuth for ConfiguredKey {
        fn name(&self) -> &str {
            "fake sampling auth"
        }

        async fn resolve(&self, _: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
            Ok(Some(AuthResult::new(ModelAuth {
                api_key: Some("configured-test-key".to_owned()),
                ..Default::default()
            })))
        }
    }

    #[tokio::test]
    async fn sampling_provider_receives_session_auth_and_the_approved_token_ceiling() {
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let faux = create_faux_core(RegisterFauxProviderOptions {
            api: Some("openai-completions".to_owned()),
            provider: Some("mcp-sampling-test".to_owned()),
            ..Default::default()
        });
        let mut model = faux.models()[0].clone();
        model.compat =
            Some(kiana_json::parse_native(r#"{"maxTokensField":"deployed_limit"}"#).unwrap());
        model.sampling_params = Some(indexmap::indexmap! {
            "deployed_limit".to_owned() => 999u64.into(),
            "maxOutputTokens".to_owned() => 999u64.into(),
            "top_p".to_owned() => 1u64.into(),
        });
        let provider = create_provider(CreateProviderOptions {
            id: model.provider.clone(),
            name: Some("MCP sample provider".to_owned()),
            base_url: Some(model.base_url.clone()),
            headers: None,
            auth: ProviderAuth {
                api_key: Some(Arc::new(ConfiguredKey)),
                oauth: None,
            },
            models: vec![AnyModel::Chat(model.clone())],
            fetch_models: None,
            filter_models: None,
            filter_all_models: None,
            api: Some(ProviderApiImpl::Single(Arc::new(faux.clone()))),
            images: None,
            classifiers: None,
        })
        .unwrap();
        runtime.register_native_provider(provider).unwrap();
        let expected_model = model.id.clone();
        faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            assert_eq!(input.model.id, expected_model);
            let options = input.options.unwrap();
            assert_eq!(options.api_key.as_deref(), Some("configured-test-key"));
            assert_eq!(options.max_tokens, Some(32));
            let params = input.model.sampling_params.unwrap();
            assert_eq!(params.len(), 1);
            assert_eq!(params["top_p"], 1);
            let context = input.context.as_context();
            assert!(matches!(
                context.messages.as_slice(),
                [Message::System(_), Message::User(message)]
                    if message.content == UserContent::Text("Only MCP input".to_owned())
            ));
            async { faux_assistant_message("approved result", Default::default()) }
        })]);
        let request = sample(
            &runtime,
            model,
            Context {
                system_prompt: Some("MCP system prompt".to_owned()),
                messages: vec![Message::User(UserMessage {
                    role: Default::default(),
                    content: UserContent::Text("Only MCP input".to_owned()),
                    timestamp: 0,
                })],
                tools: None,
            },
            SimpleStreamOptions {
                base: StreamOptions {
                    max_tokens: Some(32),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            kiana_ai::utils::text::content_text_assistant(&result.content, ""),
            "approved result"
        );
    }

    #[test]
    fn endpoint_must_honor_sampling_token_limit() {
        let mut model = Model {
            api: "openai-responses".to_owned(),
            ..Default::default()
        };
        let mut options = StreamOptions {
            max_tokens: Some(15),
            ..Default::default()
        };
        assert!(!can_honor_token_limit(&model, &options));
        options.max_tokens = Some(16);
        assert!(can_honor_token_limit(&model, &options));
        model.provider = "openai".to_owned();
        model.base_url = "https://api.openai.com/v1".to_owned();
        options.api_key = Some("fake-oauth-key".to_owned());
        assert!(!can_honor_token_limit(&model, &options));
        model.api = "openai-codex-responses".to_owned();
        assert!(!can_honor_token_limit(&model, &options));
    }
}
