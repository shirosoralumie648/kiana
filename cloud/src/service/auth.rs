//! Browser OAuth with a single-use state cookie, PKCE and an opaque session.
//! A GitHub access token is used only to read the verified numeric identity.
use serde::Deserialize;
use serde_json::json;
use url::Url;
use worker::{D1Database, Env, Fetch, Method, Request, RequestInit, RequestRedirect, Response};

use super::db::{ms, one, rate, run};
use super::http::*;
use crate::domain::{digest, loopback, nonce, valid_code};

const SESSION_TTL: u64 = 8 * 60 * 60;
const PROVIDER_ERROR: Fault = Fault(502, "github_login_failed");
pub const COOKIE: &str = "kiana_session";

#[derive(Deserialize)]
pub struct Principal {
    pub account_id: String,
    pub device_id: Option<String>,
    pub expires_at: u64,
    pub persistent: i32,
}

impl Principal {
    pub fn browser(&self) -> Api<()> {
        if self.device_id.is_some() {
            return Err(DENIED);
        }
        Ok(())
    }
}

pub async fn identify(
    req: &Request,
    db: &D1Database,
    origin: &str,
    inference: Option<&str>,
) -> Api<Principal> {
    let key = match inference {
        Some(kiana_protocol::hosted::MESSAGES) => req.headers().get("x-api-key")?,
        Some(kiana_protocol::hosted::GEMINI) => req.headers().get("x-goog-api-key")?,
        _ => None,
    };
    let auth = req.headers().get("Authorization")?;
    let token = match (auth.as_deref(), key.as_deref()) {
        (Some(_), Some(_)) => return Err(UNAUTHORIZED),
        (Some(raw), None) => Some(raw.strip_prefix("Bearer ").ok_or(UNAUTHORIZED)?),
        (None, key) => key,
    };
    if let Some(token) = token {
        if token.len() != 5 + 36 + 1 + 43 || !token.starts_with("kds1.") {
            return Err(UNAUTHORIZED);
        }
        return one(
            db,
            "SELECT account_id,id AS device_id,expires_at,persistent FROM devices
            WHERE token_digest=? AND revoked_at IS NULL AND expires_at>?",
            &[digest(token).into(), ms(now())],
        )
        .await?
        .ok_or(UNAUTHORIZED);
    }
    if req.method() != Method::Get && !is_same_origin(req, origin)? {
        return Err(DENIED);
    }
    let token = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    one(
        db,
        "SELECT account_id,NULL AS device_id,expires_at,1 AS persistent FROM browser_sessions
        WHERE digest=? AND expires_at>?",
        &[digest(&token).into(), ms(now())],
    )
    .await?
    .ok_or(UNAUTHORIZED)
}

struct Github {
    login: String,
    api: String,
    client: String,
    secret: String,
}

impl Github {
    fn from_env(env: &Env, origin: &str) -> Api<Self> {
        let configured = Fault(503, "github_not_configured");
        let mut login = "https://github.com".to_owned();
        let mut api = "https://api.github.com".to_owned();
        if let Some(test_origin) = value(env, "LOCAL_GITHUB_ORIGIN") {
            // wrangler dev can use a real HTTP fixture. Never allow it for a
            // public request, nor send production credentials to a fixture.
            let parsed = Url::parse(&test_origin).map_err(|_| configured)?;
            if !loopback(&Url::parse(origin).map_err(|_| configured)?)
                || !loopback(&parsed)
                || parsed.scheme() != "http"
                || parsed.origin().ascii_serialization() != test_origin
            {
                return Err(configured);
            }
            login = test_origin.clone();
            api = test_origin;
            return Ok(Self {
                login,
                api,
                client: "local-fixture".into(),
                secret: "local-only".into(),
            });
        }
        // New installations keep both fields in secrets. Existing installations
        // may still have the public client ID in a plain configuration variable.
        let client = env
            .secret("GITHUB_CLIENT_ID")
            .ok()
            .map(|s| s.to_string())
            .or_else(|| value(env, "GITHUB_CLIENT_ID"))
            .filter(|v| !v.trim().is_empty())
            .ok_or(configured)?;
        let secret = env
            .secret("GITHUB_CLIENT_SECRET")
            .ok()
            .map(|s| s.to_string())
            .filter(|v| !v.trim().is_empty())
            .ok_or(configured)?;
        Ok(Self {
            login,
            api,
            client,
            secret,
        })
    }

