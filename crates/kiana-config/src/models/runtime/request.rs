//! Request preparation and explicit account authentication.
use super::*;
use crate::auth::account_bindings::{BOUND_ACCOUNT_PROVIDER, BoundAccountRequest};
use kiana_ai::auth::context::default_provider_auth_context;
use kiana_ai::auth::resolve::resolve_provider_auth;
use kiana_ai::auth::types::ProviderAuth;
use kiana_ai::providers::openrouter::OPENROUTER_BASE_URL;

impl ModelRuntime {
    /// `prepareRequest` 的核心：所有选项形态共用。
    pub(super) async fn prepare_request_core(
        &self,
        model: &Model,
        base: StreamOptions,
        transforms: &kiana_ai::models::ModelsRequestTransforms,
        signal_reason: Option<&AbortReason>,
        account: Option<BoundAccountRequest>,
    ) -> Result<PreparedRequest, AiError> {
        let overrides = ModelRuntimeAuthOverrides {
            api_key: base.api_key.clone(),
            env: base.env.clone(),
            min_oauth_validity_ms: None,
            signal: base.signal.clone().map(AbortScope::from),
        };
        let (provider, resolution) = self
            .request_auth(model, &base, overrides, account.as_ref(), signal_reason)
            .await?;
        // auth 解析出的 baseUrl 只替换本次请求模型的 base_url，不回写目录。
        let request_model = match &resolution.auth.base_url {
            Some(base_url) if !base_url.is_empty() => Model {
                base_url: base_url.clone(),
                ..model.clone()
            },
            _ => model.clone(),
        };
        let target = ClientIdentityTarget::new(&request_model.provider, &request_model.base_url);
        let session_id = base.session_id.as_deref();
        // 合并次序（后者覆盖同名头）：session 头 → auth 头 → 请求选项头。
        let mut headers = merge_headers(
            merge_headers(
                get_open_code_session_headers(&target, session_id),
                resolution.auth.headers.clone(),
            ),
            base.headers.clone(),
        );
        // transform 只在本地应用一次；结果放进 options，不会交给 provider 再调用。
        if let Some(transform) = &transforms.transform_headers {
            headers = Some(transform(headers.unwrap_or_default()).await);
        }
        if account.is_some() {
            validate_account_auth(&resolution, headers.as_ref())?;
        }
        // env 同样是“请求级覆盖 auth 级”；两边都没有时保持 None。
        let env = if resolution.env.is_some() || base.env.is_some() {
            let mut merged = resolution.env.clone().unwrap_or_default();
            if let Some(request_env) = base.env.clone() {
                for (key, value) in request_env {
                    merged.insert(key, value);
                }
            }
            Some(merged)
        } else {
            None
        };
        // 调用方显式给的 apiKey 优先于 auth 解析结果。
        let api_key = base
            .api_key
            .clone()
            .or_else(|| resolution.auth.api_key.clone());
        let mut options = base;
        options.api_key = api_key;
        options.headers = headers;
        options.env = env;
        // Google 适配器把任何显式 fetch 都视为自定义并拒绝，默认构造器已读取同一超时配置。
        if options.fetch.is_none()
            && !matches!(
                request_model.api.as_str(),
                "google-generative-ai" | "google-vertex"
            )
        {
            options.fetch = Some(runtime_http_client(
                request_model.api == "azure-openai-responses",
            )?);
        }
        if let Some(account) = account {
            account.report();
        }
        Ok(PreparedRequest {
            provider,
            model: request_model,
            options,
        })
    }

    /// `prepareRequest` 的 `SimpleStreamOptions` 形态。
    ///
    /// 复用 `prepare_request_core` 处理内层 `StreamOptions`，再把 `SimpleStreamOptions`
    /// 独有的 `tool_choice`/`reasoning`/`deferred`/`thinking_budgets` 原样拼回。
    pub(super) async fn prepare_simple_request(
        &self,
        model: &Model,
        options: ModelsSimpleStreamOptions,
    ) -> Result<(Arc<dyn Provider>, Model, SimpleStreamOptions), AiError> {
        self.prepare_simple_request_core(model, options, None).await
    }

