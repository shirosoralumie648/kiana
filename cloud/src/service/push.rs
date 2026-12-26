//! Opt-in, payload-free Web Push. A legacy subscription belongs to one
//! browser session; a trusted device belongs to the account and outlives
//! that session until revoked or expired. The Worker authenticates each
//! wake, then the service worker fetches only the latest event category.
mod deliver;
mod device;
pub(super) mod digest;
mod filter;
mod items;
mod notify;
mod route;

use deliver::Target;
use device::Table;
pub(super) use notify::notify;
pub(super) use route::route;

use super::auth::{COOKIE, PUSH_COOKIE, Principal};
use super::db::{ms, one, rate, run, stmt};
use super::http::*;
use crate::domain::{digest as hash, loopback};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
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

pub(super) struct Keys {
    pub(super) secret: String,
    pub(super) public: String,
    pub(super) subject: String,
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

pub(super) fn keys(env: &Env) -> Option<Keys> {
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

pub(super) fn endpoint(raw: &str, env: &Env) -> Api<String> {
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

/// How long a browser may take to fetch a notice alert before it is stale.
pub(super) const NOTICE_WAKE_MS: u64 = 2 * 60 * 60_000;

pub(super) enum NoticeWake {
    Sent,
    NoTarget,
    Temporary,
    Rejected,
}

pub(super) async fn quota_wake(env: &Env, account: &str, raised_at: u64) -> Api<()> {
    let Some(keys) = keys(env) else { return Ok(()) };
    let db = env.d1("DB")?;
    let desk = env
        .durable_object("ACCOUNTS")?
        .id_from_name(account)?
        .to_string();
    let mut targets: Vec<Target> = stmt(&db, "UPDATE model_quota_push SET pending=1
        WHERE pending=0 AND opted_at<=?1 AND EXISTS (
            SELECT 1 FROM pm_push JOIN browser_sessions ON browser_sessions.digest=pm_push.session_digest
            WHERE pm_push.session_digest=model_quota_push.session_digest
              AND pm_push.desk=?2 AND browser_sessions.account_id=?3
              AND pm_push.expires_at>?4 AND browser_sessions.expires_at>?5
        ) RETURNING session_digest,(SELECT endpoint FROM pm_push
            WHERE pm_push.session_digest=model_quota_push.session_digest) AS endpoint",
        &[ms(raised_at),desk.as_str().into(),account.into(),ms(now()),ms(now())])?
        .all().await?.results()?;
    let devices: Vec<Target> = stmt(
        &db,
        "UPDATE pm_push_device SET quota_pending=1
        WHERE quota_pending=0 AND quota_opted_at<=? AND desk=? AND account_id=? AND expires_at>?
        RETURNING session_digest,endpoint,1 AS trusted",
        &[ms(raised_at), desk.into(), account.into(), ms(now())],
    )?
    .all()
    .await?
    .results()?;
    targets.extend(devices);
    let targets = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect();
    deliver::send_ref(&db, &keys, targets).await;
    Ok(())
}

pub(super) async fn notice_wake(env: &Env, account: &str, at: u64) -> Api<NoticeWake> {
    let Some(keys) = keys(env) else {
        return Ok(NoticeWake::NoTarget);
    };
    let db = env.d1("DB")?;
    let targets: Vec<Target> = stmt(
        &db,
        "SELECT p.session_digest,p.endpoint,0 AS trusted FROM pm_push p
        JOIN browser_sessions s ON s.digest=p.session_digest
        WHERE s.account_id=?1 AND s.expires_at>?2 AND p.expires_at>?2
        UNION ALL SELECT session_digest,endpoint,1 FROM pm_push_device
        WHERE account_id=?1 AND expires_at>?2 LIMIT 20",
        &[account.into(), ms(at)],
    )?
    .all()
    .await?
    .results()?;
    let targets: Vec<_> = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect();
    if targets.is_empty() {
        return Ok(NoticeWake::NoTarget);
    }
    let pending = targets
        .iter()
        .map(|target| {
            let sql = if target.trusted != 0 {
                "UPDATE pm_push_device SET notice_at=max(coalesce(notice_at,0),?2) WHERE session_digest=?1"
            } else {
                "INSERT INTO notice_push_pending(session_digest,at_ms)
        SELECT ?1,?2 WHERE EXISTS(SELECT 1 FROM pm_push WHERE session_digest=?1)
        ON CONFLICT(session_digest) DO UPDATE SET at_ms=max(at_ms,excluded.at_ms)"
            };
            stmt(&db, sql, &[target.session_digest.as_str().into(), ms(at)])
        })
        .collect::<Api<Vec<_>>>()?;
    db.batch(pending).await?;
    let outcomes = futures::future::join_all(targets.iter().map(|target| async {
        let delivery = wake(&target.endpoint, &keys.secret, &keys.public, &keys.subject).await;
        let accepted = delivery
            .as_ref()
            .is_ok_and(|status| (200..300).contains(status));
        super::ops::dependency(super::ops::Dependency::Push, accepted);
        if !accepted {
            let sql = if target.trusted != 0 {
                "UPDATE pm_push_device SET notice_at=NULL WHERE session_digest=?1 AND notice_at=?2"
            } else {
                "DELETE FROM notice_push_pending WHERE session_digest=?1 AND at_ms=?2"
            };
            let _ = run(&db, sql, &[target.session_digest.as_str().into(), ms(at)]).await;
        }
        match delivery {
            Ok(200..=299) => NoticeWake::Sent,
            Ok(404 | 410) => {
                let table = if target.trusted != 0 {
                    Table::Device
                } else {
                    Table::Legacy
                };
                let _ = run(
                    &db,
                    &format!(
                        "DELETE FROM {} WHERE session_digest=? AND endpoint=?",
                        table.name()
                    ),
                    &[
                        target.session_digest.as_str().into(),
                        target.endpoint.as_str().into(),
                    ],
                )
                .await;
                NoticeWake::NoTarget
            }
            Err(_) | Ok(408 | 425 | 429 | 500..=599) => NoticeWake::Temporary,
            _ => NoticeWake::Rejected,
        }
    }))
    .await;
    Ok(
        if outcomes
            .iter()
            .any(|result| matches!(result, NoticeWake::Sent))
        {
            NoticeWake::Sent
        } else if outcomes
            .iter()
            .any(|result| matches!(result, NoticeWake::Temporary))
        {
            NoticeWake::Temporary
        } else if outcomes
            .iter()
            .any(|result| matches!(result, NoticeWake::Rejected))
        {
            NoticeWake::Rejected
        } else {
            NoticeWake::NoTarget
        },
    )
}

pub(super) async fn quota_push_settings(req: &mut Request, env: &Env, user: &Principal) -> Api {
    user.browser()?;
    let db = env.d1("DB")?;
    let desk = env
        .durable_object("ACCOUNTS")?
        .id_from_name(&user.account_id)?
        .to_string();
    let selection = device::select(req, &db, user, &desk).await?;
    let sid = selection.sid.as_str();
    let trusted = selection.table == Table::Device;
    if req.method() == Method::Put {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Change {
            enabled: bool,
        }
        let Change { enabled } = body(req, 256).await?;
        if enabled {
            if keys(env).is_none() {
                return Err(Fault(503, "push_not_configured"));
            }
            if trusted {
                run(
                    &db,
                    "UPDATE pm_push_device SET quota_opted_at=? WHERE session_digest=? AND quota_opted_at IS NULL",
                    &[ms(now()), sid.into()],
                )
                .await?;
            } else {
                run(&db,"INSERT OR IGNORE INTO model_quota_push(session_digest,opted_at)
                SELECT p.session_digest,? FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
                WHERE p.session_digest=? AND b.account_id=? AND p.expires_at>? AND b.expires_at>?",
                &[ms(now()),sid.into(),user.account_id.as_str().into(),ms(now()),ms(now())]).await?;
            }
            if !quota_push_enabled(&db, &selection).await? {
                return Err(Fault(409, "push_subscription_required"));
            }
        } else {
            let sql = if trusted {
                "UPDATE pm_push_device SET quota_opted_at=NULL,quota_pending=0 WHERE session_digest=?"
            } else {
                "DELETE FROM model_quota_push WHERE session_digest=?"
            };
            run(&db, sql, &[sid.into()]).await?;
        }
    }
    json(
        json!({"enabled":quota_push_enabled(&db,&selection).await?,"configured":keys(env).is_some()}),
    )
}

async fn quota_push_enabled(db: &D1Database, selection: &device::Selection) -> Api<bool> {
    let sql = if selection.table == Table::Device {
        "SELECT 1 AS enabled FROM pm_push_device WHERE session_digest=? AND quota_opted_at IS NOT NULL"
    } else {
        "SELECT 1 AS enabled FROM model_quota_push WHERE session_digest=?"
    };
    let row: Option<Value> = one(db, sql, &[selection.sid.as_str().into()]).await?;
    Ok(row.is_some())
}

/// Browsers without a trusted device ask here; a trusted one gets the same
/// answer with its wake, see `device::take_alerts`.
pub(super) async fn quota_alert(db: &D1Database, req: &Request, user: &Principal) -> Api {
    user.browser()?;
    let sid = hash(&cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?);
    let changed = run(
        db,
        "UPDATE model_quota_push SET pending=0 WHERE session_digest=? AND pending=1",
        &[sid.into()],
    )
    .await?;
    json(json!({"notification":changed==1}))
}
