//! Anthropic's developer API accepts explicit API credentials or workload
//! identity federation. Consumer subscription credentials are unsupported.

use std::sync::Arc;

use async_trait::async_trait;
use indexmap::IndexMap;

use crate::api::anthropic_messages::anthropic_messages_api;
use crate::auth::types::{
    ApiKeyAuth, ApiKeyAuthInput, ApiKeyCredential, AuthError, AuthInteraction, AuthPrompt,
    AuthPromptRequest, AuthResult, ModelAuth, ProviderAuth, throw_if_aborted,
};
use crate::env_api_keys::{
    ANTHROPIC_API_KEY_ENV, ANTHROPIC_AUTH_TOKEN_ENV, ANTHROPIC_FEDERATION_RULE_ID_ENV,
    ANTHROPIC_IDENTITY_TOKEN_FILE_ENV, ANTHROPIC_ORGANIZATION_ID_ENV,
    ANTHROPIC_SERVICE_ACCOUNT_ID_ENV, ANTHROPIC_WORKSPACE_ID_ENV,
};
use crate::models::{CreateProviderOptions, Provider, create_provider};
use crate::providers::catalog_chat_models;
use crate::types::ProviderEnv;

/// `anthropicApiKeyAuth()`。
///
/// 无状态：`resolve` 的结果只取决于入参凭证与 `AuthContext`，实例经 `Arc` 共享。
/// `name` 用于状态 UI；`login` 不走 `Enter <name>` 模板，提示固定为
/// `"Enter Anthropic API key"`（当前恰好与模板同文）。
struct AnthropicApiKeyAuth;

#[async_trait]
impl ApiKeyAuth for AnthropicApiKeyAuth {
    fn name(&self) -> &str {
        "Anthropic API key"
    }

    fn has_login(&self) -> bool {
        true
    }

    async fn login(
        &self,
        interaction: &dyn AuthInteraction,
    ) -> Result<ApiKeyCredential, AuthError> {
        throw_if_aborted(interaction.signal())?;
        let key = interaction
            .prompt(AuthPromptRequest::new(AuthPrompt::Secret {
                message: "Enter Anthropic API key".into(),
                placeholder: None,
            }))
            .await?;
        throw_if_aborted(interaction.signal())?;
        Ok(ApiKeyCredential {
            key: Some(key),
            ..Default::default()
        })
    }

    async fn resolve(&self, input: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
        let ApiKeyAuthInput {
            ctx,
            credential,
            signal,
        } = input;
        throw_if_aborted(signal)?;
        // `if (credential?.key)`：空字符串在 JS 里为假，落到 auth-token / env key / federation 分支。
        // 命中时 `credential.env` 原样带出，供适配器读取 provider 级配置。
        if let Some(key) = credential
            .and_then(|credential| credential.key.clone())
            .filter(|key| !key.is_empty() && !crate::auth::login::unsupported_subscription(key))
        {
            return Ok(Some(AuthResult {
                auth: ModelAuth {
                    api_key: Some(key),
                    ..Default::default()
                },
                env: credential.and_then(|credential| credential.env.clone()),
                source: Some("stored credential".into()),
            }));
        }

        // 阶段 2：ANTHROPIC_AUTH_TOKEN 是「网关 bearer」形态，必须走 Authorization 头，
        // 不能写成 api_key（否则适配器会发 x-api-key）。显式置 api_key=None 表示不使用
        // API key 鉴权。
        let auth_token = ctx.env(ANTHROPIC_AUTH_TOKEN_ENV).await;
        throw_if_aborted(signal)?;
        if let Some(auth_token) = auth_token.filter(|value| {
            !value.is_empty() && !crate::auth::login::unsupported_subscription(value)
        }) {
            let mut headers = IndexMap::new();
            headers.insert("Authorization".into(), Some(format!("Bearer {auth_token}")));
            return Ok(Some(AuthResult {
                auth: ModelAuth {
                    api_key: None,
                    headers: Some(headers),
                    base_url: None,
                },
                env: None,
                source: Some(ANTHROPIC_AUTH_TOKEN_ENV.into()),
            }));
        }

        let key = ctx.env(ANTHROPIC_API_KEY_ENV).await;
        throw_if_aborted(signal)?;
        if let Some(key) = key.filter(|value| {
            !value.is_empty() && !crate::auth::login::unsupported_subscription(value)
        }) {
            return Ok(Some(AuthResult {
                auth: ModelAuth {
                    api_key: Some(key),
                    ..Default::default()
                },
                env: None,
                source: Some(ANTHROPIC_API_KEY_ENV.into()),
            }));
        }

        // Workload identity federation: the Anthropic SDK exchanges the identity
        // token for a short-lived access token and refreshes it itself. Last in
        // line so keys and ANTHROPIC_AUTH_TOKEN keep winning, as in the SDK. The
        // ids are provider config rather than auth, so they travel in `env`.
        // 阶段 5：federation。三个必填变量按固定顺序读取，缺一就整体放弃（返回
        // Ok(None)），不会返回部分 env；source 也不会出现。
        let mut federation = ProviderEnv::new();
        for env_var in [
            ANTHROPIC_FEDERATION_RULE_ID_ENV,
            ANTHROPIC_ORGANIZATION_ID_ENV,
            ANTHROPIC_IDENTITY_TOKEN_FILE_ENV,
        ] {
            let value = ctx.env(env_var).await;
            throw_if_aborted(signal)?;
            let Some(value) = value.filter(|value| !value.is_empty()) else {
                return Ok(None);
            };
            federation.insert(env_var.to_string(), value);
        }
        // service account / workspace 是可选补充：只有非空才写入 env，不影响 federation
        // 是否成立（测试 `passes_workspace_id_through_and_treats_service_account_as_optional`
        // 锁定了该行为）。
        for env_var in [ANTHROPIC_SERVICE_ACCOUNT_ID_ENV, ANTHROPIC_WORKSPACE_ID_ENV] {
            let value = ctx.env(env_var).await;
            throw_if_aborted(signal)?;
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                federation.insert(env_var.to_string(), value);
            }
        }
        Ok(Some(AuthResult {
            auth: ModelAuth::default(),
            env: Some(federation),
            source: Some("workload identity federation".into()),
        }))
    }
}

/// 构造 `anthropic` provider（展示名 `Anthropic`，默认端点 `https://api.anthropic.com`）。
///
/// The developer API does not register a subscription login.
pub fn anthropic_provider() -> Arc<dyn Provider> {
    create_provider(CreateProviderOptions {
        id: "anthropic".into(),
        name: Some("Anthropic".into()),
        base_url: Some("https://api.anthropic.com".into()),
        auth: ProviderAuth {
            api_key: Some(Arc::new(AnthropicApiKeyAuth)),
            oauth: None,
        },
        models: catalog_chat_models("anthropic"),
        api: Some(anthropic_messages_api().into()),
        ..Default::default()
    })
    .expect("anthropic provider declares an api implementation")
}
