//! Only an enrolled device may advertise its local project aliases.
//! Directory paths and host credentials do not cross the relay boundary.
use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::{D1Database, Env, Request, Response};

use super::auth::Principal;
use super::db::{ms, one, run, stmt};
use super::http::*;
use super::relay;
use crate::domain::{Ceiling, safe_label, valid_id};

#[derive(Deserialize, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub os: String,
    pub ceiling: String,
    pub expires_at: u64,
}

pub async fn rows(db: &D1Database, account: &str) -> Api<Vec<Device>> {
    let query=stmt(db,"SELECT id,name,os,ceiling,expires_at FROM devices
        WHERE account_id=? AND revoked_at IS NULL AND persistent=1 AND expires_at>? ORDER BY enrolled_at,id",
        &[account.into(),ms(now())])?;
    Ok(query.all().await?.results::<Device>()?)
}

pub async fn list(env: &Env, db: &D1Database, account: &Principal) -> Api {
    let devices = rows(db, &account.account_id).await?;
    let online: Vec<String> = relay::internal(env, account, "/online", None)
        .await?
        .json()
        .await?;
    let mut items = Vec::new();
    for d in devices {
        let ceiling: Ceiling = serde_json::from_str(&d.ceiling)?;
        let ready = ceiling.ready != Some(false);
        items.push(
            json!({"id":d.id,"name":d.name,"os":d.os,"online":online.contains(&d.id),
            "ceiling":ceiling,"expiresAt":d.expires_at,"ready":ready,
            "readyReason":ceiling.reason.as_deref().and_then(kiana_pm_core::reasons::label)}),
        );
    }
    json(json!({"devices":items}))
}

pub async fn update(req: &mut Request, db: &D1Database, account: &Principal) -> Api {
    let device = account.device_id.as_deref().ok_or(DENIED)?;
    let ceiling = body::<Ceiling>(req, 32 * 1024).await?;
    if !ceiling.valid() {
        return Err(INVALID);
    }
    let data = kiana_json::js_object::stringify(&serde_json::to_value(&ceiling)?);
    let changed = run(
        db,
        "UPDATE devices SET ceiling=? WHERE id=? AND account_id=? AND persistent=1
        AND revoked_at IS NULL AND expires_at>?",
        &[
            data.into(),
            device.into(),
            account.account_id.as_str().into(),
            ms(now()),
        ],
    )
    .await?;
    if changed != 1 {
        return Err(UNAUTHORIZED);
    }
    json(json!({"ceiling":ceiling}))
}

pub async fn revoke(env: &Env, db: &D1Database, account: &Principal, id: &str) -> Api {
    if !valid_id(id) {
        return Err(INVALID);
    }
    let updated = one::<serde_json::Value>(
        db,
        "UPDATE devices SET revoked_at=COALESCE(revoked_at,?) WHERE id=? AND account_id=? RETURNING id",
        &[ms(now()), id.into(), account.account_id.as_str().into()],
    )
    .await?;
    if updated.is_none() {
        return Err(NOT_FOUND);
    }
    let closed = relay::internal(env, account, &format!("/revoke/{id}"), None).await?;
    if closed.status_code() != 204 {
        return Err(Fault(503, "relay_unavailable"));
    }
    Ok(Response::empty()?.with_status(204))
}

const DAY: u64 = 86_400_000;
pub(super) const SEEN_INTERVAL: u64 = 300_000;

#[derive(Deserialize)]
struct HistoryDevice {
    id: String,
    name: String,
    os: String,
    ceiling: String,
    expires_at: u64,
    enrolled_at: u64,
    last_seen_at: Option<u64>,
    revoked_at: Option<u64>,
}

const DEVICE_FIELDS: &str = "id,name,os,ceiling,expires_at,enrolled_at,last_seen_at,revoked_at";

