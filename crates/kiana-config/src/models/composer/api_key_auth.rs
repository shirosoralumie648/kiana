//! 组合提供商的 API 密钥检查和登录能力，保留从基础提供商继承的凭据检查。

use super::{
    ApiKeyAuth, ApiKeyAuthInput, ApiKeyCredential, Arc, AuthCheck, AuthError, AuthInteraction,
    AuthPrompt, AuthPromptRequest, AuthResult, AuthType, CommandExecutionPolicy, IndexMap,
    JsonHeaders, ModelAuth, ModelsJsonProvider, Provider, ProviderConfigInput, config_context_env,
    configured_api_key, configured_auth_header, configured_headers, get_config_value_env_var_names,
    is_command_config_value, no_gateway_auth, resolve_config_value_or_error_async,
    resolve_headers_or_error_async, with_configured_auth,
};
use async_trait::async_trait;
struct ComposedApiKeyAuth {
    name: String,
    inherited: Option<Arc<dyn ApiKeyAuth>>,
    raw_key: Option<String>,
    raw_headers: Option<JsonHeaders>,
    command_policy: CommandExecutionPolicy,
    auth_header: bool,
    unauthenticated: bool,
    provider_id: String,
}

fn configured_check() -> AuthCheck {
    AuthCheck {
        source: Some("configured API key".to_string()),
        r#type: AuthType::ApiKey,
    }
}

fn inherited_check(resolved: Option<AuthResult>) -> Option<AuthCheck> {
    resolved.map(|result| AuthCheck {
        source: result.source,
        r#type: AuthType::ApiKey,
    })
}

#[async_trait]
impl ApiKeyAuth for ComposedApiKeyAuth {
    fn name(&self) -> &str {
        &self.name
    }

    fn has_login(&self) -> bool {
        // 组合 auth 总是有 login：继承的或默认的 "Enter API key" 提示。
        !self.unauthenticated
    }

    async fn login(
        &self,
        interaction: &dyn AuthInteraction,
    ) -> Result<ApiKeyCredential, AuthError> {
        match &self.inherited {
            Some(inherited) if inherited.has_login() => inherited.login(interaction).await,
            _ => {
                let key = interaction
                    .prompt(AuthPromptRequest::new(AuthPrompt::Secret {
                        message: "Enter API key".to_string(),
                        placeholder: None,
                    }))
                    .await?;
                Ok(ApiKeyCredential {
                    key: Some(key),
                    env: None,
                    extra: IndexMap::new(),
                })
            }
        }
    }

    fn has_check(&self) -> bool {
        true
    }

    async fn check(&self, input: ApiKeyAuthInput<'_>) -> Result<Option<AuthCheck>, AuthError> {
        if self.unauthenticated {
            return Ok(Some(AuthCheck {
                source: Some("no authentication".to_owned()),
                r#type: AuthType::ApiKey,
            }));
        }
        if let Some(credential) = input.credential {
            if let Some(inherited) = &self.inherited
                && inherited.has_check()
            {
                return inherited.check(input).await;
            }
            if credential.key.as_deref().is_some_and(|key| !key.is_empty()) {
                return Ok(Some(AuthCheck {
                    source: Some("stored credential".to_string()),
                    r#type: AuthType::ApiKey,
                }));
            }
            let resolved = match &self.inherited {
                Some(inherited) => inherited.resolve(input).await?,
                None => None,
            };
            return Ok(inherited_check(resolved));
        }
        if let Some(raw_key) = &self.raw_key {
            if is_command_config_value(raw_key) {
                return Ok(self.command_policy.allows_commands().then(configured_check));
            }
            for name in get_config_value_env_var_names(raw_key) {
                if input.ctx.env(&name).await.is_none() {
                    return Ok(None);
                }
            }
            return Ok(Some(configured_check()));
        }
        // 档 3：没有凭证也没有配置 key，退回继承 auth。
        if let Some(inherited) = &self.inherited
            && inherited.has_check()
        {
            return inherited.check(input).await;
        }
        let resolved = match &self.inherited {
            Some(inherited) => inherited.resolve(input).await?,
            None => None,
        };
        Ok(inherited_check(resolved))
    }

