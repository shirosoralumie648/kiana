//! Trusted push devices belong to the account, not to a browser session.
//! The device token lives in an HttpOnly cookie and is stored only as a digest.
use super::*;
use crate::domain::{digest, nonce, safe_label, valid_id};
use crate::service::auth::{COOKIE, PUSH_COOKIE};

pub(super) const TRUST_TTL: u64 = 90 * 24 * 60 * 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Table {
    Legacy,
    Device,
}

impl Table {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Legacy => "pm_push",
            Self::Device => "pm_push_device",
        }
    }

    pub(super) fn trusted(self) -> i64 {
        if matches!(self, Self::Device) { 1 } else { 0 }
    }
}

#[derive(Clone)]
pub(super) struct Selection {
    pub(super) table: Table,
    pub(super) sid: String,
    pub(super) desk: String,
    pub(super) device_id: Option<String>,
}

#[derive(Deserialize)]
struct Selected {
    id: String,
    desk: String,
}

#[derive(Deserialize)]
struct Count {
    n: i64,
}

#[derive(Deserialize)]
struct QuotaChoice {
    at: Option<u64>,
}

/// Quota and notice alerts waiting for this device, taken once. They travel
/// with the wake because a trusted device may have no signed-in session left
/// to ask the two session endpoints.
#[derive(Default)]
pub(super) struct Alerts {
    pub(super) quota: bool,
    pub(super) notice: bool,
}

pub(super) async fn take_alerts(db: &D1Database, selection: &Selection) -> Api<Alerts> {
    #[derive(Deserialize)]
    struct Waiting {
        quota_pending: i64,
        notice_at: Option<u64>,
    }
    if selection.table != Table::Device {
        return Ok(Alerts::default());
    }
    let waiting: Option<Waiting> = one(
        db,
        "SELECT quota_pending,notice_at FROM pm_push_device
        WHERE session_digest=? AND (quota_pending=1 OR notice_at IS NOT NULL)",
        &[selection.sid.as_str().into()],
    )
    .await?;
    let Some(waiting) = waiting else {
        return Ok(Alerts::default());
    };
    let taken = run(
        db,
        "UPDATE pm_push_device SET quota_pending=0,notice_at=NULL
        WHERE session_digest=? AND quota_pending=? AND notice_at IS ?",
        &[
            selection.sid.as_str().into(),
            ms(u64::from(waiting.quota_pending != 0)),
            waiting.notice_at.map_or(JsValue::NULL, ms),
        ],
    )
    .await?;
    if taken != 1 {
        return Ok(Alerts::default());
    }
    Ok(Alerts {
        quota: waiting.quota_pending != 0,
        notice: waiting
            .notice_at
            .is_some_and(|at| now().saturating_sub(at) < NOTICE_WAKE_MS),
    })
}

pub(super) async fn select(
    req: &Request,
    db: &D1Database,
    user: &Principal,
    desk: &str,
) -> Api<Selection> {
    if let Some(device) = user.device_id.as_deref() {
        let Some(id) = device.strip_prefix("push:") else {
            return Err(DENIED);
        };
        let token = cookie(req, PUSH_COOKIE)?.ok_or(UNAUTHORIZED)?;
        let sid = digest(&token);
        let found: Option<Selected> = one(
            db,
            "SELECT id,desk FROM pm_push_device
            WHERE session_digest=? AND id=? AND account_id=? AND desk=? AND expires_at>?",
            &[
                sid.as_str().into(),
                id.into(),
                user.account_id.as_str().into(),
                desk.into(),
                ms(now()),
            ],
        )
        .await?;
        let found = found.ok_or(UNAUTHORIZED)?;
        return Ok(Selection {
            table: Table::Device,
            sid,
            desk: found.desk,
            device_id: Some(found.id),
        });
    }
    user.browser()?;
    let session = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    let legacy = digest(&session);
    if let Some(token) = cookie(req, PUSH_COOKIE)? {
        let sid = digest(&token);
        let found: Option<Selected> = one(
            db,
            "SELECT id,desk FROM pm_push_device
            WHERE session_digest=? AND account_id=? AND desk=? AND expires_at>?",
            &[
                sid.as_str().into(),
                user.account_id.as_str().into(),
                desk.into(),
                ms(now()),
            ],
        )
        .await?;
        if let Some(found) = found {
            return Ok(Selection {
                table: Table::Device,
                sid,
                desk: found.desk,
                device_id: Some(found.id),
            });
        }
    }
    Ok(Selection {
        table: Table::Legacy,
        sid: legacy,
        desk: desk.into(),
        device_id: None,
    })
}

