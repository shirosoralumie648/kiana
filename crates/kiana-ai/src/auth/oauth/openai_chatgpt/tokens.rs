//! Token responses are sensitive. Diagnostics include no response bodies,
//! redirect URLs, codes or returned claims.
use super::{
    AbortScope, AuthClock, AuthError, OAuthCredential, OAuthFetch, OAuthFetchRequest, RESOURCE,
    callback, identity,
};
use crate::auth::oauth::form_urlencode;
use serde_json::{Value, json};
use std::time::Duration;

const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REVOCATION_URL: &str = "https://auth.openai.com/api/accounts/oauth/revoke";
const DIRECT: &str = "chatgpt.tokens.use.direct";

fn invalid() -> AuthError {
    AuthError::new("Invalid ChatGPT token response. Reconnect ChatGPT.")
}

fn post(url: &str, fields: &[(&str, &str)], signal: &AbortScope) -> OAuthFetchRequest {
    OAuthFetchRequest::new(url, signal)
        .header("accept", "application/json")
        .header("content-type", "application/x-www-form-urlencoded")
        .timeout_ms(15_000)
        .post(form_urlencode(fields).into_bytes())
}

/// An expired/reused grant is distinct from a transport error. It requires
/// a new authorization code, never another POST of the same code.
pub(super) async fn request(
    fetch: &dyn OAuthFetch,
    fields: &[(&str, &str)],
    signal: &AbortScope,
) -> Result<Option<Value>, AuthError> {
    let response = fetch.fetch(post(TOKEN_URL, fields, signal)).await?;
    if response.body.len() > 128 * 1024 {
        return Err(invalid());
    }
    if response.status == 400
        && response
            .json()
            .ok()
            .is_some_and(|v| v["error"] == "invalid_grant")
    {
        return Ok(None);
    }
    if !response.ok() {
        return Err(AuthError::new(format!(
            "ChatGPT authorization failed (HTTP {}). Sign in again.",
            response.status
        )));
    }
    serde_json::from_slice(&response.body)
        .map(Some)
        .map_err(|_| invalid())
}

fn required<'a>(token: &'a Value, field: &str) -> Result<&'a str, AuthError> {
    token
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control() || c.is_whitespace()))
        .ok_or_else(invalid)
}

pub(super) fn session(
    token: &Value,
    client: &str,
    previous: Option<&OAuthCredential>,
    clock: &dyn AuthClock,
) -> Result<OAuthCredential, AuthError> {
    let access = required(token, "access_token")?;
    let refresh = required(token, "refresh_token")?;
    if token
        .get("token_type")
        .is_some_and(|v| !v.as_str().is_some_and(|t| t.eq_ignore_ascii_case("bearer")))
    {
        return Err(invalid());
    }
    let scopes = match token.get("scope") {
        Some(Value::String(s)) => json!(s.split_ascii_whitespace().collect::<Vec<_>>()),
        None => previous
            .and_then(|p| p.get("scopes"))
            .cloned()
            .ok_or_else(invalid)?,
        _ => return Err(invalid()),
    };
    if !granted(&scopes) {
        return Err(AuthError::new(
            "ChatGPT authorization did not grant chatgpt.tokens.use.direct",
        ));
    }
    let duration = token
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0 && *s < 31_536_000.0)
        .ok_or_else(invalid)?
        * 1000.0;
    let expiry = clock.now_ms() + duration;
    let mut session =
        OAuthCredential::new(access, refresh, expiry - (duration / 10.0).min(180_000.0));
    session.extra.insert("clientId".into(), json!(client));
    session
        .extra
        .insert("expiresAt".into(), json!(expiry as u64));
    session.extra.insert("scopes".into(), scopes);
    Ok(session)
}

fn granted(scopes: &Value) -> bool {
    scopes
        .as_array()
        .is_some_and(|items| items.iter().any(|s| s == DIRECT))
}

pub(super) fn registered_client(saved: &OAuthCredential) -> Result<&str, AuthError> {
    if saved.get_str("issuer") != Some(identity::ISSUER)
        || !saved.get_str("subject").is_some_and(|s| !s.is_empty())
        || !saved.get("scopes").is_some_and(granted)
    {
        return Err(invalid());
    }
    saved
        .get_str("clientId")
        .filter(|id| callback::issued(id))
        .ok_or_else(invalid)
}

pub(super) async fn refresh(
    fetch: &dyn OAuthFetch,
    clock: &dyn AuthClock,
    saved: &OAuthCredential,
    signal: &AbortScope,
) -> Result<OAuthCredential, AuthError> {
    let client = registered_client(saved)?;
    let response = request(
        fetch,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", &saved.refresh),
            ("resource", RESOURCE),
        ],
        signal,
    )
    .await?
    .ok_or_else(invalid)?;
    let mut next = session(&response, client, Some(saved), clock)?;
    for key in ["subject", "email", "issuer", "extAgentHostId"] {
        if let Some(value) = saved.get(key) {
            next.extra.insert(key.into(), value.clone());
        }
    }
    if response.get("id_token").is_some() {
        let verified = identity::verify(
            required(&response, "id_token")?,
            client,
            None,
            fetch,
            clock,
            signal,
        )
        .await?;
        if Some(verified.subject.as_str()) != saved.get_str("subject") {
            return Err(invalid());
        }
        if let Some(email) = verified.email {
            next.extra.insert("email".into(), json!(email));
        }
    }
    Ok(next)
}

pub(super) async fn revoke(
    fetch: &dyn OAuthFetch,
    saved: &OAuthCredential,
    signal: &AbortScope,
) -> bool {
    let Ok(client) = registered_client(saved) else {
        return false;
    };
    if saved.refresh.trim().is_empty() {
        return false;
    }
    for delay in [0, 250, 750] {
        let form = post(
            REVOCATION_URL,
            &[
                ("token", &saved.refresh),
                ("token_type_hint", "refresh_token"),
                ("client_id", client),
            ],
            signal,
        )
        .timeout_ms(3000);
        if delay != 0 {
            tokio::select! {
                _ = signal.cancelled() => return false,
                _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
            }
        }
        if signal.is_aborted() {
            return false;
        }
        if let Ok(response) = fetch.fetch(form).await
            && response.status < 500
        {
            return response.status == 200;
        }
    }
    false
}
