//! 串联授权服务器发现、客户端注册、令牌刷新和授权跳转。
//! 处理授权码交换、凭据失效及一次性重试。

use std::sync::Arc;

use kiana_json::js_string::{is_truthy, js_string};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{McpFetch, validate_remote_target};
use crate::oauth::discovery::{
    DiscoverAuthorizationServerOptions, DiscoverOAuthServerInfoOptions,
    discover_authorization_server_metadata, discover_oauth_server_info, select_resource,
};
use crate::oauth::errors::{OAuthFailure, OAuthIssuerMismatchError};
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthDiscoveryState, OAuthServerInfo,
};

use super::authorization::{StartAuthorizationOptions, start_authorization};
pub use super::options::{OAuthFlowOptions, OAuthFlowResult};
use super::protocol_compat::{SourceScopedFetch, default_fetch, new_url, secure_endpoint};
use super::provider_contract::{CredentialKind, OAuthClientProvider};
use super::registration::{RegisterClientOptions, register_client};
use super::token::{
    ExchangeAuthorizationCodeOptions, RefreshAuthorizationOptions, TokenRequestOptions,
    exchange_authorization_code, refresh_authorization, with_scope, with_scope_value,
};

async fn load_server_info(
    provider: &dyn OAuthClientProvider,
    options: &OAuthFlowOptions,
    source: &Url,
    fetch: &Arc<dyn McpFetch>,
    metadata_url: Option<&Url>,
) -> Result<OAuthServerInfo, OAuthFailure> {
    // 配置的元数据 URL 不缓存：改 URL 立即生效。
    let cached = if metadata_url.is_some() {
        None
    } else {
        provider.discovery_state().await?
    };
    match cached.filter(|state| !state.authorization_server_url.is_empty()) {
        Some(cached) => {
            validate_remote_target(source, &secure_endpoint(&cached.authorization_server_url)?)
                .map_err(OAuthFailure::type_error)?;
            let metadata = match cached.authorization_server_metadata {
                Some(metadata) => Some(metadata),
                None => {
                    discover_authorization_server_metadata(
                        &cached.authorization_server_url,
                        &DiscoverAuthorizationServerOptions {
                            fetch: Some(fetch.clone()),
                            protocol_version: None,
                            skip_issuer_validation: options.skip_issuer_validation,
                            signal: options.signal.clone(),
                        },
                    )
                    .await?
                }
            };
            Ok(OAuthServerInfo {
                authorization_server_url: cached.authorization_server_url,
                authorization_server_metadata: metadata,
                resource_metadata: cached.resource_metadata,
            })
        }
        None => {
            discover_oauth_server_info(
                &options.server_url,
                &DiscoverOAuthServerInfoOptions {
                    resource_metadata_url: options.resource_metadata_url.clone(),
                    authorization_server_metadata_url: metadata_url.cloned(),
                    fetch: Some(fetch.clone()),
                    skip_issuer_validation: options.skip_issuer_validation,
                    signal: options.signal.clone(),
                },
            )
            .await
        }
    }
}

