//! Verify OpenAI's OIDC identity before activating any credentials. The
//! issuer, JWKS origin and allowed algorithm are pinned independently of
//! the incoming token. No URL supplied by a token is ever dereferenced.
use super::{AbortScope, AuthClock, AuthError, OAuthFetch, OAuthFetchRequest};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;

pub(super) const ISSUER: &str = "https://auth.openai.com";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: Option<String>,
    kty: String,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    Single(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    azp: Option<String>,
    exp: u64,
    nbf: Option<u64>,
    iat: Option<u64>,
    sub: String,
    nonce: Option<String>,
    email: Option<String>,
}

impl Claims {
    fn has_audience(&self, expected: &str) -> bool {
        if self.azp.as_deref().is_some_and(|party| party != expected) {
            return false;
        }
        match &self.aud {
            Audience::Single(a) => a == expected,
            Audience::Many(many) => {
                many.iter().any(|a| a == expected)
                    && (many.len() == 1 || self.azp.as_deref() == Some(expected))
            }
        }
    }
}

pub(super) struct Verified {
    pub subject: String,
    pub email: Option<String>,
}

fn invalid() -> AuthError {
    AuthError::new("Could not verify the ChatGPT identity. Sign in again.")
}

fn decode(s: &str) -> Result<Vec<u8>, AuthError> {
    URL_SAFE_NO_PAD.decode(s).map_err(|_| invalid())
}

async fn public_key(
    fetch: &dyn OAuthFetch,
    signal: &AbortScope,
    kid: &str,
) -> Result<RsaPublicKeyComponents<Vec<u8>>, AuthError> {
    let keys = fetch
        .fetch(
            OAuthFetchRequest::new(JWKS, signal)
                .header("accept", "application/json")
                .timeout_ms(12_000),
        )
        .await?;
    if !keys.ok() || keys.body.len() > 256 * 1024 {
        return Err(invalid());
    }
    let set: KeySet = serde_json::from_slice(&keys.body).map_err(|_| invalid())?;
    let mut matches = set
        .keys
        .into_iter()
        .filter(|k| k.kid.as_deref() == Some(kid));
    let key = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some()
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key.usage.as_deref().is_some_and(|usage| usage != "sig")
    {
        return Err(invalid());
    }
    Ok(RsaPublicKeyComponents {
        n: decode(&key.n.ok_or_else(invalid)?)?,
        e: decode(&key.e.ok_or_else(invalid)?)?,
    })
}

pub(super) async fn verify(
    token: &str,
    client_id: &str,
    nonce: Option<&str>,
    fetch: &dyn OAuthFetch,
    clock: &dyn AuthClock,
    signal: &AbortScope,
) -> Result<Verified, AuthError> {
    if token.len() > 32 * 1024 {
        return Err(invalid());
    }
    let (signed, signature) = token.rsplit_once('.').ok_or_else(invalid)?;
    let (header, body) = signed.split_once('.').ok_or_else(invalid)?;
    let header: Header = serde_json::from_slice(&decode(header)?).map_err(|_| invalid())?;
    if header.alg != "RS256" || header.kid.is_empty() || header.crit.is_some() {
        return Err(invalid());
    }
    let key = public_key(fetch, signal, &header.kid).await?;
    key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(signature)?,
    )
    .map_err(|_| invalid())?;

    let claims: Claims = serde_json::from_slice(&decode(body)?).map_err(|_| invalid())?;
    let now = (clock.now_ms() / 1000.0) as u64;
    if claims.iss != ISSUER
        || !claims.has_audience(client_id)
        || claims.exp <= now
        || claims.nbf.is_some_and(|at| at > now)
        || claims.iat.is_some_and(|at| at > now.saturating_add(60))
        || nonce.is_some_and(|expected| claims.nonce.as_deref() != Some(expected))
        || claims.sub.trim().is_empty()
        || claims.sub.len() > 512
        || claims.sub.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    Ok(Verified {
        subject: claims.sub,
        email: claims
            .email
            .filter(|s| s.len() <= 254 && s.contains('@') && !s.chars().any(char::is_control)),
    })
}