pub(super) fn push_sid(req: &Request) -> Api<Option<String>> {
    Ok(cookie(req, PUSH_COOKIE)?.map(|token| digest(&token)))
}

pub(super) async fn touch(db: &D1Database, selection: &Selection) -> Api<()> {
    if selection.table != Table::Device {
        return Ok(());
    }
    let at = now();
    run(
        db,
        "UPDATE pm_push_device SET last_used_at=?,expires_at=max(expires_at,?)
        WHERE session_digest=? AND expires_at>?",
        &[
            ms(at),
            ms(at + TRUST_TTL * 1000),
            selection.sid.as_str().into(),
            ms(at),
        ],
    )
    .await?;
    Ok(())
}

pub(super) struct Trusted {
    pub(super) selection: Selection,
    pub(super) token: String,
}

pub(super) struct TrustContext<'a> {
    pub(super) db: &'a D1Database,
    pub(super) env: &'a Env,
    pub(super) user: &'a Principal,
    pub(super) desk: &'a str,
    pub(super) legacy_sid: &'a str,
    pub(super) old_push_sid: Option<&'a str>,
}

pub(super) struct TrustInput {
    pub(super) endpoint: String,
    pub(super) name: Option<String>,
    pub(super) platform: Option<String>,
}

pub(super) async fn trust(ctx: TrustContext<'_>, input: TrustInput) -> Api<Trusted> {
    let TrustContext {
        db,
        env,
        user,
        desk,
        legacy_sid,
        old_push_sid,
    } = ctx;
    let TrustInput {
        endpoint: raw_endpoint,
        name,
        platform,
    } = input;
    let name = name.unwrap_or_else(|| "常用设备".into());
    if !safe_label(&name, 64) {
        return Err(INVALID);
    }
    let platform = platform.unwrap_or_else(|| "other".into());
    if !matches!(platform.as_str(), "ios" | "android" | "desktop" | "other") {
        return Err(INVALID);
    }
    let url = endpoint(&raw_endpoint, env)?;
    let at = now();
    let count: Option<Count> = one(
        db,
        "SELECT count(*) AS n FROM pm_push_device
        WHERE account_id=? AND expires_at>? AND endpoint<>?",
        &[user.account_id.as_str().into(), ms(at), url.as_str().into()],
    )
    .await?;
    if count.is_some_and(|row| row.n >= 8) {
        return Err(LIMIT);
    }
    // Turning a browser into a trusted device keeps its quota alert choice.
    let quota: Option<QuotaChoice> = one(
        db,
        "SELECT min(at) AS at FROM (
            SELECT opted_at AS at FROM model_quota_push WHERE session_digest=?1
            UNION ALL SELECT quota_opted_at FROM pm_push_device
              WHERE session_digest=?2 AND account_id=?3)",
        &[
            legacy_sid.into(),
            old_push_sid.unwrap_or_default().into(),
            user.account_id.as_str().into(),
        ],
    )
    .await?;
    let token = nonce();
    let sid = digest(&token);
    let id = uuid::Uuid::new_v4().to_string();
    let expires = at + TRUST_TTL * 1000;
    run(
        db,
        "DELETE FROM pm_push_device WHERE endpoint=?",
        &[url.as_str().into()],
    )
    .await?;
    if let Some(old) = old_push_sid {
        run(
            db,
            "DELETE FROM pm_push_device WHERE session_digest=? AND account_id=?",
            &[old.into(), user.account_id.as_str().into()],
        )
        .await?;
    }
    run(
        db,
        "DELETE FROM pm_push WHERE session_digest=?",
        &[legacy_sid.into()],
    )
    .await?;
    run(
        db,
        "DELETE FROM pm_push WHERE endpoint=?",
        &[url.as_str().into()],
    )
    .await?;
    run(
        db,
        "INSERT INTO pm_push_device(session_digest,id,account_id,desk,name,platform,
            endpoint,created_at,last_used_at,expires_at,quota_opted_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        &[
            sid.as_str().into(),
            id.as_str().into(),
            user.account_id.as_str().into(),
            desk.into(),
            name.into(),
            platform.into(),
            url.into(),
            ms(at),
            ms(at),
            ms(expires),
            quota.and_then(|row| row.at).map_or(JsValue::NULL, ms),
        ],
    )
    .await?;
    Ok(Trusted {
        selection: Selection {
            table: Table::Device,
            sid,
            desk: desk.into(),
            device_id: Some(id),
        },
        token,
    })
}

