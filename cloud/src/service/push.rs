//! Opt-in, payload-free Web Push. A subscription belongs to one browser
//! session. D1 deletes it with that session. The Worker authenticates each
//! wake, then the service worker fetches only the latest event category.
use super::auth::{COOKIE, Principal};
use super::db::{ms, one, rate, run, stmt};
use super::http::*;
use crate::domain::{digest, loopback};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use kiana_pm_core::{Desk, State};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;
use wasm_bindgen::prelude::*;
use worker::{D1Database, Env, Method, Request};

#[wasm_bindgen(module = "/src/service/web_push.js")]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn wake(
        endpoint: &str,
        private_jwk: &str,
        public_key: &str,
        subject: &str,
    ) -> Result<u16, JsValue>;
}

struct Keys {
    secret: String,
    public: String,
    subject: String,
}

/// Reuse the same checks as actual delivery. An unconfigured deployment
/// may leave push off and still use the live WebSocket.
pub(super) fn configuration(env: &Env) -> &'static str {
    if keys(env).is_some() {
        "configured"
    } else if value(env, "PM_VAPID_SUBJECT").is_none() && env.secret("PM_VAPID_JWK").is_err() {
        "off"
    } else {
        "invalid"
    }
}

fn keys(env: &Env) -> Option<Keys> {
    let secret = env.secret("PM_VAPID_JWK").ok()?.to_string();
    let jwk: Value = serde_json::from_str(&secret).ok()?;
    if jwk["kty"] != "EC"
        || jwk["crv"] != "P-256"
        || BASE64.decode(jwk["d"].as_str()?).ok()?.len() != 32
    {
        return None;
    }
    let mut public = vec![4u8];
    for name in ["x", "y"] {
        let bytes = BASE64.decode(jwk[name].as_str()?).ok()?;
        if bytes.len() != 32 {
            return None;
        }
        public.extend(bytes);
    }
    let subject = value(env, "PM_VAPID_SUBJECT")?;
    let url = Url::parse(&subject).ok()?;
    if !matches!(url.scheme(), "mailto" | "https") || url.as_str().len() > 320 {
        return None;
    }
    Some(Keys {
        secret,
        public: BASE64.encode(public),
        subject,
    })
}

