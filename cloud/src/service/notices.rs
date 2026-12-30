//! Account-scoped notification preferences, inbox, and delivery scheduling.
mod delivery;
mod emails;
mod mail;

pub(super) use delivery::sweep;

use crate::domain::{digest, valid_id};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::{D1Database, Env, Method, Request, Response};

use super::auth::{self, Principal};
use super::db::{ms, one, rate, run, stmt};
use super::http::*;

const CATEGORIES: [&str; 5] = ["action", "billing", "security", "progress", "product"];

pub(super) async fn route(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api {
    user.browser()?;
    if req.headers().get("Sec-Fetch-Site")?.as_deref() == Some("cross-site")
        || req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|id| id != user.account_id)
        || (req.method() != Method::Get && !is_same_origin(req, origin)?)
    {
        return Err(DENIED);
    }
    let account = user.account_id.as_str();
    match (req.method(), req.path().as_str()) {
        (Method::Get, "/api/notices") => list(req, db, account).await,
        (Method::Get, "/api/notices/settings") => settings(db, env, account).await,
        (Method::Put, "/api/notices/settings") => save_settings(req, db, account).await,
        (Method::Post, "/api/notices/read") => read(req, db, account).await,
        (Method::Post, "/api/notices/wake") => acknowledge_wake(req, db, account).await,
        (Method::Post, "/api/notices/emails/verify") => emails::verify(req, db, account).await,
        (Method::Post, "/api/notices/emails" | "/api/notices/emails/resend") => {
            auth::require_recent(req, db, user).await?;
            emails::send_verification(req, env, db, account, origin).await
        }
        (Method::Put | Method::Delete, "/api/notices/emails") => {
            auth::require_recent(req, db, user).await?;
            emails::edit(req, db, account).await
        }
        _ => Err(NOT_FOUND),
    }
}

