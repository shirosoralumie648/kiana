//! Browser-only session, data and deregistration controls.
mod cleanup;
mod export;
pub(super) use cleanup::sweep;

use super::auth::{self, Principal};
use super::db::{ms, one, run, stmt};
use super::http::*;
use serde::Deserialize;
use serde_json::{Value, json};
use worker::{D1Database, Env, Method, Request, Response};

const GRACE: u64 = 7 * 24 * 60 * 60_000;

pub(super) async fn route(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api {
    user.browser()?;
    if req
        .headers()
        .get("Origin")?
        .is_some_and(|value| value != origin)
        || req.headers().get("Sec-Fetch-Site")?.as_deref() == Some("cross-site")
        || req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|value| value != user.account_id)
    {
        return Err(DENIED);
    }
    let current = crate::domain::digest(&cookie(req, auth::COOKIE)?.ok_or(UNAUTHORIZED)?);
    let account = user.account_id.as_str();
    match (req.method(), req.path().as_str()) {
        (Method::Get, "/api/account/security") => overview(db, account, &current).await,
        (Method::Get, "/api/account/export") => export::route(req, env, db, user).await,
        (Method::Post, "/api/account/security/renew") => {
            auth::renew(db, &current, now()).await?;
            overview(db, account, &current).await
        }
        (Method::Post, "/api/account/security/revoke") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Revoke {
                id: String,
            }
            let input = body::<Revoke>(req, 160).await?;
            revoke(env, db, user, &current, &input.id).await
        }
        (Method::Post, "/api/account/delete") => {
            auth::require_recent(req, db, user).await?;
            let edit = body::<Confirmation>(req, 128).await?;
            if edit.confirm != "delete" {
                return Err(INVALID);
            }
            let at = now();
            run(db,"INSERT OR IGNORE INTO account_deletions(account_id,requested_at,due_at) VALUES (?1,?2,?3)",
                &[account.into(),ms(at),ms(at+GRACE)]).await?;
            overview(db, account, &current).await
        }
        (Method::Delete, "/api/account/delete") => {
            auth::require_recent(req, db, user).await?;
            run(db,"DELETE FROM account_deletions WHERE account_id=?1 AND due_at>?2 AND started_at IS NULL",
                &[account.into(),ms(now())]).await?;
            overview(db, account, &current).await
        }
        _ => Err(NOT_FOUND),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    confirm: String,
}

async fn overview(db: &D1Database, account: &str, current: &str) -> Api {
    let sessions=stmt(db,"SELECT id,browser,os,created_at AS createdAt,last_used_at AS lastUsedAt,
        expires_at AS expiresAt,absolute_at AS absoluteAt,digest=?2 AS current
        FROM browser_sessions WHERE account_id=?1 AND expires_at>?3 ORDER BY current DESC,last_used_at DESC LIMIT 200",
        &[account.into(),current.into(),ms(now())])?.all().await?.results::<Value>()?;
    let events=stmt(db,"SELECT id,at_ms AS at,kind,object_id AS object FROM account_security_events WHERE account_id=?1
         AND at_ms>=?2 ORDER BY at_ms DESC,id DESC LIMIT 100",
        &[account.into(),ms(now().saturating_sub(90*24*60*60_000))])?.all().await?.results::<Value>()?;
    let deletion = one::<Value>(
        db,
        "SELECT requested_at AS requestedAt,due_at AS dueAt
        FROM account_deletions WHERE account_id=?",
        &[account.into()],
    )
    .await?;
    json(json!({"sessions":sessions,"events":events,"deletion":deletion}))
}

async fn revoke(env: &Env, db: &D1Database, user: &Principal, current: &str, id: &str) -> Api {
    if id != "others" && (id.len() > 40 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
    {
        return Err(INVALID);
    }
    let account = user.account_id.as_str();
    let result=db.batch(vec![
        stmt(db,"INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
            SELECT account_id,?4,'browser_revoked',id FROM browser_sessions
            WHERE account_id=?1 AND digest<>?2 AND (id=?3 OR ?3='others')",
            &[account.into(),current.into(),id.into(),ms(now())])?,
        stmt(db,"DELETE FROM browser_sessions WHERE account_id=?1 AND digest<>?2 AND (id=?3 OR ?3='others') RETURNING digest",
            &[account.into(),current.into(),id.into()])?,
    ]).await?;
    if let Some(rows) = result.get(1) {
        for row in rows.results::<Value>()?.into_iter().take(200) {
            if let Some(sid) = row["digest"].as_str() {
                let _ = super::relay::internal(env, user, "/pm/logout", Some(sid.into())).await;
            }
        }
    }
    Ok(Response::empty()?.with_status(204))
}
