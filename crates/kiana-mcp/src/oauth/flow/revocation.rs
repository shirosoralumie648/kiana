//! RFC 7009 OAuth 2.0 token revocation and best-effort server logout helpers.

use std::sync::Arc;

use http::Method;
use kiana_json::js_string::{is_truthy, js_string};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{
    FetchBody, FetchInit, JsHeaders, MAX_HTTP_ERROR_BODY_BYTES, McpFetch, validate_remote_target,
};
use crate::jsonrpc::is_object;
use crate::oauth::discovery::{
    DiscoverAuthorizationServerOptions, DiscoverOAuthServerInfoOptions,
    discover_authorization_server_metadata, discover_oauth_server_info,
};
use crate::oauth::errors::{OAuthError, OAuthFailure};
use crate::oauth::types::AuthorizationServerMetadata;

use super::client_auth::{apply_client_authentication, select_client_auth_method_js};
use super::protocol_compat::{
    SourceScopedFetch, default_fetch, js_nullish, new_url, secure_endpoint,
};
use super::provider_contract::{CredentialKind, OAuthClientProvider};
use super::token::TokenRequestOptions;

/// RFC 7009 §2.1 `token_type_hint` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenTypeHint {
    /// `"refresh_token"`.
    RefreshToken,
    /// `"access_token"`.
    AccessToken,
}

impl TokenTypeHint {
    /// Wire value for `token_type_hint`.
    pub fn as_str(self) -> &'static str {
        match self {
            TokenTypeHint::RefreshToken => "refresh_token",
            TokenTypeHint::AccessToken => "access_token",
        }
    }
}

/// Options for [`revoke_token`] (RFC 7009).
#[derive(Clone, Default)]
pub struct RevokeTokenOptions {
    /// Shared metadata, client credentials, custom auth hook, fetch stack, and cancellation signal.
    pub token: TokenRequestOptions,
    /// The refresh or access token to revoke.
    pub token_value: String,
    /// Optional hint (`refresh_token` or `access_token`).
    pub token_type_hint: Option<TokenTypeHint>,
    /// Explicit revocation endpoint URL overriding `metadata.revocation_endpoint`.
    pub revocation_endpoint: Option<String>,
}

impl std::fmt::Debug for RevokeTokenOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RevokeTokenOptions")
            .field("token", &self.token)
            .field("token_value", &"[REDACTED]")
            .field("token_type_hint", &self.token_type_hint)
            .field("revocation_endpoint", &self.revocation_endpoint)
            .finish()
    }
}