fn endpoint(raw: &str, env: &Env) -> Api<String> {
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if raw.len() > 2048
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path().len() < 2
        || raw != url.as_str()
    {
        return Err(INVALID);
    }
    if let Some(fixture) = value(env, "LOCAL_PUSH_ORIGIN") {
        if value(env, "PUBLIC_ORIGIN").is_none()
            && loopback(&url)
            && url.scheme() == "http"
            && url.origin().ascii_serialization() == fixture
        {
            return Ok(raw.into());
        }
        return Err(DENIED);
    }
    let host = url.host_str().ok_or(INVALID)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !(matches!(
            host,
            "fcm.googleapis.com" | "updates.push.services.mozilla.com" | "web.push.apple.com"
        ) || host.ends_with(".notify.windows.com"))
    {
        return Err(DENIED);
    }
    Ok(raw.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Status {
    event: Option<String>,
    revision: i64,
}

pub async fn route(req: &mut Request, env: &Env, user: &Principal) -> Api {
    user.browser()?;
    let db = env.d1("DB")?;
    let sid = digest(&cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?);
    let desk = env
        .durable_object("ACCOUNTS")?
        .id_from_name(&user.account_id)?
        .to_string();
    let keys = keys(env);
    match req.method() {
        Method::Post => {
            let change = body::<Change>(req, 2400).await?;
            rate(&db, &format!("push/{desk}"), 32).await?;
            if let Some(raw) = change.endpoint {
                if keys.is_none() {
                    return Err(Fault(503, "push_not_configured"));
                }
                let url = endpoint(&raw, env)?;
                // Repeated registration of the same subscription is harmless.
                // A device cannot read another device's endpoint.
                let changed=run(&db,"INSERT INTO pm_push(session_digest,desk,endpoint,expires_at)
                   SELECT ?,?,?,? WHERE (SELECT count(*) FROM pm_push WHERE desk=? AND expires_at>? AND session_digest!=?)<8
                   ON CONFLICT(session_digest) DO UPDATE SET endpoint=excluded.endpoint, event=NULL
                   ON CONFLICT(endpoint) DO UPDATE SET session_digest=excluded.session_digest,
                        desk=excluded.desk,expires_at=excluded.expires_at,event=NULL,revision=0",
                   &[sid.as_str().into(),desk.as_str().into(),url.into(),ms(user.expires_at),desk.as_str().into(),ms(now()),sid.as_str().into()])
                   .await?;
                if changed == 0 {
                    return Err(LIMIT);
                }
            } else {
                run(
                    &db,
                    "DELETE FROM pm_push WHERE session_digest=?",
                    &[sid.as_str().into()],
                )
                .await?;
            }
        }
        Method::Get => {}
        _ => return Err(NOT_FOUND),
    }
    let item: Option<Status> = one(
        &db,
        "SELECT event,revision FROM pm_push WHERE session_digest=? AND desk=? AND expires_at>?",
        &[sid.into(), desk.into(), ms(now())],
    )
    .await?;
    json(
        json!({"publicKey":keys.map(|k|k.public),"enabled":item.is_some(),
        "event":item.as_ref().and_then(|s|s.event.as_deref()),"revision":item.map(|s|s.revision)}),
    )
}

/// Choose a single signal for the revision. Duplicate frames and earlier
/// approvals must not buzz the phone when unrelated conversation advances.
fn category(before: &Desk, after: &Desk) -> Option<&'static str> {
    let mut signal = None;
    for task in &after.tickets {
        let old = before.ticket(&task.task_id);
        if task
            .approvals
            .iter()
            .any(|card| old.is_none_or(|t| !t.approvals.contains(card)))
        {
            return Some("approval");
        }
        if old.is_some_and(|t| t.state == task.state) {
            continue;
        }
        match task.state {
            State::Accepted => {
                signal.get_or_insert("accepted");
            }
            State::NeedsReview | State::Failed => signal = Some("review"),
            _ => {}
        }
    }
    signal
}

#[derive(Deserialize)]
struct Target {
    session_digest: String,
    endpoint: String,
}

async fn send(db: D1Database, keys: Keys, targets: Vec<Target>) {
    futures::future::join_all(targets.into_iter().map(|t| {
        let keys = &keys;
        let db = &db;
        async move {
            if matches!(
                wake(&t.endpoint, &keys.secret, &keys.public, &keys.subject).await,
                Ok(404 | 410)
            ) {
                let _ = run(
                    db,
                    "DELETE FROM pm_push WHERE session_digest=? AND endpoint=?",
                    &[t.session_digest.into(), t.endpoint.into()],
                )
                .await;
            }
        }
    }))
    .await;
}

pub(super) async fn notify(
    state: &worker::State,
    env: &Env,
    before: &Desk,
    after: &Desk,
) -> Api<()> {
    let Some(event) = category(before, after) else {
        return Ok(());
    };
    let Some(keys) = keys(env) else { return Ok(()) };
    let db = env.d1("DB")?;
    let desk = state.id().to_string();
    let targets = stmt(
        &db,
        "UPDATE pm_push SET event=?,revision=?
        WHERE desk=? AND expires_at>? AND revision<? RETURNING endpoint,session_digest",
        &[
            event.into(),
            ms(after.revision),
            desk.into(),
            ms(now()),
            ms(after.revision),
        ],
    )?
    .all()
    .await?
    .results::<Target>()?;
    let safe = targets
        .into_iter()
        .filter(|t| endpoint(&t.endpoint, env).is_ok())
        .collect::<Vec<_>>();
    if !safe.is_empty() {
        state.wait_until(send(db, keys, safe));
    }
    Ok(())
}
