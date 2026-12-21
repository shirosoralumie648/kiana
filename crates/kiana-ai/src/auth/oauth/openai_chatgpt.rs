//! Sign in with ChatGPT for open-source clients. Each installation uses its
//! own host ID and each account has its own issued registration. A browser
//! callback and an SSH paste race for the same one-use authorization.
//!
//! See <https://developers.openai.com/siwc/token-sharing-open-source/sign-in>.

mod callback;
mod identity;
mod registration;
mod tokens;

use std::sync::Arc;
use std::time::Duration;

use crate::auth::oauth::device_code::{AuthClock, SystemAuthClock};
use crate::auth::oauth::pkce::{base64url_encode, generate_pkce};
use crate::auth::oauth::{OAuthFetch, OAuthFetchRequest, default_oauth_fetch, url_with_search};
use crate::auth::types::{
    AuthError, AuthEvent, AuthInteraction, AuthPrompt, AuthPromptRequest, LoginOptions, ModelAuth,
    OAuthAuth, OAuthCredential,
};
use crate::utils::abort::AbortScope;
use serde_json::json;

const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
const AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

fn random_value() -> Result<String, AuthError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| AuthError::new("Cannot initialize account sign-in"))?;
    Ok(base64url_encode(&bytes))
}

struct Exchange {
    client_id: String,
    nonce: String,
    tokens: Option<serde_json::Value>,
}

pub struct OpenAIChatGPTOAuth {
    fetch: Arc<dyn OAuthFetch>,
    clock: Arc<dyn AuthClock>,
}

impl Default for OpenAIChatGPTOAuth {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAIChatGPTOAuth {
    pub fn new() -> Self {
        Self::with_fetch(default_oauth_fetch())
    }

    pub fn with_fetch(fetch: Arc<dyn OAuthFetch>) -> Self {
        Self::with_dependencies(fetch, Arc::new(SystemAuthClock))
    }

    pub fn with_dependencies(fetch: Arc<dyn OAuthFetch>, clock: Arc<dyn AuthClock>) -> Self {
        Self { fetch, clock }
    }

    /// Best effort. The caller must still remove local tokens on failure.
    pub async fn revoke(&self, saved: &OAuthCredential, signal: &AbortScope) -> bool {
        tokens::revoke(self.fetch.as_ref(), saved, signal).await
    }

    async fn authorize(
        &self,
        interaction: &dyn AuthInteraction,
        options: &LoginOptions,
        host: &str,
        returning: Option<String>,
    ) -> Result<Exchange, AuthError> {
        let signal = interaction.signal();
        let pkce = generate_pkce();
        let nonce = random_value()?;
        let (attempt, listener) = callback::Attempt::start(random_value()?, returning).await?;
        let mut fields = vec![
            (
                "client_id",
                attempt.returning.as_deref().unwrap_or(DYNAMIC_CLIENT_ID),
            ),
            ("ext_agent_host_id", host),
            ("response_type", "code"),
            ("redirect_uri", &attempt.redirect),
            ("resource", RESOURCE),
            ("scope", SCOPE),
            ("state", &attempt.state),
            ("code_challenge", &pkce.challenge),
            ("code_challenge_method", "S256"),
            ("nonce", &nonce),
        ];
        if attempt.returning.is_none() {
            fields.push((
                "agent_name_hint",
                options.agent_name.as_deref().unwrap_or("Kiana"),
            ));
        }
        // Do not retain or display an id_token_hint in the copyable URL.
        interaction.notify(&AuthEvent::AuthUrl {
            url: url_with_search(AUTHORIZE_URL, &fields)?,
            instructions: Some(
                "在浏览器确认授权。远程终端可粘贴浏览器最后跳转到的完整本机地址。".into(),
            ),
        });
        let prompt_signal = AbortScope::new();
        let prompt = interaction.prompt(AuthPromptRequest::with_signal(
            AuthPrompt::ManualCode {
                message: "等待浏览器回调，或粘贴完整回调地址。".into(),
                placeholder: Some(attempt.redirect.clone()),
            },
            prompt_signal.clone(),
        ));
        let result = tokio::select! {
            grant = attempt.clone().wait(listener) => grant,
            pasted = prompt => pasted.and_then(|s|attempt.pasted(&s)),
        };
        prompt_signal.abort();
        let grant = result?;
        interaction.notify(&AuthEvent::Progress {
            message: "正在验证 ChatGPT 账号和套餐权限…".into(),
        });
        let client = &grant.client_id;
        let response = tokens::request(
            self.fetch.as_ref(),
            &[
                ("grant_type", "authorization_code"),
                ("client_id", client),
                ("code", &grant.code),
                ("code_verifier", &pkce.verifier),
                ("redirect_uri", &attempt.redirect),
                ("resource", RESOURCE),
            ],
            signal,
        )
        .await?;
        Ok(Exchange {
            client_id: grant.client_id,
            nonce,
            tokens: response,
        })
    }

