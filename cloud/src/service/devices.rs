//! Only an enrolled device may advertise its local project aliases.
//! Directory paths and host credentials do not cross the relay boundary.
use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::{D1Database, Env, Request, Response};

use super::auth::Principal;
use super::db::{ms, run, stmt};
use super::http::*;
use super::relay;
use crate::domain::{Ceiling, valid_id};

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
        items.push(
            json!({"id":d.id,"name":d.name,"os":d.os,"online":online.contains(&d.id),
            "ceiling":ceiling,"expiresAt":d.expires_at}),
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
    let count = run(
        db,
        "UPDATE devices SET revoked_at=COALESCE(revoked_at,?) WHERE id=? AND account_id=?",
        &[ms(now()), id.into(), account.account_id.as_str().into()],
    )
    .await?;
    if count != 1 {
        return Err(NOT_FOUND);
    }
    let closed = relay::internal(env, account, &format!("/revoke/{id}"), None).await?;
    if closed.status_code() != 204 {
        return Err(Fault(503, "relay_unavailable"));
    }
    Ok(Response::empty()?.with_status(204))
}