/// Runs discovery, client registration, and the authorization-code or refresh flow.
/// An explicit metadata URL bypasses the discovery cache.
pub async fn run_flow(
    provider: &dyn OAuthClientProvider,
    options: &OAuthFlowOptions,
) -> Result<OAuthFlowResult, OAuthFailure> {
    let authorization_code = options
        .authorization_code
        .as_deref()
        .filter(|code| !code.is_empty());
    let metadata_url = options
        .authorization_server_metadata_url
        .as_ref()
        .map(|url| secure_endpoint(url.as_str()))
        .transpose()?;
    let source = new_url(&options.server_url, "MCP server URL")?;
    let inner = options.fetch.clone().unwrap_or_else(default_fetch);
    let fetch: Arc<dyn McpFetch> = Arc::new(SourceScopedFetch {
        source: source.clone(),
        inner: inner.clone(),
    });
    let discovered =
        load_server_info(provider, options, &source, &fetch, metadata_url.as_ref()).await?;
    validate_remote_target(
        &source,
        &new_url(
            &discovered.authorization_server_url,
            "authorization server URL",
        )?,
    )
    .map_err(OAuthFailure::type_error)?;
    if let Some(metadata) = &discovered.authorization_server_metadata {
        for endpoint in [
            metadata.token_endpoint(),
            metadata.registration_endpoint(),
            metadata.authorization_endpoint(),
        ]
        .into_iter()
        .flatten()
        {
            validate_remote_target(&source, &secure_endpoint(endpoint)?)
                .map_err(OAuthFailure::type_error)?;
        }
    }
    if metadata_url.is_none() {
        provider
            .save_discovery_state(&OAuthDiscoveryState {
                authorization_server_url: discovered.authorization_server_url.clone(),
                authorization_server_metadata: discovered.authorization_server_metadata.clone(),
                resource_metadata: discovered.resource_metadata.clone(),
                resource_metadata_url: options
                    .resource_metadata_url
                    .as_ref()
                    .map(|url| url.as_str().to_owned()),
            })
            .await?;
    }
    let metadata = discovered.authorization_server_metadata.as_ref();
    // Explicit metadata may put the issuer and its endpoints on different hosts.
    let endpoint_base = |key: &str| {
        metadata
            .and_then(|m| m.get(key))
            .and_then(Value::as_str)
            .unwrap_or(&discovered.authorization_server_url)
    };
    let resource = select_resource(&options.server_url, discovered.resource_metadata.as_ref())?;
    // `||` 而不是 `??`：空串（例如 `scopes_supported: []` 拼出的 `""`）继续下落。
    let scope = options
        .scope
        .clone()
        .filter(|scope| !scope.is_empty())
        .or_else(|| {
            discovered
                .resource_metadata
                .as_ref()
                .and_then(|metadata| metadata.scopes_supported())
                .map(|scopes| scopes.join(" "))
                .filter(|scope| !scope.is_empty())
        })
        .or_else(|| {
            // `||` 同样只看真值；非字符串的真值经 `String()` 进入后续的 `set`/JSON 序列化。
            let scope = provider.client_metadata().get("scope");
            if is_truthy(scope) {
                Some(js_string(scope))
            } else {
                None
            }
        });
    let stored = provider.client_information().await?;
    let client_document = if stored.is_some() {
        None
    } else {
        provider.client_metadata_document(metadata)?
    };
    if let Some(document) = &client_document {
        let url = new_url(&document.url, "client metadata document URL")?;
        if url.scheme() != "https" || url.path() == "/" {
            return Err(OAuthFailure::error("Invalid OAuth client metadata URL"));
        }
    }
    let mut client = match stored {
        Some(stored) => Some(stored),
        None => client_document.as_ref().map(|document| {
            let mut fields = Map::new();
            fields.insert("client_id".to_owned(), Value::String(document.url.clone()));
            OAuthClientInformationMixed::from_fields(fields)
        }),
    };
    if client.is_none() {
        if authorization_code.is_some() {
            return Err(OAuthFailure::error(
                "OAuth client information is missing during code exchange",
            ));
        }
        if !provider.has_save_client_information() {
            return Err(OAuthFailure::error(
                "The OAuth provider cannot save client credentials. Kiana must retain the registered client to complete sign-in. Configure an existing client_id or use a provider that can save registered client information.",
            ));
        }
        let registered = register_client(
            endpoint_base("registration_endpoint"),
            RegisterClientOptions {
                metadata: discovered.authorization_server_metadata.clone(),
                client_metadata: provider.client_metadata().clone(),
                scope: scope.clone(),
                fetch: Some(fetch.clone()),
                signal: options.signal.clone(),
            },
        )
        .await?;
        provider.save_client_information(&registered).await?;
        client = Some(registered);
    }
    let client = client.expect("client is set by registration or provided by the store");
    let redirect_url = client_document
        .as_ref()
        .map(|document| document.redirect_url.clone())
        .unwrap_or_else(|| provider.redirect_url().to_owned());
    let token_options = TokenRequestOptions {
        metadata: discovered.authorization_server_metadata.clone(),
        client_information: client.clone(),
        resource: resource.clone(),
        add_client_authentication: provider.add_client_authentication(),
        fetch: Some(fetch),
        signal: options.signal.clone(),
    };
    if let Some(code) = authorization_code {
        let iss = options.iss.as_deref();
        let mut expected = metadata.and_then(AuthorizationServerMetadata::issuer);
        // `metadata?.authorization_response_iss_parameter_supported` 是**真值**判定：
        // 字符串 `"false"`、数字 `1` 也算“支持”（TS 没有 typeof 检查）。
        let iss_supported =
            is_truthy(metadata.and_then(|metadata| {
                metadata.get("authorization_response_iss_parameter_supported")
            }));
        let compatible = options.accept_unadvertised_iss && !iss_supported && iss.is_some();
        if compatible && expected.is_none() {
            expected = Some(&discovered.authorization_server_url);
        }
        let equal = if compatible {
            iss.map(trim_issuer_slash) == expected.map(trim_issuer_slash)
        } else {
            iss == expected
        };
        if (iss.is_some() || iss_supported) && !equal {
            return Err(OAuthFailure::from(OAuthIssuerMismatchError::new(
                expected.map(str::to_owned),
                iss.map(str::to_owned),
            )));
        }
        let code_verifier = provider.code_verifier().await?;
        let tokens = exchange_authorization_code(
            endpoint_base("token_endpoint"),
            ExchangeAuthorizationCodeOptions {
                token: token_options,
                code: code.to_owned(),
                code_verifier,
                redirect_url,
            },
        )
        .await?;
        // 响应没有 `scope` 时视为授予了请求的 scope（RFC 6749 §5.1）。
        provider
            .save_tokens(&with_scope(tokens, scope.as_deref()))
            .await?;
        return Ok(OAuthFlowResult::Authorized);
    }
    let existing = if options.skip_refresh {
        None
    } else {
        provider.tokens().await?
    };
    if let Some(existing) = existing
        && is_truthy(existing.get("refresh_token"))
    {
        // `URLSearchParams({refresh_token: options.refreshToken})` 的 `String()` 语义。
        let refresh_token = js_string(existing.get("refresh_token"));
        let refreshed = async {
            let tokens = refresh_authorization(
                endpoint_base("token_endpoint"),
                RefreshAuthorizationOptions {
                    token: token_options,
                    refresh_token,
                },
            )
            .await?;
            // 没有 `scope` 的刷新保持原授权的 scope（RFC 6749 §6）。
            provider
                .save_tokens(&with_scope_value(tokens, existing.get("scope")))
                .await
        }
        .await;
        match refreshed {
            Ok(()) => return Ok(OAuthFlowResult::Authorized),
            Err(error) => {
                let aborted = options
                    .signal
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled);
                if aborted
                    || error.as_insecure_endpoint().is_some()
                    || error
                        .as_oauth()
                        .is_some_and(|oauth| oauth.code != "server_error")
                {
                    return Err(error);
                }
                // 其余错误（`server_error`、保存失败与网络失败）回落到新的授权流程。
            }
        }
    }
    let state = provider.state().await?;
    let authorization = start_authorization(
        endpoint_base("authorization_endpoint"),
        StartAuthorizationOptions {
            metadata: discovered.authorization_server_metadata.clone(),
            client_information: client,
            redirect_url,
            scope,
            state,
            resource,
        },
    )
    .await?;
    inner
        .validate_target(&source, &authorization.authorization_url)
        .await?;
    provider
        .save_code_verifier(&authorization.code_verifier)
        .await?;
    provider
        .redirect_to_authorization(&authorization.authorization_url)
        .await?;
    Ok(OAuthFlowResult::Redirect)
}

