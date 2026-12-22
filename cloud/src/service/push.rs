//! Opt-in, payload-free Web Push. A subscription belongs to one browser
//! session. D1 deletes it with that session. The Worker authenticates each
//! wake, then the service worker fetches only the latest event category.
pub(super) mod digest;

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
#[serde(untagged, deny_unknown_fields)]
enum Change {
    Subscription { endpoint: Value },
    Preference { preference: digest::Preference },
}

#[derive(Deserialize)]
struct Status {
    event: Option<String>,
    revision: i64,
    combine: i64,
    hold_until: u64,
    delivered_count: u64,
    urgent: Option<String>,
    urgent_until: u64,
    ticket_hint: Option<String>,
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
            match change {
                Change::Preference { preference } => {
                    digest::preference(&db, env, &sid, &desk, preference).await?;
                }
                Change::Subscription {
                    endpoint: Value::String(raw),
                } => {
                    if keys.is_none() {
                        return Err(Fault(503, "push_not_configured"));
                    }
                    let url = endpoint(&raw, env)?;
                    // Repeated registration of the same subscription is harmless.
                    // A device cannot read another device's endpoint.
                    let changed=run(&db,"INSERT INTO pm_push(session_digest,desk,endpoint,expires_at)
                   SELECT ?,?,?,? WHERE (SELECT count(*) FROM pm_push WHERE desk=? AND expires_at>? AND session_digest!=?)<8
                   ON CONFLICT(session_digest) DO UPDATE SET endpoint=excluded.endpoint
                   ON CONFLICT(endpoint) DO UPDATE SET session_digest=excluded.session_digest,
                        desk=excluded.desk,expires_at=excluded.expires_at,event=NULL,revision=0,
                        combine=0,hold_until=0,pending='{}',due_at=NULL,delivered_count=0,urgent=NULL,urgent_until=0,ticket_hint=NULL",
                   &[sid.as_str().into(),desk.as_str().into(),url.into(),ms(user.expires_at),desk.as_str().into(),ms(now()),sid.as_str().into()])
                   .await?;
                    if changed == 0 {
                        return Err(LIMIT);
                    }
                }
                Change::Subscription {
                    endpoint: Value::Null,
                } => {
                    run(
                        &db,
                        "DELETE FROM pm_push WHERE session_digest=?",
                        &[sid.as_str().into()],
                    )
                    .await?;
                }
                _ => return Err(INVALID),
            }
        }
        Method::Get => {}
        _ => return Err(NOT_FOUND),
    }
    let item: Option<Status> = one(
        &db,
        "SELECT event,revision,combine,hold_until,delivered_count,urgent,urgent_until,ticket_hint FROM pm_push WHERE session_digest=? AND desk=? AND expires_at>?",
        &[sid.into(), desk.into(), ms(now())],
    )
    .await?;
    json(
        json!({"publicKey":keys.map(|k|k.public),"enabled":item.is_some(),
        "event":item.as_ref().and_then(|s|s.event.as_deref()),
        "combine":item.as_ref().is_some_and(|s|s.combine!=0),
        "holdUntil":item.as_ref().map(|s|s.hold_until),
        "deliveryCount":item.as_ref().map(|s|s.delivered_count),
        "urgent":item.as_ref().filter(|s|s.urgent_until>now()).and_then(|s|s.urgent.as_deref()),
        "ticketId":item.as_ref().and_then(|s|s.ticket_hint.as_deref()),
        "revision":item.map(|s|s.revision)}),
    )
}