    async fn prepare_simple_request_core(
        &self,
        model: &Model,
        options: ModelsSimpleStreamOptions,
        account: Option<BoundAccountRequest>,
    ) -> Result<(Arc<dyn Provider>, Model, SimpleStreamOptions), AiError> {
        let ModelsSimpleStreamOptions {
            base,
            transforms,
            signal_reason,
        } = options;
        let SimpleStreamOptions {
            base: stream_options,
            tool_choice,
            reasoning,
            deferred,
            thinking_budgets,
        } = base;
        let prepared = self
            .prepare_request_core(
                model,
                stream_options,
                &transforms,
                signal_reason.as_ref(),
                account,
            )
            .await?;
        Ok((
            prepared.provider,
            prepared.model,
            SimpleStreamOptions {
                base: prepared.options,
                tool_choice,
                reasoning,
                deferred,
                thinking_budgets,
            },
        ))
    }

    async fn request_auth(
        &self,
        model: &Model,
        base: &StreamOptions,
        overrides: ModelRuntimeAuthOverrides,
        account: Option<&BoundAccountRequest>,
        signal_reason: Option<&AbortReason>,
    ) -> Result<(Arc<dyn Provider>, AuthResult), AiError> {
        let (provider, resolution) = if let Some(account) = account {
            let provider = self.account_provider(model)?;
            if overrides.api_key.is_some()
                || overrides.env.is_some()
                || base.fetch.is_some()
                || base.upstream_gateway.is_some()
            {
                return Err(models_error_ai(
                    TsModelsErrorCode::Auth,
                    "请求已暂停：固定账号不能与请求凭据覆盖或自定义传输并用",
                ));
            }
            let auth = ProviderAuth {
                api_key: provider.auth().api_key.clone(),
                oauth: None,
            };
            let result = resolve_provider_auth(
                provider.id(),
                &auth,
                account.credentials(),
                default_provider_auth_context(),
                overrides,
            )
            .await;
            (provider, result)
        } else {
            let provider = self.get_provider(&model.provider).ok_or_else(|| {
                models_error_ai(
                    TsModelsErrorCode::Provider,
                    &format!("Unknown provider: {}", model.provider),
                )
            })?;
            let result = self.get_auth_for_model(model, overrides).await;
            (provider, result)
        };
        let resolution = resolution
            .map_err(|error| normalize_request_abort_error(error, signal_reason))?
            .ok_or_else(|| {
                let message = if account.is_some() {
                    "请求已暂停：固定账号的已保存凭据无法使用".to_owned()
                } else {
                    format!("Provider is not configured: {}", model.provider)
                };
                models_error_ai(TsModelsErrorCode::Auth, &message)
            })?;
        Ok((provider, resolution))
    }

    /// Open the per-session account selector against the configured persistent store.
    pub fn session_account_binding(
        &self,
        bindings: crate::auth::account_bindings::AccountBindingsStore,
        session_id: &str,
    ) -> crate::auth::account_bindings::SessionAccountBinding {
        crate::auth::account_bindings::SessionAccountBinding::new(
            bindings,
            session_id,
            self.inner.credentials.persistent_store(),
        )
    }

    /// Validate an explicit account target before reading credentials.
    pub fn validate_account_model(&self, model: &Model) -> Result<(), AiError> {
        self.account_provider(model).map(|_| ())
    }

    fn account_provider(&self, model: &Model) -> Result<Arc<dyn Provider>, AiError> {
        let id = BOUND_ACCOUNT_PROVIDER;
        let supported = model.provider == id
            && model.base_url.trim_end_matches('/') == OPENROUTER_BASE_URL
            && model.api == "openai-completions"
            && model
                .headers
                .as_ref()
                .is_none_or(|headers| headers.is_empty())
            && lock(&self.inner.config).get_provider(id).is_none()
            && !lock(&self.inner.native_extension_providers).contains_key(id)
            && !lock(&self.inner.extension_providers).contains_key(id);
        let builtin = supported
            .then(|| self.inner.default_builtins.get(id))
            .flatten();
        builtin.cloned().ok_or_else(|| {
            models_error_ai(
                TsModelsErrorCode::Auth,
                "请求已暂停：固定账号仅支持未覆盖的内置 OpenRouter Chat Completions 模型",
            )
        })
    }

