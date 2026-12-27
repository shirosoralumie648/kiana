//! Explicit deployment-admin controls. Normal users cannot discover these routes.
mod accounts;
mod models;
mod settings;
use super::{
    auth::Principal,
    db::{ms, one, run, stmt},
    http::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use worker::{D1Database, Env, Method, Request};

fn github_ids(raw: &str) -> Option<Vec<&str>> {
    let ids: Vec<_> = raw.split(',').map(str::trim).collect();
    (ids.len() <= 128
        && ids.iter().all(|id| {
            id.parse::<u64>()
                .is_ok_and(|n| n != 0 && n.to_string() == *id)
        }))
    .then_some(ids)
}

pub(super) async fn authorize(
    req: &Request,
    env: &Env,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api<()> {
    if user.device_id.is_some()
        || req
            .headers()
            .get("Sec-Fetch-Site")?
            .is_some_and(|value| value != "same-origin" && value != "none")
        || req
            .headers()
            .get("Origin")?
            .is_some_and(|value| value != origin)
        || req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|value| value != user.account_id)
        || (req.method() != Method::Get && !is_same_origin(req, origin)?)
    {
        return Err(NOT_FOUND);
    }
    let admins = value(env, "ADMIN_GITHUB_IDS").ok_or(NOT_FOUND)?;
    let ids = github_ids(&admins).ok_or(NOT_FOUND)?;
    let account: Value = one(
        db,
        "SELECT github_id FROM accounts WHERE id=?",
        &[user.account_id.as_str().into()],
    )
    .await?
    .ok_or(NOT_FOUND)?;
    if account["github_id"]
        .as_str()
        .is_none_or(|id| !ids.contains(&id))
    {
        return Err(NOT_FOUND);
    }
    Ok(())
}

pub(super) async fn route(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api {
    authorize(req, env, db, user, origin).await?;
    if req.method() != Method::Get
        && now().saturating_sub(user.expires_at.saturating_sub(28_800_000)) > 600_000
    {
        return Err(Fault(403, "admin_recent_login_required"));
    }
    match (req.method(), req.path().as_str()) {
        (Method::Get, "/api/admin/status") => json(json!({"enabled":true})),
        (Method::Get, "/api/admin/config") => settings::read(db, env, origin).await,
        (Method::Put, "/api/admin/config") => {
            settings::write(req, db, env, origin, user, false).await
        }
        (Method::Post, "/api/admin/config/rollback") => {
            settings::write(req, db, env, origin, user, true).await
        }
        (Method::Post, "/api/admin/models/probe") => models::probe(req, db, env, origin).await,
        (Method::Get, "/api/admin/accounts") => accounts::list(db).await,
        (Method::Put, "/api/admin/accounts") => accounts::save(req, env, db, user).await,
        (Method::Get, "/api/admin/audit") => accounts::audit(req, env, db).await,
        _ => Err(NOT_FOUND),
    }
}

/// `npm run doctor` may present the optional `DOCTOR_TOKEN` secret in a
/// dedicated header instead of an admin session.
pub(super) fn doctor_authorized(req: &Request, env: &Env) -> Api<bool> {
    let Some(expected) = env
        .secret("DOCTOR_TOKEN")
        .ok()
        .map(|secret| secret.to_string())
        .filter(|secret| !secret.trim().is_empty())
    else {
        return Ok(false);
    };
    let supplied = req
        .headers()
        .get("X-Kiana-Doctor-Token")?
        .unwrap_or_default();
    Ok(same_secret(supplied.as_bytes(), expected.as_bytes()))
}

fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(super) use models::probe;
pub(super) use settings::{active_models, admit_registration, daily_limit, web_search_limit};