/// Collect independent accepted tasks even if the revision also has an approval.
fn signals(before: &Desk, after: &Desk) -> (Option<&'static str>, Value) {
    let mut urgent = None;
    let mut accepted = serde_json::Map::new();
    for task in &after.tickets {
        let old = before.ticket(&task.task_id);
        if task
            .approvals
            .iter()
            .any(|card| old.is_none_or(|t| !t.approvals.contains(card)))
        {
            urgent = Some("approval");
        }
        if old.is_some_and(|t| t.state == task.state) {
            continue;
        }
        match task.state {
            State::Accepted => {
                accepted.insert(digest(&task.task_id), Value::Bool(true));
            }
            State::NeedsReview | State::Failed => {
                urgent.get_or_insert("review");
            }
            _ => {}
        }
    }
    (urgent, Value::Object(accepted))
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
            let delivery = wake(&t.endpoint, &keys.secret, &keys.public, &keys.subject).await;
            super::ops::dependency(
                super::ops::Dependency::Push,
                delivery
                    .as_ref()
                    .is_ok_and(|status| (200..300).contains(status)),
            );
            if matches!(delivery, Ok(404 | 410)) {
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
    let targets: Vec<Target> = stmt(&db, "UPDATE model_quota_push SET pending=1
        WHERE pending=0 AND opted_at<=?1 AND EXISTS (
            SELECT 1 FROM pm_push JOIN browser_sessions ON browser_sessions.digest=pm_push.session_digest
            WHERE pm_push.session_digest=model_quota_push.session_digest
              AND pm_push.desk=?2 AND browser_sessions.account_id=?3
              AND pm_push.expires_at>?4 AND browser_sessions.expires_at>?5
        ) RETURNING session_digest,(SELECT endpoint FROM pm_push
            WHERE pm_push.session_digest=model_quota_push.session_digest) AS endpoint",
        &[ms(raised_at),desk.into(),account.into(),ms(now()),ms(now())])?
        .all().await?.results()?;
    let targets = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect();
    send(db, keys, targets).await;
    Ok(())
}

pub(super) async fn notice_wake(env: &Env, account: &str, at: u64) -> Api<NoticeWake> {
    let Some(keys) = keys(env) else {
        return Ok(NoticeWake::NoTarget);
    };
    let db = env.d1("DB")?;
    let targets: Vec<Target> = stmt(
        &db,
        "SELECT p.session_digest,p.endpoint FROM pm_push p
        JOIN browser_sessions s ON s.digest=p.session_digest
        WHERE s.account_id=?1 AND s.expires_at>?2 AND p.expires_at>?2 LIMIT 20",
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
            stmt(
                &db,
                "INSERT INTO notice_push_pending(session_digest,at_ms)
        SELECT ?1,?2 WHERE EXISTS(SELECT 1 FROM pm_push WHERE session_digest=?1)
        ON CONFLICT(session_digest) DO UPDATE SET at_ms=max(at_ms,excluded.at_ms)",
                &[target.session_digest.as_str().into(), ms(at)],
            )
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
            let _ = run(
                &db,
                "DELETE FROM notice_push_pending WHERE session_digest=?1 AND at_ms=?2",
                &[target.session_digest.as_str().into(), ms(at)],
            )
            .await;
        }
        match delivery {
            Ok(200..=299) => NoticeWake::Sent,
            Ok(404 | 410) => {
                let _ = run(
                    &db,
                    "DELETE FROM pm_push WHERE session_digest=? AND endpoint=?",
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
    let sid = digest(&cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?);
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
            let inserted = run(&db,"INSERT OR IGNORE INTO model_quota_push(session_digest,opted_at)
                SELECT p.session_digest,? FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
                WHERE p.session_digest=? AND b.account_id=? AND p.expires_at>? AND b.expires_at>?",
                &[ms(now()),sid.as_str().into(),user.account_id.as_str().into(),ms(now()),ms(now())]).await?;
            if inserted == 0 && !quota_push_enabled(&db, &sid).await? {
                return Err(Fault(409, "push_subscription_required"));
            }
        } else {
            run(
                &db,
                "DELETE FROM model_quota_push WHERE session_digest=?",
                &[sid.as_str().into()],
            )
            .await?;
        }
    }
    json(json!({"enabled":quota_push_enabled(&db,&sid).await?,"configured":keys(env).is_some()}))
}

async fn quota_push_enabled(db: &D1Database, sid: &str) -> Api<bool> {
    let row: Option<Value> = one(
        db,
        "SELECT 1 AS enabled FROM model_quota_push WHERE session_digest=?",
        &[sid.into()],
    )
    .await?;
    Ok(row.is_some())
}

pub(super) async fn quota_alert(db: &D1Database, req: &Request, user: &Principal) -> Api {
    user.browser()?;
    let sid = digest(&cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?);
    let changed = run(
        db,
        "UPDATE model_quota_push SET pending=0 WHERE session_digest=? AND pending=1",
        &[sid.into()],
    )
    .await?;
    json(json!({"notification":changed==1}))
}

pub(super) async fn notify(
    state: &worker::State,
    env: &Env,
    before: &Desk,
    after: &Desk,
) -> Api<()> {
    let (urgent, ids) = signals(before, after);
    let count = ids.as_object().map_or(0, |ids| ids.len()) as u64;
    // A completed approval must stop taking priority over later deliveries.
    // An unrelated delivery, however, cannot dismiss an outstanding request.
    let waiting = |desk: &Desk| desk.tickets.iter().any(|t| !t.approvals.is_empty());
    let reviewing = |desk: &Desk| {
        desk.tickets
            .iter()
            .any(|t| matches!(t.state, State::NeedsReview | State::Failed))
    };
    let resolved = urgent.is_none()
        && ((waiting(before) && !waiting(after)) || (reviewing(before) && !reviewing(after)));
    if !resolved && urgent.is_none() && count == 0 {
        return Ok(());
    }
    let Some(keys) = keys(env) else { return Ok(()) };
    let db = env.d1("DB")?;
    let desk = state.id().to_string();
    if resolved {
        run(
            &db,
            "UPDATE pm_push SET event=CASE WHEN event=urgent THEN NULL ELSE event END,
            urgent=NULL,urgent_until=0 WHERE desk=? AND revision<?
            AND ((urgent='approval' AND ?=0) OR (urgent='review' AND ?=0))",
            &[
                desk.as_str().into(),
                ms(after.revision),
                ms(u64::from(waiting(after))),
                ms(u64::from(reviewing(after))),
            ],
        )
        .await?;
        if count == 0 {
            return Ok(());
        }
    }
    if count != 0 {
        let result = digest::queue(state, env, &db, &desk, after, &ids, urgent.is_some()).await;
        // A digest failure must never suppress an approval in the same revision.
        if urgent.is_none() {
            result?;
        }
    }
    let at = now();
    let update = if let Some(event) = urgent {
        // A pending normal batch must not hide an urgent item. Preserve the
        // urgent category for the full push TTL even if the batch fires next.
        stmt(
            &db,
            "UPDATE pm_push SET event=?,urgent=?,urgent_until=?,revision=?,delivered_count=0
             WHERE desk=? AND expires_at>? AND revision<?
             RETURNING endpoint,session_digest",
            &[
                event.into(),
                event.into(),
                ms(at + 120_000),
                ms(after.revision),
                desk.as_str().into(),
                ms(at),
                ms(after.revision),
            ],
        )?
    } else {
        stmt(
            &db,
            "UPDATE pm_push SET event='accepted',revision=?,delivered_count=?
             WHERE desk=? AND expires_at>? AND revision<? AND combine=0 AND hold_until<=?
             RETURNING endpoint,session_digest",
            &[
                ms(after.revision),
                ms(count),
                desk.as_str().into(),
                ms(at),
                ms(after.revision),
                ms(at),
            ],
        )?
    };
    let targets = update.all().await?.results::<Target>()?;
    if !targets.is_empty() {
        let ticket = after.tickets.iter().rev().find(|ticket| {
            let previous = before.ticket(&ticket.task_id);
            previous
                .is_none_or(|past| past.state != ticket.state || past.approvals != ticket.approvals)
                && (matches!(
                    ticket.state,
                    State::Accepted | State::NeedsReview | State::Failed
                ) || !ticket.approvals.is_empty())
        });
        for target in &targets {
            let hint = ticket
                .map(|ticket| ticket.task_id.as_str())
                .map_or(JsValue::NULL, Into::into);
            let _ = run(
                &db,
                "UPDATE pm_push SET ticket_hint=? WHERE session_digest=? AND endpoint=?",
                &[
                    hint,
                    target.session_digest.as_str().into(),
                    target.endpoint.as_str().into(),
                ],
            )
            .await;
        }
    }
    deliver(state, env, db, keys, targets);
    Ok(())
}

fn deliver(state: &worker::State, env: &Env, db: D1Database, keys: Keys, targets: Vec<Target>) {
    let safe = targets
        .into_iter()
        .filter(|t| endpoint(&t.endpoint, env).is_ok())
        .collect::<Vec<_>>();
    if !safe.is_empty() {
        state.wait_until(send(db, keys, safe));
    }
}
