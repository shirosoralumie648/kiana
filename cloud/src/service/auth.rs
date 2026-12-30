//! Browser OAuth with a single-use state cookie, PKCE and an opaque session.
//! A GitHub access token is used only to read the verified numeric identity.
use serde::Deserialize;
use serde_json::json;
use url::Url;
use worker::{D1Database, Env, Fetch, Method, Request, RequestInit, RequestRedirect, Response};

use super::db::{ms, one, rate, run};
use super::http::*;
use crate::domain::{digest, loopback, nonce, valid_code};

pub(super) const SESSION_TTL: u64 = 8 * 60 * 60;
const ABSOLUTE_TTL: u64 = 7 * 24 * 60 * 60;
const RECENT_MS: u64 = 10 * 60_000;
const PROVIDER_ERROR: Fault = Fault(502, "github_login_failed");
pub const COOKIE: &str = "kiana_session";
pub(super) const PUSH_COOKIE: &str = "kiana_push";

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
            WHERE token_digest=? AND revoked_at IS NULL AND expires_at>?
            AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=devices.account_id AND disabled=1)
            AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=devices.account_id AND started_at IS NOT NULL)",
            &[digest(token).into(), ms(now())],
        )
        .await?
        .ok_or(UNAUTHORIZED);
    }
    if req.method() != Method::Get && !is_same_origin(req, origin)? {
        return Err(DENIED);
    }
    let at = now();
    if let Some(token) = cookie(req, COOKIE)? {
        let token_digest = digest(&token);
        if let Some(user) = session(db, &token_digest, at).await? {
            if one::<serde_json::Value>(db,
                "SELECT 1 AS present FROM browser_sessions WHERE digest=?1 AND coalesce(last_used_at,0) <= ?2",
                &[token_digest.as_str().into(),ms(at.saturating_sub(300_000))]).await?.is_some() {
                renew(db,&token_digest,at).await?;
                return session(db,&token_digest,at).await?.ok_or(UNAUTHORIZED);
            }
            return Ok(user);
        }
    }
    if (req.method() == Method::Get
        || (req.method() == Method::Post && query(&req.url()?, "ack").as_deref() == Some("1")))
        && req.path() == "/api/pm/push"
        && let Some(token) = cookie(req, PUSH_COOKIE)?
    {
        let user: Option<Principal> = one(db,
            "SELECT account_id,'push:'||id AS device_id,expires_at,1 AS persistent FROM pm_push_device
            WHERE session_digest=?1 AND expires_at>?2
            AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=pm_push_device.account_id AND disabled=1)
            AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=pm_push_device.account_id AND started_at IS NOT NULL)",
            &[digest(&token).into(),ms(at)]).await?;
        if let Some(user) = user {
            return Ok(user);
        }
    }
    Err(UNAUTHORIZED)
}

async fn session(db: &D1Database, digest: &str, at: u64) -> Api<Option<Principal>> {
    one(db,"SELECT account_id,NULL AS device_id,expires_at,1 AS persistent FROM browser_sessions
        WHERE digest=?1 AND expires_at>?2
        AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=browser_sessions.account_id AND disabled=1)
        AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=browser_sessions.account_id AND started_at IS NOT NULL)",
        &[digest.into(),ms(at)]).await
}

pub(super) async fn renew(db: &D1Database, digest: &str, at: u64) -> Api<()> {
    db.batch(vec![
        super::db::stmt(db,"UPDATE browser_sessions SET last_used_at=?2,expires_at=min(absolute_at,?3)
         WHERE digest=?1 AND expires_at>?2 AND absolute_at>?2
         AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=browser_sessions.account_id AND started_at IS NOT NULL)
         AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=browser_sessions.account_id AND disabled=1)",
         &[digest.into(),ms(at),ms(at+1000*SESSION_TTL)])?,
        super::db::stmt(db,"UPDATE pm_push SET expires_at=(SELECT expires_at FROM browser_sessions WHERE digest=?1)
          WHERE session_digest=?1 AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=?1 AND last_used_at=?2 AND expires_at>?2)",
          &[digest.into(),ms(at)])?,
    ]).await?;
    Ok(())
}