    /// Stream one request with a frozen account store and the existing request preparation path.
    pub fn stream_simple_for_account(
        &self,
        model: &Model,
        context: &Context,
        options: ModelsSimpleStreamOptions,
        account: BoundAccountRequest,
    ) -> AssistantMessageEventStream {
        let transcript = normalize_context(context);
        let runtime = self.clone();
        let model_for_setup = model.clone();
        let setup: LazySetup = Box::pin(async move {
            if transcript
                .as_context()
                .tools
                .as_ref()
                .is_some_and(|tools| !tools.is_empty())
            {
                return Err(models_error_ai(
                    TsModelsErrorCode::Auth,
                    "固定账号请求已暂停：当前不支持工具调用",
                ));
            }
            let (provider, request_model, request_options) = runtime
                .prepare_simple_request_core(&model_for_setup, options, Some(account))
                .await?;
            let transcript = discovery::model_transcript(&request_model, &transcript);
            Ok(provider.stream_simple(&request_model, &transcript, request_options))
        });
        lazy_stream(model, setup, None)
    }
}

fn validate_account_auth(
    resolution: &AuthResult,
    headers: Option<&ProviderHeaders>,
) -> Result<(), AiError> {
    if headers.is_some_and(|headers| {
        headers.keys().any(|name| {
            ["authorization", "cf-aig-authorization", "x-api-key"]
                .iter()
                .any(|header| name.eq_ignore_ascii_case(header))
        })
    }) {
        return Err(models_error_ai(
            TsModelsErrorCode::Auth,
            "请求已暂停：固定账号不能与自定义鉴权请求头并用",
        ));
    }
    if resolution.source.as_deref() != Some("stored credential")
        || resolution
            .auth
            .api_key
            .as_deref()
            .is_none_or(|key| key.trim().is_empty())
        || resolution.env.as_ref().is_some_and(|env| !env.is_empty())
        || resolution.auth.base_url.is_some()
    {
        return Err(models_error_ai(
            TsModelsErrorCode::Auth,
            "请求已暂停：无法确认固定账号的已保存凭据",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::account_bindings::AccountBindingsStore;
    use kiana_ai::auth::credential_store::InMemoryCredentialStore;

    #[tokio::test]
    async fn bound_request_prepares_the_saved_key_and_rejects_auth_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let bindings = AccountBindingsStore::for_agent_dir(dir.path());
        let credentials: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
        bindings
            .save_openrouter_key(Arc::clone(&credentials), "work", "fixture-work".into())
            .await
            .unwrap();
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            refresh_on_create: Some(false),
            ..CreateModelRuntimeOptions::with_credentials(credentials)
        })
        .await
        .unwrap();
        let binding = runtime.session_account_binding(bindings, "agent-a");
        binding.select("work").unwrap();
        let model = runtime
            .get_models(Some(BOUND_ACCOUNT_PROVIDER))
            .into_iter()
            .find(|model| model.api == "openai-completions" && model.headers.is_none())
            .expect("built-in OpenRouter chat model");
        let (_, _, prepared) = runtime
            .prepare_simple_request_core(
                &model,
                ModelsSimpleStreamOptions::default(),
                Some(binding.pin_request().unwrap()),
            )
            .await
            .expect("prepare without making a model request");
        assert_eq!(prepared.base.api_key.as_deref(), Some("fixture-work"));
        let mut options = ModelsSimpleStreamOptions::default();
        options.base.base.api_key = Some("fixture-other".into());
        assert!(
            runtime
                .prepare_simple_request_core(&model, options, Some(binding.pin_request().unwrap()))
                .await
                .is_err()
        );
        let custom = Model {
            base_url: "https://example.invalid/v1".into(),
            ..model
        };
        assert!(
            runtime
                .prepare_simple_request_core(
                    &custom,
                    ModelsSimpleStreamOptions::default(),
                    Some(binding.pin_request().unwrap())
                )
                .await
                .is_err()
        );
    }
}