fn presentation(row: HistoryDevice, online: bool, at: u64) -> Api<serde_json::Value> {
    let ceiling: Ceiling = serde_json::from_str(&row.ceiling)?;
    let status = if row.revoked_at.is_some() {
        "revoked"
    } else if row.expires_at <= at {
        "expired"
    } else {
        "active"
    };
    let online = status == "active" && online;
    let ready = ceiling.ready != Some(false);
    Ok(json!({
        "id":row.id,"name":row.name,"os":row.os,"ceiling":ceiling,
        "online":online,"status":status,"enrolledAt":row.enrolled_at,"expiresAt":row.expires_at,
        "lastSeenAt":row.last_seen_at,"revokedAt":row.revoked_at,
        "expiresSoon":status == "active" && row.expires_at.saturating_sub(at) <= 14*DAY,
        "ready":ready,
        "readyReason":ceiling.reason.as_deref().and_then(kiana_pm_core::reasons::label),
        "canAccept":online && ready && !ceiling.projects.is_empty() && !ceiling.capabilities.is_empty()
    }))
}

pub async fn history(env: &Env, db: &D1Database, account: &Principal) -> Api {
    account.browser()?;
    let at = now();
    let sql = format!(
        "SELECT {DEVICE_FIELDS} FROM devices WHERE account_id=? AND persistent=1
         AND coalesce(revoked_at,expires_at)>? ORDER BY enrolled_at DESC,id"
    );
    let rows = stmt(
        db,
        &sql,
        &[
            account.account_id.as_str().into(),
            ms(at.saturating_sub(90 * DAY)),
        ],
    )?
    .all()
    .await?
    .results::<HistoryDevice>()?;
    let online: Vec<String> = relay::internal(env, account, "/online", None)
        .await?
        .json()
        .await?;
    let devices = rows
        .into_iter()
        .map(|row| {
            let connected = online.contains(&row.id);
            presentation(row, connected, at)
        })
        .collect::<Api<Vec<_>>>()?;
    json(json!({"devices":devices}))
}

pub async fn detail(env: &Env, db: &D1Database, account: &Principal, id: &str) -> Api {
    account.browser()?;
    if !valid_id(id) {
        return Err(NOT_FOUND);
    }
    let at = now();
    let sql = format!(
        "SELECT {DEVICE_FIELDS} FROM devices WHERE account_id=? AND id=? AND persistent=1
         AND coalesce(revoked_at,expires_at)>?"
    );
    let row = one(
        db,
        &sql,
        &[
            account.account_id.as_str().into(),
            id.into(),
            ms(at.saturating_sub(90 * DAY)),
        ],
    )
    .await?
    .ok_or(NOT_FOUND)?;
    let online: Vec<String> = relay::internal(env, account, "/online", None)
        .await?
        .json()
        .await?;
    let jobs: Vec<serde_json::Value> =
        relay::internal(env, account, &format!("/device-jobs/{id}"), None)
            .await?
            .json()
            .await?;
    json(json!({"device":presentation(row, online.iter().any(|value|value==id), at)?, "jobs":jobs}))
}

pub async fn rename(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    account: &Principal,
    id: &str,
) -> Api {
    account.browser()?;
    if !valid_id(id) {
        return Err(NOT_FOUND);
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Rename {
        name: String,
    }
    let Rename { name } = body(req, 1024).await?;
    if !safe_label(&name, 64) {
        return Err(INVALID);
    }
    let changed = run(
        db,
        "UPDATE devices SET name=? WHERE account_id=? AND id=? AND persistent=1
        AND revoked_at IS NULL AND expires_at>?",
        &[
            name.as_str().into(),
            account.account_id.as_str().into(),
            id.into(),
            ms(now()),
        ],
    )
    .await?;
    if changed != 1 {
        return Err(NOT_FOUND);
    }
    let _ = relay::internal(env, account, "/pm/devices", None).await;
    json(json!({"id":id,"name":name}))
}

pub async fn seen(db: &D1Database, id: &str, at: u64) -> Api<()> {
    run(
        db,
        "UPDATE devices SET last_seen_at=? WHERE id=? AND persistent=1
        AND revoked_at IS NULL AND expires_at>? AND (last_seen_at IS NULL OR last_seen_at<=?)",
        &[
            ms(at),
            id.into(),
            ms(at),
            ms(at.saturating_sub(SEEN_INTERVAL)),
        ],
    )
    .await?;
    Ok(())
}