/// Signing out the current device must remain available after the login
/// window. Acting on a different device uses the original browser login time.
pub(super) async fn authorize_revoke(
    req: &Request,
    db: &D1Database,
    user: &Principal,
    target: &str,
) -> Api<()> {
    let Some(device) = user.device_id.as_deref() else {
        return require_recent(req, db, user).await;
    };
    if device == target {
        return Ok(());
    }
    let at = now();
    one::<serde_json::Value>(
        db,
        "SELECT 1 AS ok FROM devices
        WHERE id=?1 AND account_id=?2 AND persistent=1 AND revoked_at IS NULL AND expires_at>?3
        AND verified_at BETWEEN ?4 AND ?3",
        &[
            device.into(),
            user.account_id.as_str().into(),
            ms(at),
            ms(at.saturating_sub(RECENT_MS)),
        ],
    )
    .await?
    .map(|_| ())
    .ok_or(Fault(403, "recent_login_required"))
}

pub(super) async fn require_recent(req: &Request, db: &D1Database, user: &Principal) -> Api<()> {
    user.browser()?;
    let token = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    let at = now();
    one::<serde_json::Value>(db,"SELECT 1 AS present FROM browser_sessions
       WHERE digest=?1 AND account_id=?2 AND expires_at>?3 AND created_at BETWEEN ?4 AND ?3
       AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=?2 AND started_at IS NOT NULL)
       AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=?2 AND disabled=1)",
       &[digest(&token).into(),user.account_id.as_str().into(),ms(at),ms(at.saturating_sub(RECENT_MS))]).await?
       .map(|_|()).ok_or(Fault(403,"recent_login_required"))
}

