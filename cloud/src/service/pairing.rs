//! Every user-visible challenge is tied to one device identity. It can be
//! claimed exactly once, only by a holder of the separate polling secret.
use serde::Deserialize;
use serde_json::json;
use worker::{D1Database, Request};

use super::auth::Principal;
use super::db::{ms, one, prune, rate, run};
use super::http::*;
use crate::domain::{Ceiling, Enrollment, digest, nonce, user_code, valid_code};

const TTL: u64 = 180;
const DEVICE_LIFE: u64 = 90 * 86_400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Poll {
    device_code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    user_code: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    approve: Option<bool>,
}

#[derive(Deserialize)]
struct Grant {
    id: String,
    name: String,
    os: String,
    persistent: i32,
    approved_by: Option<String>,
    denied: i32,
    verified_at: Option<u64>,
}

pub async fn start(req: &mut Request, db: &D1Database, origin: &str) -> Api {
    let spec = body::<Enrollment>(req, 1024)
        .await?
        .normalized()
        .ok_or(INVALID)?;
    rate(db, "pair/start", 1800).await?;
    prune(db).await?;
    let secret = nonce();
    let hash = digest(&secret);
    let id = uuid::Uuid::new_v4().to_string();
    for _ in 0..6 {
        let code = user_code();
        let inserted = run(
            db,
            "INSERT OR IGNORE INTO pairing(code_digest,user_code,id,name,os,persistent,expires_at)
            VALUES (?,?,?,?,?,?,?)",
            &[
                hash.as_str().into(),
                code.as_str().into(),
                id.as_str().into(),
                spec.name.as_str().into(),
                spec.os.as_str().into(),
                i32::from(spec.persistent).into(),
                ms(now() + TTL * 1000),
            ],
        )
        .await?;
        if inserted == 1 {
            return json(json!({
                "device_code":secret, "user_code":code, "verification_uri":format!("{origin}/pair"),
                "verification_uri_complete":format!("{origin}/pair?user_code={code}"),
                "expires_in":TTL,"interval":1
            }));
        }
    }
    Err(LIMIT)
}

pub async fn review(req: &mut Request, db: &D1Database, account: &Principal, decide: bool) -> Api {
    account.browser()?;
    let input = body::<Decision>(req, 1024).await?;
    if !valid_code(&input.user_code) {
        return Err(INVALID);
    }
    rate(db, &format!("review/{}", account.account_id), 15).await?;
    if !decide {
        let grant: Grant = one(
            db,
            "SELECT id,name,os,persistent,approved_by,denied,verified_at FROM pairing
            WHERE user_code=? AND approved_by IS NULL AND denied=0 AND expires_at>?",
            &[input.user_code.into(), ms(now())],
        )
        .await?
        .ok_or(EXPIRED)?;
        return json(
            json!({"id":grant.id,"os":grant.os,"name":grant.name,"persistent":grant.persistent==1}),
        );
    }
    let approve = input.approve.ok_or(INVALID)?;
    let id = input.id.ok_or(INVALID)?;
    let browser = digest(&cookie(req, super::auth::COOKIE)?.ok_or(UNAUTHORIZED)?);
    let rows = run(
        db,
        "UPDATE pairing SET approved_by=?1,denied=?2,verified_at=(
            SELECT created_at FROM browser_sessions WHERE digest=?6 AND account_id=?1 AND expires_at>?5)
        WHERE id=?3 AND user_code=?4 AND denied=0 AND approved_by IS NULL AND expires_at>?5
        AND EXISTS(SELECT 1 FROM browser_sessions WHERE digest=?6 AND account_id=?1 AND expires_at>?5)",
        &[
            account.account_id.as_str().into(),
            i32::from(!approve).into(),
            id.into(),
            input.user_code.into(),
            ms(now()),
            browser.into(),
        ],
    )
    .await?;
    if rows != 1 {
        return Err(EXPIRED);
    }
    json(json!({"approved":approve}))
}

pub async fn poll(req: &mut Request, db: &D1Database) -> Api {
    let input = body::<Poll>(req, 256).await?;
    if input.device_code.len() != 43 {
        return Err(INVALID);
    }
    let hash = digest(&input.device_code);
    let at = now();
    // Atomic consumption prevents duplicate devices if two polls race.
    let grant: Option<Grant> = one(
        db,
        "DELETE FROM pairing WHERE code_digest=? AND expires_at>?
        AND approved_by IS NOT NULL RETURNING id,name,os,persistent,approved_by,denied,verified_at",
        &[hash.as_str().into(), ms(at)],
    )
    .await?;
    let Some(grant) = grant else {
        if run(
            db,
            "UPDATE pairing SET next_poll=? WHERE code_digest=? AND next_poll<=? AND expires_at>?",
            &[ms(at + 900), hash.as_str().into(), ms(at), ms(at)],
        )
        .await?
            == 1
        {
            return Ok(json(json!({"error":"authorization_pending"}))?.with_status(202));
        }
        let row: Option<serde_json::Value> = one(
            db,
            "SELECT 1 AS pending FROM pairing WHERE code_digest=? AND expires_at>?",
            &[hash.into(), ms(at)],
        )
        .await?;
        return Err(if row.is_some() { LIMIT } else { EXPIRED });
    };
    if grant.denied != 0 {
        return Err(DENIED);
    }
    let account = grant.approved_by.ok_or(EXPIRED)?;
    let ttl = if grant.persistent == 1 {
        DEVICE_LIFE
    } else {
        3600
    };
    let token = format!("kds1.{}.{}", grant.id, nonce());
    let ceiling = kiana_json::js_object::stringify(&serde_json::to_value(Ceiling::default())?);
    // The security journal trigger writes a second row. Check the device itself.
    let inserted = one::<serde_json::Value>(
        db,
        "INSERT INTO devices(id,account_id,token_digest,name,os,persistent,ceiling,enrolled_at,expires_at,verified_at)
        VALUES(?,?,?,?,?,?,?,?,?,?) RETURNING id",
        &[grant.id.as_str().into(),account.as_str().into(),digest(&token).into(),
            grant.name.into(),grant.os.into(),grant.persistent.into(),ceiling.into(),ms(at),ms(at+ttl*1000),
            grant.verified_at.map_or(wasm_bindgen::JsValue::NULL,ms)],
    ).await?;
    if inserted.is_none() {
        return Err(EXPIRED);
    }
    json(
        json!({"access_token":token,"token_type":"Bearer","session_id":grant.id,"account_id":account,"expires_in":ttl}),
    )
}
