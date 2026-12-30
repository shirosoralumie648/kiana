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
mod transport;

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
    Deferred(u64),
    NoTarget,
    Temporary,
    Rejected,
}

// Transfer deferred alerts and claim their wake in one D1 batch per subscription.
// Quota is re-evaluated before transfer so a reset window does not alert later.
pub(super) async fn resume_paused_alerts(
    db: &D1Database,
    env: &Env,
    desk: &str,
    at: u64,
) -> Api<Vec<Target>> {
    #[derive(Deserialize)]
    struct Deferred {
        session_digest: String,
        account_id: String,
        trusted: i64,
        paused_quota: i64,
        paused_notice_at: Option<u64>,
        eligible: i64,
        notice_generation: u64,
        quota_generation: u64,
    }
    let rows: Vec<Deferred> = stmt(db, "SELECT p.session_digest,s.account_id,0 AS trusted,p.paused_quota,p.paused_notice_at,p.notice_generation,p.quota_generation,
          CASE WHEN EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=p.session_digest) THEN 1 ELSE 0 END AS eligible
        FROM pm_push p JOIN browser_sessions s ON s.digest=p.session_digest
        WHERE p.desk=?1 AND p.pause_until<=?2 AND p.expires_at>?2 AND s.expires_at>?2
          AND (p.paused_notice_at IS NOT NULL OR p.paused_quota=1)
        UNION ALL SELECT session_digest,account_id,1,paused_quota,paused_notice_at,notice_generation,quota_generation,CASE WHEN quota_opted_at IS NOT NULL THEN 1 ELSE 0 END FROM pm_push_device
        WHERE desk=?1 AND pause_until<=?2 AND expires_at>?2
          AND (paused_notice_at IS NOT NULL OR paused_quota=1)", &[desk.into(),ms(at)])?.all().await?.results()?;
    let mut targets = Vec::new();
    for row in rows {
        let quota = if row.paused_quota != 0 && row.eligible != 0 {
            super::quota::alert_still_active(db, env, &row.account_id, at).await?
        } else {
            false
        };
        let sid = row.session_digest.as_str();
        let cutoff = at.saturating_sub(NOTICE_WAKE_MS);
        let active = i32::from(quota);
        let notice = row.paused_notice_at.map_or(JsValue::NULL, ms);
        let recorded_quota = row.paused_quota;
        let batch = if row.trusted != 0 {
            vec![stmt(db, "UPDATE pm_push_device SET
                notice_at=CASE WHEN paused_notice_at>?3 THEN paused_notice_at ELSE notice_at END,
                quota_pending=max(quota_pending,CASE WHEN paused_quota=1 THEN ?4 ELSE 0 END),
                paused_notice_at=NULL,paused_quota=0,
                inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?5+30000 ELSE inflight_until END,
                inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END
                WHERE session_digest=?1 AND desk=?2 AND pause_until<=?5 AND expires_at>?5
                  AND paused_notice_at IS ?6 AND paused_quota=?7 AND notice_generation=?8 AND quota_generation=?9
                  AND (paused_notice_at>?3 OR (paused_quota=1 AND ?4=1))
                RETURNING session_digest,endpoint,1 AS trusted",
                &[sid.into(),desk.into(),ms(cutoff),active.into(),ms(at),notice.clone(),recorded_quota.into(),ms(row.notice_generation),ms(row.quota_generation)])?]
        } else {
            vec![stmt(db, "INSERT INTO notice_push_pending(session_digest,at_ms)
                SELECT session_digest,paused_notice_at FROM pm_push WHERE session_digest=?1 AND desk=?2
                  AND pause_until<=?5 AND expires_at>?5 AND paused_notice_at>?3
                  AND paused_notice_at IS ?6 AND paused_quota=?7 AND notice_generation=?8 AND quota_generation=?9
                ON CONFLICT(session_digest) DO UPDATE SET at_ms=max(at_ms,excluded.at_ms)",
                &[sid.into(),desk.into(),ms(cutoff),active.into(),ms(at),notice.clone(),recorded_quota.into(),ms(row.notice_generation),ms(row.quota_generation)])?,
                stmt(db, "UPDATE model_quota_push SET pending=1 WHERE session_digest=?1 AND ?4=1
                  AND EXISTS(SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2
                    AND paused_quota=1 AND pause_until<=?5 AND expires_at>?5
                    AND paused_notice_at IS ?6 AND paused_quota=?7 AND notice_generation=?8 AND quota_generation=?9)",
                &[sid.into(),desk.into(),ms(cutoff),active.into(),ms(at),notice.clone(),recorded_quota.into(),ms(row.notice_generation),ms(row.quota_generation)])?,
                stmt(db, "UPDATE pm_push SET paused_notice_at=NULL,paused_quota=0,
                  inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?5+30000 ELSE inflight_until END,
                  inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END
                  WHERE session_digest=?1 AND desk=?2 AND pause_until<=?5 AND expires_at>?5
                    AND paused_notice_at IS ?6 AND paused_quota=?7 AND notice_generation=?8 AND quota_generation=?9
                  AND (paused_notice_at>?3 OR (paused_quota=1 AND ?4=1))
                  RETURNING session_digest,endpoint,0 AS trusted",
                &[sid.into(),desk.into(),ms(cutoff),active.into(),ms(at),notice.clone(),recorded_quota.into(),ms(row.notice_generation),ms(row.quota_generation)])?]
        };
        let result = db.batch(batch).await?;
        if let Some(last) = result.last() {
            targets.extend(last.results::<Target>()?);
        }
        // Drop expired notice and quota that is no longer applicable without waking.
        let table = if row.trusted != 0 {
            "pm_push_device"
        } else {
            "pm_push"
        };
        run(db, &format!("UPDATE {table} SET paused_notice_at=NULL,paused_quota=0
            WHERE session_digest=?1 AND desk=?2 AND pause_until<=?4
              AND paused_notice_at IS ?6 AND paused_quota=?7 AND notice_generation=?8 AND quota_generation=?9
              AND (paused_notice_at IS NULL OR paused_notice_at<=?3) AND (?5=0 OR paused_quota=0)"),
            &[sid.into(),desk.into(),ms(cutoff),ms(at),active.into(),notice,recorded_quota.into(),ms(row.notice_generation),ms(row.quota_generation)]).await?;
    }
    Ok(targets)
}

// Recheck immediately before handing an already selected target to Web Push.
// The final network handoff cannot be recalled, so the worker still checks pause.
async fn defer_selected(
    db: &D1Database,
    target: &Target,
    notice_at: Option<u64>,
) -> Api<Option<u64>> {
    #[derive(Deserialize)]
    struct Paused {
        pause_until: u64,
    }
    let table = if target.trusted != 0 {
        Table::Device
    } else {
        Table::Legacy
    };
    let update = if notice_at.is_some() {
        "paused_notice_at=max(coalesce(paused_notice_at,0),?3)"
    } else {
        "paused_quota=1"
    };
    let sql = format!(
        "UPDATE {} SET {update} WHERE session_digest=?1 AND endpoint=?2
      AND pause_until>?4 AND expires_at>?4 RETURNING pause_until",
        table.name()
    );
    // ?3 is present in both forms, including quota, to keep the binding shape.
    let sql = if notice_at.is_none() {
        sql.replace(
            "paused_quota=1",
            "paused_quota=CASE WHEN ?3>=0 THEN 1 ELSE paused_quota END",
        )
    } else {
        sql
    };
    let row: Option<Paused> = one(
        db,
        &sql,
        &[
            target.session_digest.as_str().into(),
            target.endpoint.as_str().into(),
            ms(notice_at.unwrap_or_default()),
            ms(now()),
        ],
    )
    .await?;
    Ok(row.map(|value| value.pause_until))
}

pub(super) async fn quota_wake(env: &Env, account: &str, raised_at: u64) -> Api<()> {
    let Some(keys) = keys(env) else { return Ok(()) };
    let db = env.d1("DB")?;
    let desk = env
        .durable_object("ACCOUNTS")?
        .id_from_name(account)?
        .to_string();
    // Pending flags and their generations change in the same transaction.
    let stamp = now();
    let result=db.batch(vec![
        stmt(&db, "UPDATE pm_push SET paused_quota=1,quota_generation=quota_generation+1 WHERE desk=?1 AND pause_until>?2 AND expires_at>?2
          AND EXISTS(SELECT 1 FROM browser_sessions s JOIN model_quota_push q ON q.session_digest=s.digest
            WHERE s.digest=pm_push.session_digest AND s.account_id=?3 AND s.expires_at>?2 AND q.opted_at<=?4)",
          &[desk.as_str().into(),ms(stamp),account.into(),ms(raised_at)])?,
        stmt(&db, "UPDATE pm_push_device SET paused_quota=1,quota_generation=quota_generation+1 WHERE desk=?1 AND account_id=?2
          AND pause_until>?3 AND expires_at>?3 AND quota_opted_at<=?4",
          &[desk.as_str().into(),account.into(),ms(stamp),ms(raised_at)])?,
        stmt(&db, "UPDATE pm_push SET quota_generation=quota_generation+1,
          inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?2+30000 ELSE inflight_until END,
          inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END WHERE desk=?1 AND pause_until<=?2 AND expires_at>?2
          AND EXISTS(SELECT 1 FROM browser_sessions s JOIN model_quota_push q ON q.session_digest=s.digest
            WHERE s.digest=pm_push.session_digest AND s.account_id=?3 AND s.expires_at>?2 AND q.opted_at<=?4)",
          &[desk.as_str().into(),ms(stamp),account.into(),ms(raised_at)])?,
        stmt(&db, "UPDATE model_quota_push SET pending=1 WHERE pending=0 AND opted_at<=?1 AND EXISTS (
          SELECT 1 FROM pm_push p JOIN browser_sessions s ON s.digest=p.session_digest
          WHERE p.session_digest=model_quota_push.session_digest AND p.desk=?2 AND s.account_id=?3
            AND p.expires_at>?4 AND s.expires_at>?4 AND p.pause_until<=?4)
          RETURNING session_digest,(SELECT endpoint FROM pm_push WHERE pm_push.session_digest=model_quota_push.session_digest) AS endpoint",
          &[ms(raised_at),desk.as_str().into(),account.into(),ms(stamp)])?,
        stmt(&db, "UPDATE pm_push_device SET quota_generation=quota_generation+1,
          inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?4+30000 ELSE inflight_until END,
          inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END
          WHERE quota_opted_at<=?1 AND desk=?2 AND account_id=?3 AND expires_at>?4 AND pause_until<=?4",
          &[ms(raised_at),desk.as_str().into(),account.into(),ms(stamp)])?,
        stmt(&db, "UPDATE pm_push_device SET quota_pending=1
          WHERE quota_pending=0 AND quota_opted_at<=?1 AND desk=?2 AND account_id=?3 AND expires_at>?4 AND pause_until<=?4
          RETURNING session_digest,endpoint,1 AS trusted",
          &[ms(raised_at),desk.as_str().into(),account.into(),ms(stamp)])?,
    ]).await?;
    let mut targets: Vec<Target> = result.get(3).ok_or(INVALID)?.results()?;
    targets.extend(result.get(5).ok_or(INVALID)?.results::<Target>()?);
    let mut ready = Vec::new();
    for target in targets {
        if endpoint(&target.endpoint, env).is_ok()
            && defer_selected(&db, &target, None).await?.is_none()
        {
            ready.push(target);
        }
    }
    super::relay::schedule_push(env, account).await?;
    deliver::send_ref(&db, &keys, ready).await;
    Ok(())
}