fn client_families(agent: &str) -> (&'static str, &'static str) {
    let browser = if agent.contains("Edg/") {
        "Edge"
    } else if agent.contains("Firefox/") {
        "Firefox"
    } else if agent.contains("Chrome/") || agent.contains("CriOS/") {
        "Chrome"
    } else if agent.contains("Safari/") {
        "Safari"
    } else {
        "Other"
    };
    let os = if agent.contains("Android") {
        "Android"
    } else if agent.contains("iPhone") || agent.contains("iPad") {
        "iOS"
    } else if agent.contains("Windows") {
        "Windows"
    } else if agent.contains("Mac OS X") {
        "macOS"
    } else if agent.contains("Linux") {
        "Linux"
    } else {
        "Other"
    };
    (browser, os)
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
            let caller = Url::parse(origin).map_err(|_| configured)?;
            if !valid_local_github_origin(&test_origin)
                || !(loopback(&caller)
                    || localhost_fixture_request(&caller, value(env, "PUBLIC_ORIGIN").as_deref()))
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

fn console_return(raw: &str) -> Option<&str> {
    let path = raw.split(['?', '#']).next()?;
    if raw.len() > 1024
        || raw.chars().any(|ch| ch.is_control() || ch == '\\')
        || !matches!(
            path,
            "/" | "/overview"
                | "/setup"
                | "/welcome"
                | "/pm"
                | "/usage"
                | "/requests"
                | "/models"
                | "/notices"
                | "/devices"
                | "/backups"
                | "/settings"
                | "/keys"
                | "/account"
                | "/pair"
                | "/phone"
                | "/ticket"
        )
    {
        return None;
    }
    if let Some((_, fragment)) = raw.split_once('#') {
        // 登录回跳不能把 token 之类的东西带进 fragment；/phone 一律不接受 fragment。
        if path == "/phone" || !plain_fragment(fragment) {
            return None;
        }
    }
    Some(raw)
}

fn plain_fragment(fragment: &str) -> bool {
    let mut chars = fragment.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

pub async fn start(req: &Request, env: &Env, db: &D1Database, origin: &str) -> Api {
    let github = Github::from_env(env, origin)?;
    rate(db, "github/start", 1200).await?;
    let request_url = req.url()?;
    let code = query(&request_url, "user_code").filter(|c| valid_code(c));
    let return_path = query(&request_url, "return").filter(|value| console_return(value).is_some());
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
        "INSERT INTO oauth_flows(state_digest,verifier,user_code,expires_at,return_path) VALUES (?,?,?,?,?)",
        &[
            digest(&state).into(),
            verifier.into(),
            code.map_or(wasm_bindgen::JsValue::NULL, Into::into),
            ms(now() + 300_000),
            return_path.map_or(wasm_bindgen::JsValue::NULL, Into::into),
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
        return_path: Option<String>,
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
    let flow:Flow=one(db, "DELETE FROM oauth_flows WHERE state_digest=? AND expires_at>? RETURNING verifier,user_code,return_path",
        &[digest(&state).into(),ms(now())]).await.map_err(|_|Fault(503,"oauth_consume_failed"))?.ok_or(DENIED)?;
    let github_id = Github::from_env(env, origin)?
        .user(origin, &code, &flow.verifier)
        .await
        .map_err(|_| PROVIDER_ERROR)?;
    let existing: Option<Account> = one(
        db,
        "SELECT id FROM accounts WHERE github_id=?",
        &[github_id.as_str().into()],
    )
    .await?;
    if existing.is_none() && !super::admin::admit_registration(db, &github_id).await? {
        return Err(DENIED);
    }
    if let Some(existing) = &existing
        && one::<serde_json::Value>(
            db,
            "SELECT disabled FROM admin_account_controls WHERE account_id=? AND disabled=1",
            &[existing.id.as_str().into()],
        )
        .await?
        .is_some()
    {
        return Err(DENIED);
    }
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
    let at = now();
    let user_agent = req.headers().get("User-Agent")?.unwrap_or_default();
    let (browser, os) = client_families(&user_agent);
    run(db, "INSERT INTO browser_sessions(digest,account_id,expires_at,id,created_at,last_used_at,absolute_at,browser,os)
      VALUES (?1,?2,?3,?4,?5,?5,?6,?7,?8)",
      &[digest(&token).into(),account.id.into(),ms(at+1000*SESSION_TTL),uuid::Uuid::new_v4().to_string().into(),
          ms(at),ms(at+1000*ABSOLUTE_TTL),browser.into(),os.into()]).await
      .map_err(|_|Fault(503,"session_write_failed"))?;
    let location = flow
        .user_code
        .map(|c| format!("/pair?user_code={c}"))
        .or_else(|| {
            flow.return_path
                .filter(|path| console_return(path).is_some())
        })
        .unwrap_or_else(|| "/pm".into());
    let mut reply = redirect(&location)?;
    set_cookie(&mut reply, origin, COOKIE, &token, ABSOLUTE_TTL)?;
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
    if let Some(push) = cookie(req, PUSH_COOKIE)? {
        run(
            db,
            "DELETE FROM pm_push_device WHERE session_digest=? AND account_id=?",
            &[digest(&push).into(), account.account_id.as_str().into()],
        )
        .await?;
    }
    let mut reply = Response::empty()?.with_status(204);
    set_cookie(&mut reply, origin, COOKIE, "", 0)?;
    set_cookie(&mut reply, origin, PUSH_COOKIE, "", 0)?;
    Ok(reply)
}

#[cfg(test)]
mod console_redirect_tests {
    use super::console_return;

    #[test]
    fn console_oauth_returns_only_to_known_local_paths() {
        for valid in [
            "/",
            "/usage?period=7d",
            "/pair",
            "/phone",
            "/ticket?id=task-1",
            "/pm#needs",
            "/usage?period=7d#details",
            "/overview?period=7d#retain",
            "/usage?from=2026-01-01#history",
        ] {
            assert_eq!(console_return(valid), Some(valid));
        }
        for bad in [
            "//bad.test",
            "/\\bad.test",
            "https://bad.test",
            "/%2f/bad",
            "/pm/../../outside",
            "/api/auth/github",
            "/pm\r\nX-Test:1",
            "/pm\\evil",
            "/phone#t=abc",
            "/pm#t=secret",
            "/usage?period=7d#t=secret",
            "/pm#a=b",
            "/pm#a&b",
            "/pm#a%20b",
        ] {
            assert_eq!(console_return(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn console_return_never_carries_a_token_fragment() {
        assert_eq!(console_return("/phone#t=secret"), None);
        assert_eq!(console_return("/phone?x=1#t=secret"), None);
    }
}
