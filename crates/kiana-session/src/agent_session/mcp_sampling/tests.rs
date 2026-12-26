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

#[tokio::test]
async fn sampling_projects_images_for_text_only_model() {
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
        provider: Some("mcp-sampling-text".to_owned()),
        ..Default::default()
    });
    let mut model = faux.models()[0].clone();
    model.input = vec![kiana_ai::types::ModelInputModality::Text];
    let provider = create_provider(CreateProviderOptions {
        id: model.provider.clone(),
        name: Some("MCP text sampling".to_owned()),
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
    faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let context = input.context.as_context();
        let serialized = kiana_json::stringify(&serde_json::to_value(&context.messages).unwrap());
        assert!(!serialized.contains("image_url"), "{serialized}");
        assert!(serialized.contains("当前模型看不到"), "{serialized}");
        async { faux_assistant_message("text ok", Default::default()) }
    })]);

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        sample(
            &runtime,
            model,
            Context {
                system_prompt: None,
                messages: vec![Message::User(UserMessage {
                    role: Default::default(),
                    content: UserContent::Blocks(vec![
                        kiana_ai::types::UserContentBlock::Text(kiana_ai::types::TextContent {
                            text: "看图说话".to_owned(),
                            ..Default::default()
                        }),
                        kiana_ai::types::UserContentBlock::Image(kiana_ai::types::ImageContent {
                            data: "aGVsbG8=".to_owned(),
                            mime_type: "image/png".to_owned(),
                            ..Default::default()
                        }),
                    ]),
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
        ),
    )
    .await
    .expect("sampling timeout")
    .expect("sampling succeeds");
    assert_eq!(
        kiana_ai::utils::text::content_text_assistant(&result.content, ""),
        "text ok"
    );
}