    async fn user(&self, origin: &str, code: &str, verifier: &str) -> Api<String> {
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
        }
        #[derive(Deserialize)]
        struct User {
            id: u64,
        }
        let mut init = RequestInit::new();
        let data = kiana_json::js_object::stringify(&json!({
            "client_id": self.client, "client_secret": self.secret,
            "code":code, "code_verifier":verifier,
            "redirect_uri":format!("{origin}/api/auth/github/callback")
        }));
        init.with_method(Method::Post)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(data.into()));
        let mut request =
            Request::new_with_init(&format!("{}/login/oauth/access_token", self.login), &init)?;
        request.headers_mut()?.set("Accept", "application/json")?;
        request
            .headers_mut()?
            .set("Content-Type", "application/json")?;
        let mut reply = Fetch::Request(request)
            .send()
            .await
            .map_err(|_| PROVIDER_ERROR)?;
        if reply.status_code() != 200 {
            return Err(PROVIDER_ERROR);
        }
        let token: Token = reply.json().await.map_err(|_| PROVIDER_ERROR)?;
        let mut request = Request::new_with_init(
            &format!("{}/user", self.api),
            RequestInit::new().with_redirect(RequestRedirect::Manual),
        )?;
        let headers = request.headers_mut()?;
        headers.set("Accept", "application/vnd.github+json")?;
        headers.set("User-Agent", "Kiana-Account")?;
        headers.set("Authorization", &format!("Bearer {}", token.access_token))?;
        let mut reply = Fetch::Request(request)
            .send()
            .await
            .map_err(|_| PROVIDER_ERROR)?;
        if reply.status_code() != 200 {
            return Err(PROVIDER_ERROR);
        }
        let user: User = reply.json().await.map_err(|_| PROVIDER_ERROR)?;
        if user.id == 0 {
            return Err(PROVIDER_ERROR);
        }
        Ok(user.id.to_string())
    }
}

pub async fn start(req: &Request, env: &Env, db: &D1Database, origin: &str) -> Api {
    let github = Github::from_env(env, origin)?;
    rate(db, "github/start", 1200).await?;
    let code = query(&req.url()?, "user_code").filter(|c| valid_code(c));
    let state = nonce();
    let verifier = nonce();
    let mut url =
        Url::parse(&format!("{}/login/oauth/authorize", github.login)).map_err(|_| INVALID)?;
    url.query_pairs_mut()
        .append_pair("client_id", &github.client)
        .append_pair("state", &state)
        .append_pair(
            "redirect_uri",
            &format!("{origin}/api/auth/github/callback"),
        )
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &digest(&verifier));
    run(
        db,
        "INSERT INTO oauth_flows(state_digest,verifier,user_code,expires_at) VALUES (?,?,?,?)",
        &[
            digest(&state).into(),
            verifier.into(),
            code.map_or(wasm_bindgen::JsValue::NULL, Into::into),
            ms(now() + 300_000),
        ],
    )
    .await?;
    let mut reply = redirect(url.as_str())?;
    set_cookie(&mut reply, origin, "kiana_flow", &state, 300)?;
    Ok(reply)
}

pub async fn callback(req: &Request, env: &Env, db: &D1Database, origin: &str) -> Api {
    #[derive(Deserialize)]
    struct Flow {
        verifier: String,
        user_code: Option<String>,
    }
    #[derive(Deserialize)]
    struct Account {
        id: String,
    }
    let url = req.url()?;
    let state = query(&url, "state").ok_or(DENIED)?;
    if state.len() != 43 || cookie(req, "kiana_flow")?.as_deref() != Some(&state) {
        return Err(DENIED);
    }
    let code = query(&url, "code")
        .filter(|v| !v.is_empty() && v.len() < 1024)
        .ok_or(DENIED)?;
    let flow:Flow=one(db, "DELETE FROM oauth_flows WHERE state_digest=? AND expires_at>? RETURNING verifier,user_code",
        &[digest(&state).into(),ms(now())]).await.map_err(|_|Fault(503,"oauth_consume_failed"))?.ok_or(DENIED)?;
    let github_id = Github::from_env(env, origin)?
        .user(origin, &code, &flow.verifier)
        .await
        .map_err(|_| PROVIDER_ERROR)?;
    let account: Account = one(
        db,
        "INSERT INTO accounts (id,github_id,created_at) VALUES (?,?,?)
        ON CONFLICT(github_id) DO UPDATE SET github_id=excluded.github_id RETURNING id",
        &[
            uuid::Uuid::new_v4().to_string().into(),
            github_id.into(),
            ms(now()),
        ],
    )
    .await
    .map_err(|_| Fault(503, "account_write_failed"))?
    .ok_or(UNAUTHORIZED)?;
    let token = nonce();
    run(
        db,
        "INSERT INTO browser_sessions (digest,account_id,expires_at) VALUES (?,?,?)",
        &[
            digest(&token).into(),
            account.id.into(),
            ms(now() + 1000 * SESSION_TTL),
        ],
    )
    .await
    .map_err(|_| Fault(503, "session_write_failed"))?;
    let location = flow
        .user_code
        .map(|c| format!("/pair?user_code={c}"))
        .unwrap_or_else(|| "/pm".into());
    let mut reply = redirect(&location)?;
    set_cookie(&mut reply, origin, COOKIE, &token, SESSION_TTL)?;
    set_cookie(&mut reply, origin, "kiana_flow", "", 0)?;
    Ok(reply)
}

pub async fn logout(req: &Request, db: &D1Database, origin: &str, account: &Principal) -> Api {
    account.browser()?;
    let token = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    run(
        db,
        "DELETE FROM browser_sessions WHERE digest=?",
        &[digest(&token).into()],
    )
    .await?;
    let mut reply = Response::empty()?.with_status(204);
    set_cookie(&mut reply, origin, COOKIE, "", 0)?;
    Ok(reply)
}