fn trim_issuer_slash(issuer: &str) -> &str {
    issuer.strip_suffix('/').unwrap_or(issuer)
}

/// `authorizeMcp(provider, options)`：运行 [`run_flow`]，错误时最多重试一次。
///
/// `OAuthError` 且 code 是 `invalid_client`/`unauthorized_client` →
/// `invalidateCredentials("all")` 后重跑；`invalid_grant` → `invalidateCredentials("tokens")`
/// 后重跑；其他错误原样传播（第二次失败传播第二个错误）。
///
/// `invalidateCredentials` 自身失败时直接返回该错误（`?` 在重跑之前），不会再跑第二次。
///
/// TS: `oauth/flow.ts#authorizeMcp`。
pub async fn authorize_mcp(
    provider: &dyn OAuthClientProvider,
    options: &OAuthFlowOptions,
) -> Result<OAuthFlowResult, OAuthFailure> {
    match run_flow(provider, options).await {
        Ok(result) => Ok(result),
        Err(error) => {
            let invalidation = match error.as_oauth() {
                Some(oauth)
                    if oauth.code == "invalid_client" || oauth.code == "unauthorized_client" =>
                {
                    Some(CredentialKind::All)
                }
                Some(oauth) if oauth.code == "invalid_grant" => Some(CredentialKind::Tokens),
                _ => None,
            };
            match invalidation {
                Some(kind) => {
                    provider.invalidate_credentials(kind).await?;
                    run_flow(provider, options).await
                }
                None => Err(error),
            }
        }
    }
}