pub(super) struct Revoked {
    pub(super) session_digest: String,
}

#[derive(Deserialize)]
struct DeviceEndpoint {
    session_digest: String,
    endpoint: String,
}

async fn remove(
    db: &D1Database,
    account: &str,
    desk: &str,
    id: &str,
    session_digest: &str,
    endpoint: &str,
) -> Api<()> {
    run(
        db,
        "DELETE FROM pm_push_device WHERE id=? AND account_id=? AND session_digest=?",
        &[id.into(), account.into(), session_digest.into()],
    )
    .await?;
    run(
        db,
        "DELETE FROM pm_push WHERE desk=? AND endpoint=?",
        &[desk.into(), endpoint.into()],
    )
    .await?;
    run(
        db,
        "INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
        VALUES (?,?,?,?)",
        &[account.into(), ms(now()), "push_revoked".into(), id.into()],
    )
    .await?;
    Ok(())
}

pub(super) async fn revoke(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    id: &str,
) -> Api<Revoked> {
    if !valid_id(id) {
        return Err(INVALID);
    }
    let found: Option<DeviceEndpoint> = one(
        db,
        "SELECT session_digest,endpoint FROM pm_push_device
        WHERE id=? AND account_id=? AND desk=?",
        &[id.into(), user.account_id.as_str().into(), desk.into()],
    )
    .await?;
    let found = found.ok_or(NOT_FOUND)?;
    remove(
        db,
        &user.account_id,
        desk,
        id,
        &found.session_digest,
        &found.endpoint,
    )
    .await?;
    Ok(Revoked {
        session_digest: found.session_digest,
    })
}

pub(super) async fn revoke_current(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    session_digest: &str,
) -> Api<Option<Revoked>> {
    #[derive(Deserialize)]
    struct Current {
        id: String,
        endpoint: String,
    }
    let found: Option<Current> = one(
        db,
        "SELECT id,endpoint FROM pm_push_device
        WHERE session_digest=? AND account_id=? AND desk=?",
        &[
            session_digest.into(),
            user.account_id.as_str().into(),
            desk.into(),
        ],
    )
    .await?;
    let Some(found) = found else {
        return Ok(None);
    };
    remove(
        db,
        &user.account_id,
        desk,
        &found.id,
        session_digest,
        &found.endpoint,
    )
    .await?;
    Ok(Some(Revoked {
        session_digest: session_digest.into(),
    }))
}

#[derive(Deserialize)]
struct DeviceRow {
    id: String,
    name: String,
    platform: String,
    created_at: u64,
    last_used_at: u64,
    expires_at: u64,
    last_delivered_at: Option<u64>,
}

pub(super) async fn list(db: &D1Database, account: &str, current: Option<&str>) -> Api<Vec<Value>> {
    let rows: Vec<DeviceRow> = stmt(
        db,
        "SELECT id,name,platform,created_at,last_used_at,expires_at,last_delivered_at
        FROM pm_push_device WHERE account_id=? AND expires_at>?
        ORDER BY created_at DESC LIMIT 20",
        &[account.into(), ms(now())],
    )?
    .all()
    .await?
    .results()?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let current = current == Some(row.id.as_str());
            json!({
                "id": row.id,
                "name": row.name,
                "platform": row.platform,
                "createdAt": row.created_at,
                "lastUsedAt": row.last_used_at,
                "expiresAt": row.expires_at,
                "lastDeliveredAt": row.last_delivered_at,
                "current": current,
            })
        })
        .collect())
}