    async fn connect(
        &self,
        interaction: &dyn AuthInteraction,
        options: &LoginOptions,
    ) -> Result<OAuthCredential, AuthError> {
        let signal = interaction.signal();
        let dir = options.registration_dir.as_deref();
        let host = registration::host(options)?;
        let saved = registration::select(dir, &host, interaction).await?;
        let returning = saved.as_ref().map(|a| a.client_id.clone());
        let mut exchange = self
            .authorize(interaction, options, &host, returning)
            .await?;
        // A code may expire in transit over SSH. Retry once using the issued
        // ID and a fresh listener, state, nonce and PKCE pair. Never register
        // another client or replace an active session on a failed exchange.
        if exchange.tokens.is_none() {
            if signal.is_aborted() {
                return Err(AuthError::new("Login cancelled"));
            }
            exchange = self
                .authorize(interaction, options, &host, Some(exchange.client_id))
                .await?;
        }
        let response = exchange
            .tokens
            .ok_or_else(|| AuthError::new("ChatGPT authorization expired. Sign in again."))?;
        let client = &exchange.client_id;
        let mut session = tokens::session(&response, client, None, self.clock.as_ref())?;
        let id_token = response
            .get("id_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AuthError::new("ChatGPT authorization is missing an ID token"))?;
        let verified = identity::verify(
            id_token,
            client,
            Some(&exchange.nonce),
            self.fetch.as_ref(),
            self.clock.as_ref(),
            signal,
        )
        .await?;
        if saved.is_some_and(|a| a.subject != verified.subject) {
            return Err(AuthError::new(
                "Selected ChatGPT account does not match the verified identity",
            ));
        }
        if signal.is_aborted() {
            return Err(AuthError::new("Login cancelled"));
        }
        registration::remember(dir, &host, client, &verified)?;
        session
            .extra
            .insert("issuer".into(), json!(identity::ISSUER));
        session
            .extra
            .insert("subject".into(), json!(verified.subject));
        session.extra.insert("extAgentHostId".into(), json!(host));
        if let Some(email) = verified.email {
            session.extra.insert("email".into(), json!(email));
        }
        Ok(session)
    }
}

#[async_trait::async_trait]
impl OAuthAuth for OpenAIChatGPTOAuth {
    fn name(&self) -> &str {
        "OpenAI (ChatGPT subscription)"
    }
    fn is_subscription(&self) -> bool {
        true
    }
    fn login_label(&self) -> Option<&str> {
        Some("Sign in with ChatGPT")
    }

    async fn login(
        &self,
        interaction: &dyn AuthInteraction,
        options: &LoginOptions,
    ) -> Result<OAuthCredential, AuthError> {
        tokio::select! {
            biased;
            _ = interaction.signal().cancelled() => Err(AuthError::new("Login cancelled")),
            _ = tokio::time::sleep(Duration::from_secs(600)) => Err(AuthError::new("ChatGPT sign-in expired")),
            result = self.connect(interaction, options) => result,
        }
    }

    async fn refresh(
        &self,
        credential: &OAuthCredential,
        signal: &AbortScope,
    ) -> Result<OAuthCredential, AuthError> {
        tokens::refresh(self.fetch.as_ref(), self.clock.as_ref(), credential, signal).await
    }

    async fn to_auth(&self, credential: &OAuthCredential) -> Result<ModelAuth, AuthError> {
        tokens::registered_client(credential)?;
        Ok(ModelAuth {
            api_key: Some(credential.access.clone()),
            ..ModelAuth::default()
        })
    }
}

pub fn openai_chatgpt_oauth() -> Arc<dyn OAuthAuth> {
    Arc::new(OpenAIChatGPTOAuth::new())
}