/// Revoke a single OAuth token at the server's RFC 7009 revocation endpoint.
///
/// Per RFC 7009 §2.2, any 2xx response is treated as success (including when the token was
/// already expired or unknown). Client authentication follows
/// `revocation_endpoint_auth_methods_supported` when advertised, falling back to
/// `token_endpoint_auth_methods_supported`.
pub async fn revoke_token(
    authorization_server_url: impl AsRef<str>,
    options: RevokeTokenOptions,
) -> Result<(), OAuthFailure> {
    if options.token_value.is_empty() {
        return Err(OAuthFailure::error("Cannot revoke an empty OAuth token"));
    }
    let metadata = options.token.metadata.as_ref();
    let source = new_url(
        authorization_server_url.as_ref(),
        "authorization server URL",
    )?;
    let endpoint = options
        .revocation_endpoint
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| metadata.and_then(|meta| meta.revocation_endpoint()))
        .ok_or_else(missing_revocation_endpoint)?;
    let url = secure_endpoint(new_url(endpoint, "revocation_endpoint")?.as_str())?;
    validate_remote_target(&source, &url).map_err(OAuthFailure::type_error)?;

    let mut headers = JsHeaders::from_pairs([
        ("Accept", "application/json"),
        ("content-type", "application/x-www-form-urlencoded"),
    ])?;
    let mut params = vec![("token".to_owned(), options.token_value)];
    if let Some(hint) = options.token_type_hint {
        params.push(("token_type_hint".to_owned(), hint.as_str().to_owned()));
    }
    match &options.token.add_client_authentication {
        Some(add) => {
            add.add_client_authentication(&mut headers, &mut params, &url, metadata)
                .await?;
        }
        None => {
            let supported = metadata.and_then(|meta| {
                js_nullish(meta.get("revocation_endpoint_auth_methods_supported"))
                    .or_else(|| js_nullish(meta.get("token_endpoint_auth_methods_supported")))
            });
            apply_client_authentication(
                select_client_auth_method_js(&options.token.client_information, supported)?,
                &options.token.client_information,
                &mut headers,
                &mut params,
            )?;
        }
    }

    let fetch = options.token.fetch.clone().unwrap_or_else(default_fetch);
    let init = FetchInit::with_method(Method::POST)
        .with_headers(headers)
        .with_body(FetchBody::Form(params))
        .with_signal(options.token.signal);
    let mut response = fetch.fetch_with_source(&source, &url, init).await?;
    if response.ok() {
        response.discard().await;
        return Ok(());
    }
    let status = response.status();
    let text = response
        .read_truncated_text(MAX_HTTP_ERROR_BODY_BYTES)
        .await?;
    if let Ok(value) = kiana_json::js_parse::parse(&text)
        && is_object(&value)
        && let Some(code) = value.get("error").and_then(Value::as_str)
    {
        let description = value
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(code);
        let error_uri = value
            .get("error_uri")
            .and_then(Value::as_str)
            .map(str::to_owned);
        return Err(OAuthError::new(code, description, error_uri).into());
    }
    Err(OAuthError::new("server_error", format!("HTTP {status}: {text}"), None).into())
}

/// Options for [`revoke_server_tokens`].
#[derive(Clone)]
pub struct RevokeServerTokensOptions {
    /// MCP server URL used for discovery fallback and remote target validation.
    pub server_url: String,
    /// Optional explicit authorization server metadata URL.
    pub authorization_server_metadata_url: Option<Url>,
    /// Optional custom HTTP fetch implementation.
    pub fetch: Option<Arc<dyn McpFetch>>,
    /// Optional cancellation signal.
    pub signal: Option<CancellationToken>,
    /// Skip issuer validation during metadata discovery fallback.
    pub skip_issuer_validation: bool,
    /// Clear locally persisted tokens after attempting server revocation (default `true`).
    pub invalidate_local: bool,
}

impl Default for RevokeServerTokensOptions {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            authorization_server_metadata_url: None,
            fetch: None,
            signal: None,
            skip_issuer_validation: false,
            invalidate_local: true,
        }
    }
}

impl std::fmt::Debug for RevokeServerTokensOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RevokeServerTokensOptions")
            .field("server_url", &self.server_url)
            .field(
                "authorization_server_metadata_url",
                &self.authorization_server_metadata_url,
            )
            .field("fetch", &self.fetch.is_some())
            .field("signal", &self.signal.is_some())
            .field("skip_issuer_validation", &self.skip_issuer_validation)
            .field("invalidate_local", &self.invalidate_local)
            .finish()
    }
}

/// Summary returned by [`revoke_server_tokens`].
#[derive(Debug, Default)]
pub struct RevokeServerTokensResult {
    /// Discovered RFC 7009 revocation endpoint, if advertised by the authorization server.
    pub revocation_endpoint: Option<String>,
    /// Whether the stored refresh token was successfully revoked on the server.
    pub refresh_token_revoked: bool,
    /// Whether the stored access token was successfully revoked on the server.
    pub access_token_revoked: bool,
    /// Best-effort discovery and revocation errors (local invalidation still proceeds).
    pub errors: Vec<OAuthFailure>,
}