    async fn resolve(&self, input: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
        let cancellation = input.signal.token();
        let mut result: Option<AuthResult> = if self.unauthenticated {
            Some(unauthenticated_gateway())
        } else if let Some(credential) = input.credential {
            match &self.inherited {
                Some(inherited) => inherited.resolve(input).await?,
                None => credential
                    .key
                    .as_deref()
                    .filter(|key| !key.is_empty())
                    .map(|key| AuthResult {
                        auth: ModelAuth {
                            api_key: Some(key.to_string()),
                            ..ModelAuth::default()
                        },
                        env: credential.env.clone(),
                        source: Some("stored credential".to_string()),
                    }),
            }
        } else if let Some(raw_key) = &self.raw_key {
            let env = config_context_env(std::slice::from_ref(raw_key), input.ctx, None).await;
            let key = resolve_config_value_or_error_async(
                raw_key,
                &format!("API key for provider \"{}\"", self.provider_id),
                env.as_ref(),
                self.command_policy,
                Some(&cancellation),
            )
            .await
            .map_err(|error| AuthError::new(error.to_string()))?;
            match &self.inherited {
                Some(inherited) => {
                    let credential = ApiKeyCredential {
                        key: Some(key),
                        env: None,
                        extra: IndexMap::new(),
                    };
                    inherited
                        .resolve(ApiKeyAuthInput {
                            ctx: input.ctx,
                            credential: Some(&credential),
                            signal: input.signal,
                        })
                        .await?
                }
                None => Some(AuthResult {
                    auth: ModelAuth {
                        api_key: Some(key),
                        ..ModelAuth::default()
                    },
                    env: None,
                    source: Some("configured API key".to_string()),
                }),
            }
        } else {
            match &self.inherited {
                Some(inherited) => inherited.resolve(input).await?,
                None => None,
            }
        };
        let Some(found) = result.take() else {
            return Ok(None);
        };
        let mut explicit_env = input
            .credential
            .and_then(|credential| credential.env.clone())
            .unwrap_or_default();
        if let Some(result_env) = &found.env {
            for (name, value) in result_env {
                explicit_env.insert(name.clone(), value.clone());
            }
        }
        let header_values: Vec<String> = self
            .raw_headers
            .as_ref()
            .map(|headers| headers.values().cloned().collect())
            .unwrap_or_default();
        let header_env = config_context_env(&header_values, input.ctx, Some(&explicit_env)).await;
        let headers = resolve_headers_or_error_async(
            self.raw_headers.as_ref(),
            &format!("provider \"{}\"", self.provider_id),
            header_env.as_ref(),
            self.command_policy,
            Some(&cancellation),
        )
        .await
        .map_err(|error| AuthError::new(error.to_string()))?;
        let auth = with_configured_auth(found.auth, headers, self.auth_header)
            .map_err(|error| AuthError::new(error.message))?;
        Ok(Some(AuthResult { auth, ..found }))
    }
}

/// Compose stored credentials, configured keys, and inherited authentication.
pub(super) fn compose_api_key_auth(
    provider_id: &str,
    base: Option<&Arc<dyn Provider>>,
    config: Option<&ModelsJsonProvider>,
    extension: Option<&ProviderConfigInput>,
    command_policy: CommandExecutionPolicy,
) -> Option<Arc<dyn ApiKeyAuth>> {
    // `oauth_present` 同时看扩展 OAuth 与 base 自带 OAuth：只有「既无继承 apiKey、又无配置
    // apiKey、却有 OAuth」时才不伪造 apiKey 登录方式。其余情况一律返回组合 auth。
    let inherited = base.and_then(|base| base.auth().api_key.clone());
    let raw_key = configured_api_key(config, extension);
    let oauth_present = extension
        .and_then(|extension| extension.oauth.as_ref())
        .is_some()
        || base.is_some_and(|base| base.auth().oauth.is_some());
    // OAuth-only providers get no fabricated API-key login method.
    let unauthenticated = no_gateway_auth(config, extension);
    if !unauthenticated && inherited.is_none() && raw_key.is_none() && oauth_present {
        return None;
    }
    let raw_headers = configured_headers(config, extension);
    let auth_header = !unauthenticated && configured_auth_header(config, extension);
    Some(Arc::new(ComposedApiKeyAuth {
        name: inherited
            .as_ref()
            .map(|inherited| inherited.name().to_string())
            .unwrap_or_else(|| "API key".to_string()),
        inherited,
        raw_key,
        raw_headers,
        command_policy,
        auth_header,
        unauthenticated,
        provider_id: provider_id.to_string(),
    }))
}

fn unauthenticated_gateway() -> AuthResult {
    // Existing provider adapters require a nonempty key before merging request headers.
    // Remove all their default credential headers in the final request.
    let headers = ["authorization", "x-api-key", "x-goog-api-key"]
        .into_iter()
        .map(|header| (header.to_owned(), None))
        .collect();
    AuthResult {
        auth: ModelAuth {
            api_key: Some("kiana-no-auth".to_owned()),
            headers: Some(headers),
            ..ModelAuth::default()
        },
        source: Some("no authentication".to_owned()),
        ..AuthResult::default()
    }
}