async fn acknowledge_wake(req: &Request, db: &D1Database, account: &str) -> Api {
    let session = digest(&cookie(req, auth::COOKIE)?.ok_or(UNAUTHORIZED)?);
    let at = now();
    let args = [
        session.as_str().into(),
        account.into(),
        ms(at),
        ms(at.saturating_sub(super::push::NOTICE_WAKE_MS)),
    ];
    // The association and the pending wake are consumed in one transaction,
    // so a later event keeps its own generation and cannot be acknowledged here.
    let result=db.batch(vec![
        stmt(db,"UPDATE notice_push_deferred SET state='acknowledged'
          WHERE session_digest=?1 AND trusted=0 AND state='pending' AND generation<=
            (SELECT p.notice_generation FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
             WHERE p.session_digest=?1 AND b.account_id=?2 AND b.expires_at>?3 AND p.expires_at>?3
               AND p.pause_until<=?3 AND p.inflight_id IS NULL)
          AND EXISTS(SELECT 1 FROM notice_push_pending n WHERE n.session_digest=?1 AND n.at_ms>?4)",&args)?,
        stmt(db,"UPDATE notice_delivery SET state='sent',last_result='accepted',updated_at=?3,lease_until=0
          WHERE state='pending' AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id
            AND d.session_digest=?1 AND d.trusted=0 AND d.state='acknowledged')
          AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='pending')
          AND EXISTS(SELECT 1 FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
            WHERE p.session_digest=?1 AND b.account_id=?2 AND b.expires_at>?3 AND p.expires_at>?3
              AND p.pause_until<=?3 AND p.inflight_id IS NULL) AND ?4>=0",&args)?,
        stmt(db,"DELETE FROM notice_push_pending WHERE session_digest=?1
          AND EXISTS(SELECT 1 FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
            WHERE p.session_digest=?1 AND b.account_id=?2 AND b.expires_at>?3 AND p.expires_at>?3
              AND p.pause_until<=?3 AND p.inflight_id IS NULL) AND ?4>=0 RETURNING at_ms",&args)?,
        stmt(db,super::push::LEGACY_EMPTY_READY_SQL,&args)?,
    ]).await?;
    let found = result
        .get(2)
        .ok_or(INVALID)?
        .results::<Value>()?
        .into_iter()
        .next();
    let pending = found
        .and_then(|row| row["at_ms"].as_u64())
        .is_some_and(|stamp| at.saturating_sub(stamp) < super::push::NOTICE_WAKE_MS);
    json(json!({"notification":pending}))
}

async fn list(req: &Request, db: &D1Database, account: &str) -> Api {
    let url = req.url()?;
    let category = query(&url, "category").unwrap_or_default();
    if !category.is_empty() && !CATEGORIES.contains(&category.as_str()) {
        return Err(INVALID);
    }
    let before = query(&url, "before")
        .map(|v| v.parse::<u64>().map_err(|_| INVALID))
        .transpose()?
        .unwrap_or(9_007_199_254_740_991);
    let mut rows = stmt(
        db,
        "SELECT id,category,kind,at_ms AS at,read_at AS readAt
        FROM notice_events WHERE account_id=?1 AND in_inbox=1 AND id<?2 AND (?3='' OR category=?3)
        ORDER BY id DESC LIMIT 51",
        &[account.into(), ms(before), category.into()],
    )?
    .all()
    .await?
    .results::<Value>()?;
    let more = rows.len() > 50;
    rows.truncate(50);
    let next = if more {
        rows.last().and_then(|r| r["id"].as_u64())
    } else {
        None
    };
    json(json!({"items":rows,"before":next}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    id: u64,
}

async fn read(req: &mut Request, db: &D1Database, account: &str) -> Api {
    let input: Read = body(req, 128).await?;
    let found: Option<Value> = one(
        db,
        "UPDATE notice_events SET read_at=coalesce(read_at,?3)
        WHERE account_id=?1 AND id=?2 AND in_inbox=1 RETURNING id",
        &[account.into(), ms(input.id), ms(now())],
    )
    .await?;
    found.ok_or(NOT_FOUND)?;
    Ok(Response::empty()?.with_status(204))
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Settings {
    Channels {
        category: String,
        inbox: bool,
        email: bool,
        push: bool,
    },
    UnreadProgressEmail {
        unread_progress_email: bool,
    },
    Quiet {
        start: Option<i32>,
        end: Option<i32>,
        offset: i32,
        mode: Option<String>,
        timezone: Option<String>,
    },
}

async fn settings(db: &D1Database, env: &Env, account: &str) -> Api {
    let preferences = stmt(
        db,
        "SELECT category,inbox,email,push FROM notice_preferences WHERE account_id=?",
        &[account.into()],
    )?
    .all()
    .await?
    .results::<Value>()?;
    let emails = stmt(
        db,
        "SELECT id,address,billing,verified_at AS verifiedAt,blocked_reason AS blockedReason
        FROM notice_emails WHERE account_id=? ORDER BY created_at,id",
        &[account.into()],
    )?
    .all()
    .await?
    .results::<Value>()?;
    let mut quiet = one::<Value>(
        db,
        "SELECT start_minute AS start,end_minute AS end,offset_minute AS offset,timezone
        FROM notice_quiet WHERE account_id=?",
        &[account.into()],
    )
    .await?;
    if let Some(q) = quiet.as_mut() {
        let at = now();
        if let (Some(start), Some(end)) = (q["start"].as_u64(), q["end"].as_u64()) {
            let next = if let Some(zone) = q["timezone"].as_str() {
                zone.parse()
                    .ok()
                    .and_then(|zone| {
                        crate::notice_quiet::intervals(at, zone, start as u32, end as u32)
                    })
                    .map(|(_, a, b)| (a, b))
            } else {
                q["offset"].as_i64().map(|offset| {
                    let minute = ((at / 60_000) as i64 + offset).rem_euclid(1440);
                    let next = |target: u64| {
                        let mut delta = (target as i64 - minute).rem_euclid(1440) as u64;
                        if delta == 0 {
                            delta = 1440;
                        }
                        at - at % 60_000 + delta * 60_000
                    };
                    (next(start), next(end))
                })
            };
            if let Some((start, end)) = next {
                q["nextStart"] = json!(start);
                q["nextEnd"] = json!(end);
            } else {
                q["timeError"] = json!(true);
            }
        }
    }
    let unread = one::<Value>(
        db,
        "SELECT progress_email AS enabled FROM notice_unread_option WHERE account_id=?",
        &[account.into()],
    )
    .await?;
    let delivery = stmt(
        db,
        "SELECT category,channel,state,CASE WHEN skipped_read=1 THEN 'already_read' ELSE last_result END AS result,updated_at AS at
        FROM notice_delivery WHERE account_id=? AND updated_at IS NOT NULL
        ORDER BY updated_at DESC,id LIMIT 20",
        &[account.into()],
    )?
    .all()
    .await?
    .results::<Value>()?;
    json(
        json!({"categories":CATEGORIES,"preferences":preferences,"emails":emails,"quiet":quiet,
        "mailEnabled":mail::client(env).is_some(),"unreadProgressEmail":unread.is_some_and(|v| v["enabled"].as_u64()==Some(1)),"delivery":delivery}),
    )
}

async fn save_settings(req: &mut Request, db: &D1Database, account: &str) -> Api {
    match body(req, 512).await? {
        Settings::Channels {
            category,
            inbox,
            email,
            push,
        } => {
            if !CATEGORIES.contains(&category.as_str())
                || (matches!(category.as_str(), "security" | "billing") && !inbox)
            {
                return Err(INVALID);
            }
            run(db,"INSERT INTO notice_preferences VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(account_id,category) DO UPDATE SET inbox=excluded.inbox,email=excluded.email,push=excluded.push",
                &[account.into(),category.into(),ms(u64::from(inbox)),ms(u64::from(email)),ms(u64::from(push))]).await?;
        }
        Settings::UnreadProgressEmail {
            unread_progress_email,
        } => {
            run(db, "INSERT INTO notice_unread_option(account_id,progress_email) VALUES(?1,?2) ON CONFLICT(account_id) DO UPDATE SET progress_email=excluded.progress_email", &[account.into(),ms(u64::from(unread_progress_email))]).await?;
        }
        Settings::Quiet {
            start,
            end,
            offset,
            mode,
            timezone,
        } => {
            if !matches!(mode.as_deref(), None | Some("fixed") | Some("local"))
                || (mode.as_deref() == Some("local")
                    && !timezone
                        .as_deref()
                        .is_some_and(|z| z.parse::<chrono_tz::Tz>().is_ok()))
                || (mode.as_deref() != Some("local") && timezone.is_some())
            {
                return Err(INVALID);
            }
            if !(-840..=840).contains(&offset)
                || !match (start, end) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        (0..1440).contains(&a) && (0..1440).contains(&b) && a != b
                    }
                    _ => false,
                }
            {
                return Err(INVALID);
            }
            use wasm_bindgen::JsValue;
            let at = now();
            // A change and the restoration of quiet-delayed deadlines must be
            // one transaction. Active leases are retained; a stale postpone
            // checks the revision before it can write a new deadline.
            let saved = db.batch(vec![
                stmt(db, "INSERT INTO notice_quiet(account_id,start_minute,end_minute,offset_minute,timezone,revision)
                    VALUES(?1,?2,?3,?4,?5,1)
                    ON CONFLICT(account_id) DO UPDATE SET start_minute=excluded.start_minute,
                    end_minute=excluded.end_minute,offset_minute=excluded.offset_minute,
                    timezone=CASE WHEN ?6=0 THEN notice_quiet.timezone ELSE excluded.timezone END,
                    revision=notice_quiet.revision+1
                    WHERE ?6<>0 OR notice_quiet.timezone IS NULL RETURNING revision",
                    &[account.into(), start.map_or(JsValue::NULL, Into::into), end.map_or(JsValue::NULL, Into::into),
                      offset.into(), timezone.as_deref().map_or(JsValue::NULL, Into::into),
                      i32::from(mode.is_some()).into()])?,
                stmt(db, "UPDATE notice_delivery SET due_at=max(quiet_original_due,?2),quiet_original_due=NULL
                    WHERE account_id=?1 AND state='pending' AND quiet_original_due IS NOT NULL
                      AND closed_at>?3 AND (?4<>0 OR NOT EXISTS
                        (SELECT 1 FROM notice_quiet WHERE account_id=?1 AND timezone IS NOT NULL))",
                    &[account.into(),ms(at),ms(at.saturating_sub(2*86_400_000)),i32::from(mode.is_some()).into()])?,
                stmt(db, "UPDATE notice_unread_batch SET due_at=max(quiet_original_due,?2),quiet_original_due=NULL
                    WHERE account_id=?1 AND state='pending' AND quiet_original_due IS NOT NULL
                      AND (?3<>0 OR NOT EXISTS(SELECT 1 FROM notice_quiet WHERE account_id=?1 AND timezone IS NOT NULL))",
                    &[account.into(),ms(at),i32::from(mode.is_some()).into()])?,
            ]).await?;
            if saved.first().ok_or(INVALID)?.results::<Value>()?.is_empty() {
                return Err(Fault(409, "quiet_settings_client_outdated"));
            }
        }
    }
    Ok(Response::empty()?.with_status(204))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    account: String,
    kind: String,
    event: String,
}

pub(super) async fn ingest(req: &mut Request, env: &Env, db: &D1Database) -> Api {
    authenticate_hook(req, env, "KIANA_NOTICE_EVENT_TOKEN")?;
    let event: Event = body(req, 512).await?;
    let category = match event.kind.as_str() {
        "invitation" => "action",
        "billing_due" | "balance_low" => "billing",
        "task_progress" => "progress",
        "product_announcement" => "product",
        _ => return Err(INVALID),
    };
    if !valid_id(&event.account)
        || event.event.is_empty()
        || event.event.len() > 80
        || !event
            .event
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(INVALID);
    }
    // Source identifiers are hashed before storage. Neither a provider payload
    // nor a recipient address is accepted in this endpoint.
    let source = format!("hook_{}", digest(&event.event));
    run(db,"INSERT OR IGNORE INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
        SELECT a.id,?2,?3,?4,?5,coalesce(p.inbox,1) FROM accounts a
        LEFT JOIN notice_preferences p ON p.account_id=a.id AND p.category=?2
        WHERE a.id=?1 AND NOT EXISTS(SELECT 1 FROM account_deletions d WHERE d.account_id=a.id AND d.started_at IS NOT NULL)",
        &[event.account.into(),category.into(),event.kind.into(),source.into(),ms(now())]).await?;
    Ok(Response::empty()?.with_status(204))
}

fn authenticate_hook(req: &Request, env: &Env, secret: &str) -> Api<()> {
    let configured = env.secret(secret).map_err(|_| NOT_FOUND)?.to_string();
    let seen = req
        .headers()
        .get("X-Kiana-Notice-Token")?
        .ok_or(NOT_FOUND)?;
    if !(32..=512).contains(&configured.len())
        || seen.len() > 512
        || digest(&configured)
            .bytes()
            .zip(digest(&seen).bytes())
            .fold(0, |acc, (a, b)| acc | (a ^ b))
            != 0
    {
        return Err(NOT_FOUND);
    }
    Ok(())
}

pub(super) use mail::callback;