/// Best-effort RFC 7009 token revocation for logout: revokes the refresh token first, then the
/// access token, and finally clears local token storage when `options.invalidate_local` is true.
///
/// Missing `revocation_endpoint` metadata or remote revocation errors are recorded in
/// [`RevokeServerTokensResult::errors`] rather than blocking local logout.
pub async fn revoke_server_tokens(
    provider: &dyn OAuthClientProvider,
    options: &RevokeServerTokensOptions,
) -> Result<RevokeServerTokensResult, OAuthFailure> {
    let mut report = RevokeServerTokensResult::default();
    if let Err(error) = revoke_stored_tokens(provider, options, &mut report).await {
        report.errors.push(error);
    }
    if options.invalidate_local {
        provider
            .invalidate_credentials(CredentialKind::Tokens)
            .await?;
    }
    Ok(report)
}

async fn revoke_stored_tokens(
    provider: &dyn OAuthClientProvider,
    options: &RevokeServerTokensOptions,
    report: &mut RevokeServerTokensResult,
) -> Result<(), OAuthFailure> {
    let Some(tokens) = provider.tokens().await? else {
        return Ok(());
    };
    let source = new_url(&options.server_url, "MCP server URL")?;
    let fetch: Arc<dyn McpFetch> = Arc::new(SourceScopedFetch {
        source: source.clone(),
        inner: options.fetch.clone().unwrap_or_else(default_fetch),
    });
    let (authorization_server, metadata) =
        resolve_revocation_server_info(provider, options, &source, &fetch).await?;
    report.revocation_endpoint = metadata
        .as_ref()
        .and_then(AuthorizationServerMetadata::revocation_endpoint)
        .map(str::to_owned);
    if report.revocation_endpoint.is_none() {
        return Err(missing_revocation_endpoint());
    }

    let add_client_authentication = provider.add_client_authentication();
    let client_information = match provider.client_information().await? {
        Some(client) => client,
        None if add_client_authentication.is_some() => Default::default(),
        None => {
            return Err(OAuthFailure::error(
                "Remote token revocation requires saved OAuth client information",
            ));
        }
    };
    let token = TokenRequestOptions {
        metadata,
        client_information,
        add_client_authentication,
        fetch: Some(fetch),
        signal: options.signal.clone(),
        ..TokenRequestOptions::default()
    };
    for (hint, revoked) in [
        (
            TokenTypeHint::RefreshToken,
            &mut report.refresh_token_revoked,
        ),
        (TokenTypeHint::AccessToken, &mut report.access_token_revoked),
    ] {
        let value = tokens.get(hint.as_str());
        if is_truthy(value) {
            match revoke_token(
                &authorization_server,
                RevokeTokenOptions {
                    token: token.clone(),
                    token_value: js_string(value),
                    token_type_hint: Some(hint),
                    revocation_endpoint: None,
                },
            )
            .await
            {
                Ok(()) => *revoked = true,
                Err(error) => report.errors.push(error),
            }
        }
    }
    Ok(())
}

fn missing_revocation_endpoint() -> OAuthFailure {
    OAuthFailure::error("Authorization server metadata does not advertise a revocation_endpoint")
}

async fn resolve_revocation_server_info(
    provider: &dyn OAuthClientProvider,
    options: &RevokeServerTokensOptions,
    source: &Url,
    fetch: &Arc<dyn McpFetch>,
) -> Result<(String, Option<AuthorizationServerMetadata>), OAuthFailure> {
    let metadata_url = options
        .authorization_server_metadata_url
        .as_ref()
        .map(|url| secure_endpoint(url.as_str()))
        .transpose()?;
    if metadata_url.is_none()
        && let Some(cached) = provider
            .discovery_state()
            .await?
            .filter(|state| !state.authorization_server_url.is_empty())
    {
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
        return Ok((cached.authorization_server_url, metadata));
    }
    let info = discover_oauth_server_info(
        &options.server_url,
        &DiscoverOAuthServerInfoOptions {
            resource_metadata_url: None,
            authorization_server_metadata_url: metadata_url,
            fetch: Some(fetch.clone()),
            skip_issuer_validation: options.skip_issuer_validation,
            signal: options.signal.clone(),
        },
    )
    .await?;
    Ok((
        info.authorization_server_url,
        info.authorization_server_metadata,
    ))
}
