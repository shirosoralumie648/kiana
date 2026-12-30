//! Parameterized D1 operations. Keep authentication decisions in conditional
//! statements so two Worker isolates cannot claim the same grant.
use serde::de::DeserializeOwned;
use wasm_bindgen::JsValue;
use worker::{D1Database, D1PreparedStatement};

use super::http::{Api, LIMIT, now};
use super::ops::{Dependency, dependency};

pub fn ms(value: u64) -> JsValue {
    JsValue::from_f64(value as f64)
}

pub fn stmt(db: &D1Database, sql: &str, bind: &[JsValue]) -> Api<D1PreparedStatement> {
    Ok(db.prepare(sql).bind(bind)?)
}

pub async fn one<T: DeserializeOwned>(
    db: &D1Database,
    sql: &str,
    args: &[JsValue],
) -> Api<Option<T>> {
    let result = stmt(db, sql, args)?.first(None).await;
    if result.is_err() {
        dependency(Dependency::Database, false);
    }
    Ok(result?)
}

pub async fn run(db: &D1Database, sql: &str, args: &[JsValue]) -> Api<usize> {
    let result = stmt(db, sql, args)?.run().await;
    if result.is_err() {
        dependency(Dependency::Database, false);
    }
    Ok(result?.meta()?.and_then(|m| m.changes).unwrap_or(0))
}

/// A one-minute limit shared by deployments on this database. Use the
/// authenticated account for pairing checks. Never put an IP in telemetry.
pub async fn rate(db: &D1Database, group: &str, limit: u32) -> Api<()> {
    let minute = now() / 60_000;
    let bucket = format!("{group}/{minute}");
    let count = run(
        db,
        "INSERT INTO requests (bucket,n,expires_at) VALUES (?,1,?)
        ON CONFLICT(bucket) DO UPDATE SET n=n+1 WHERE n<?",
        &[bucket.into(), ms((minute + 1) * 60_000), limit.into()],
    )
    .await?;
    if count != 1 {
        return Err(LIMIT);
    }
    Ok(())
}

pub async fn prune(db: &D1Database) -> Api<()> {
    let expiry = ms(now());
    let mut queries = Vec::new();
    for table in ["pairing", "oauth_flows", "requests", "browser_sessions"] {
        queries.push(stmt(
            db,
            &format!("DELETE FROM {table} WHERE expires_at <= ?"),
            std::slice::from_ref(&expiry),
        )?);
    }
    queries.push(stmt(
        db,
        "UPDATE pm_draft_handoffs SET text='' WHERE expires_at<=? AND text<>''",
        std::slice::from_ref(&expiry),
    )?);
    queries.push(stmt(db, "DELETE FROM pm_draft_handoffs WHERE expires_at<=? AND state IN ('offered','claimed','revoked')", std::slice::from_ref(&expiry))?);
    queries.push(stmt(db, "DELETE FROM pm_draft_session_submissions WHERE NOT EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=pm_draft_session_submissions.session AND b.account_id=pm_draft_session_submissions.account_id AND b.expires_at>?)", std::slice::from_ref(&expiry))?);
    db.batch(queries).await?;
    Ok(())
}