pub(super) async fn notice_wake(
    env: &Env,
    account: &str,
    delivery_id: &str,
    at: u64,
) -> Api<NoticeWake> {
    let Some(keys) = keys(env) else {
        return Ok(NoticeWake::NoTarget);
    };
    let db = env.d1("DB")?;
    #[derive(Deserialize)]
    struct PausedNotice {
        endpoint: String,
        pause_until: u64,
    }
    // Only validated endpoints within this delivery's target limit may own
    // an association. Recheck the exact endpoint inside the write transaction.
    let candidates: Vec<Target>=stmt(&db,"SELECT p.session_digest,p.endpoint,0 AS trusted FROM pm_push p
      JOIN browser_sessions s ON s.digest=p.session_digest WHERE s.account_id=?1 AND s.expires_at>?2 AND p.expires_at>?2
      UNION ALL SELECT session_digest,endpoint,1 FROM pm_push_device WHERE account_id=?1 AND expires_at>?2 LIMIT 1000",
      &[account.into(),ms(now())])?.all().await?.results()?;
    let allowed: Vec<Value>=candidates.into_iter().filter(|target| endpoint(&target.endpoint,env).is_ok()).take(20)
      .map(|target| json!({"sid":target.session_digest,"endpoint":target.endpoint,"trusted":target.trusted})).collect();
    if allowed.is_empty() {
        return Ok(NoticeWake::NoTarget);
    }
    let allowed = kiana_json::stringify_native(&json!(allowed));
    // One transaction prevents a pause transition between recording the event
    // and selecting live targets from losing the alert.
    let stamp = now();
    let result=db.batch(vec![
        stmt(&db, "UPDATE pm_push SET paused_notice_at=max(coalesce(paused_notice_at,0),?1),notice_generation=notice_generation+1
          WHERE pause_until>?2 AND expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=0 AND json_extract(j.value,'$.sid')=pm_push.session_digest AND json_extract(j.value,'$.endpoint')=pm_push.endpoint) AND EXISTS(SELECT 1 FROM browser_sessions s
            WHERE s.digest=pm_push.session_digest AND s.account_id=?3 AND s.expires_at>?2)
          RETURNING endpoint,pause_until", &[ms(at),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "UPDATE pm_push_device SET paused_notice_at=max(coalesce(paused_notice_at,0),?1),notice_generation=notice_generation+1
          WHERE account_id=?3 AND pause_until>?2 AND expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=1 AND json_extract(j.value,'$.sid')=pm_push_device.session_digest AND json_extract(j.value,'$.endpoint')=pm_push_device.endpoint) RETURNING endpoint,pause_until",
          &[ms(at),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "UPDATE pm_push SET notice_generation=notice_generation+1,
            inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?2+30000 ELSE inflight_until END,
            inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END
          WHERE pause_until<=?2 AND expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=0 AND json_extract(j.value,'$.sid')=pm_push.session_digest AND json_extract(j.value,'$.endpoint')=pm_push.endpoint) AND EXISTS(SELECT 1 FROM browser_sessions s
            WHERE s.digest=pm_push.session_digest AND s.account_id=?3 AND s.expires_at>?2)",
          &[ms(at),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "INSERT INTO notice_push_pending(session_digest,at_ms)
          SELECT p.session_digest,?1 FROM pm_push p JOIN browser_sessions s ON s.digest=p.session_digest
          WHERE s.account_id=?3 AND s.expires_at>?2 AND p.expires_at>?2 AND p.pause_until<=?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=0 AND json_extract(j.value,'$.sid')=p.session_digest AND json_extract(j.value,'$.endpoint')=p.endpoint)
          ON CONFLICT(session_digest) DO UPDATE SET at_ms=max(at_ms,excluded.at_ms)",
          &[ms(at),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "UPDATE pm_push_device SET notice_at=max(coalesce(notice_at,0),?1),notice_generation=notice_generation+1,
            inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_until=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN ?2+30000 ELSE inflight_until END,
            inflight_ready=CASE WHEN inflight_id IS NULL THEN 1 ELSE inflight_ready END
          WHERE account_id=?3 AND pause_until<=?2 AND expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=1 AND json_extract(j.value,'$.sid')=pm_push_device.session_digest AND json_extract(j.value,'$.endpoint')=pm_push_device.endpoint)",
          &[ms(at),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "INSERT OR IGNORE INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms)
          SELECT ?1,p.session_digest,0,p.notice_generation,?2 FROM pm_push p JOIN browser_sessions s ON s.digest=p.session_digest
          WHERE s.account_id=?3 AND s.expires_at>?2 AND p.expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=0 AND json_extract(j.value,'$.sid')=p.session_digest AND json_extract(j.value,'$.endpoint')=p.endpoint)",
          &[delivery_id.into(),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "INSERT OR IGNORE INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms)
          SELECT ?1,session_digest,1,notice_generation,?2 FROM pm_push_device WHERE account_id=?3 AND expires_at>?2 AND EXISTS(SELECT 1 FROM json_each(?4) j WHERE json_extract(j.value,'$.trusted')=1 AND json_extract(j.value,'$.sid')=pm_push_device.session_digest AND json_extract(j.value,'$.endpoint')=pm_push_device.endpoint)",
          &[delivery_id.into(),ms(stamp),account.into(),allowed.as_str().into()])?,
        stmt(&db, "SELECT p.session_digest,p.endpoint,0 AS trusted FROM pm_push p
          JOIN browser_sessions s ON s.digest=p.session_digest
          WHERE s.account_id=?1 AND s.expires_at>?2 AND p.expires_at>?2 AND p.pause_until<=?2 AND EXISTS(SELECT 1 FROM json_each(?3) j WHERE json_extract(j.value,'$.trusted')=0 AND json_extract(j.value,'$.sid')=p.session_digest AND json_extract(j.value,'$.endpoint')=p.endpoint)
          UNION ALL SELECT session_digest,endpoint,1 FROM pm_push_device
          WHERE account_id=?1 AND expires_at>?2 AND pause_until<=?2 AND EXISTS(SELECT 1 FROM json_each(?3) j WHERE json_extract(j.value,'$.trusted')=1 AND json_extract(j.value,'$.sid')=pm_push_device.session_digest AND json_extract(j.value,'$.endpoint')=pm_push_device.endpoint)",
          &[account.into(),ms(stamp),allowed.as_str().into()])?,
    ]).await?;
    let mut paused = Vec::new();
    for item in result.iter().take(2) {
        paused.extend(item.results::<PausedNotice>()?);
    }
    let deferred = paused
        .into_iter()
        .filter(|item| endpoint(&item.endpoint, env).is_ok())
        .map(|item| item.pause_until)
        .min();
    if let Err(error) = super::relay::schedule_push(env, account).await {
        // Nothing was sent yet. Release this job for the delivery lease retry.
        run(
            &db,
            "DELETE FROM notice_push_deferred WHERE delivery_id=? AND state='pending'",
            &[delivery_id.into()],
        )
        .await?;
        return Err(error);
    }
    let targets: Vec<Target> = result.get(7).ok_or(INVALID)?.results()?;
    let targets: Vec<_> = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect();
    if targets.is_empty() {
        return Ok(deferred.map_or(NoticeWake::Temporary, NoticeWake::Deferred));
    }
    let outcomes = futures::future::join_all(targets.iter().map(|target| async {
        match defer_selected(&db, target, Some(at)).await {
            Ok(Some(until)) => return NoticeWake::Deferred(until),
            Err(_) => return NoticeWake::Temporary,
            Ok(None) => {}
        }
        let Some(token) = transport::acquire(&db, target).await.ok().flatten() else {
            return NoticeWake::Temporary;
        };
        if !transport::allowed(&db, target).await.unwrap_or(false) {
            let _ = transport::unlock(&db, target, &token).await;
            return NoticeWake::NoTarget;
        }
        let Ok(attempts) = transport::claim(&db, target, now()).await else {
            let _ = transport::unlock(&db, target, &token).await;
            return NoticeWake::Temporary;
        };
        let delivery = wake(&target.endpoint, &keys.secret, &keys.public, &keys.subject).await;
        let _ = transport::finish(&db, attempts, &delivery, now()).await;
        let _ = transport::unlock(&db, target, &token).await;
        let accepted = delivery
            .as_ref()
            .is_ok_and(|status| (200..300).contains(status));
        super::ops::dependency(super::ops::Dependency::Push, accepted);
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
    // Jobs with durable subscription associations remain pending until ACK.
    // Send errors are retried by the per-subscription inflight scheduler.
    if !outcomes.is_empty() || deferred.is_some() {
        Ok(NoticeWake::Deferred(
            deferred.unwrap_or(at.saturating_add(60_000)),
        ))
    } else {
        Ok(NoticeWake::NoTarget)
    }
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
pub(super) const LEGACY_EMPTY_READY_SQL: &str = "UPDATE pm_push SET inflight_ready=0,inflight_until=0,inflight_attempts=0
  WHERE session_digest=?1 AND pause_until<=?3 AND inflight_id IS NULL AND expires_at>?3
    AND EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=?1 AND b.account_id=?2 AND b.expires_at>?3)
    AND event IS NULL AND items='[]' AND test_pending=0 AND pause_summary='{}'
    AND (pause_legacy_summary=0 OR pause_due_retry_at>?3)
    AND (pending='{}' OR (due_at IS NOT NULL AND due_at>?3))
    AND (deferred='[]' OR (deferred_until IS NOT NULL AND deferred_until>?3))
    AND ((paused_items='[]' AND paused_pending='{}') OR pause_retry_at>?3)
    AND (pause_due='{}' OR pause_due_retry_at>?3)
    AND paused_notice_at IS NULL AND paused_quota=0
    AND NOT EXISTS(SELECT 1 FROM notice_push_pending n WHERE n.session_digest=?1 AND n.at_ms>?4)
    AND NOT EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=?1 AND q.pending=1)";

pub(super) async fn quota_alert(db: &D1Database, req: &Request, user: &Principal) -> Api {
    user.browser()?;
    let sid = hash(&cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?);
    let at = now();
    let args = [
        sid.as_str().into(),
        user.account_id.as_str().into(),
        ms(at),
        ms(at.saturating_sub(NOTICE_WAKE_MS)),
    ];
    let result = db
        .batch(vec![
            stmt(
                db,
                "UPDATE model_quota_push SET pending=0 WHERE session_digest=?1 AND pending=1
          AND EXISTS(SELECT 1 FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
            WHERE p.session_digest=?1 AND b.account_id=?2 AND b.expires_at>?3 AND p.expires_at>?3
              AND p.pause_until<=?3 AND p.inflight_id IS NULL) AND ?4>=0 RETURNING session_digest",
                &args,
            )?,
            stmt(db, LEGACY_EMPTY_READY_SQL, &args)?,
        ])
        .await?;
    let changed = result.first().ok_or(INVALID)?.results::<Value>()?.len() == 1;
    json(json!({"notification":changed}))
}

/// Change workspace filters under the account object's PM lock, then make
/// paused queues eligible for re-evaluation against the new preferences.
pub(super) async fn save_filters_locked(
    db: &D1Database,
    desk: &str,
    account: &str,
    value: Value,
) -> Api<()> {
    let filters: filter::Filters = serde_json::from_value(value).map_err(|_| INVALID)?;
    filter::save(db, desk, account, filters).await?;
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET pause_retry_at=0,pause_due_retry_at=0 WHERE desk=?",
            table.name()
        );
        run(db, &sql, &[desk.into()]).await?;
    }
    Ok(())
}
