use super::*;

const DEFAULT_LIMIT: u64 = 1_073_741_824;
const FRESH_MS: u64 = 10 * 60_000;
const SESSION_MS: u64 = 8 * 60 * 60_000;
const LEASE_MS: u64 = 60 * 60_000;

pub(super) fn capacity(req: &Request, env: &Env) -> Api<u64> {
    if crate::domain::loopback(&req.url()?)
        && let Some(limit) = value(env, "BACKUP_TEST_LIMIT_BYTES")
    {
        return limit
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=DEFAULT_LIMIT).contains(n))
            .ok_or(INVALID);
    }
    Ok(DEFAULT_LIMIT)
}

/// Bounded idempotent reconciliation. Queue entries outlive D1 or R2 faults.
pub(super) async fn cleanup(db: &D1Database, env: &Env, account: &str) -> Api<()> {
    let at = ms(now().saturating_sub(LEASE_MS));
    run(
        db,
        "INSERT OR IGNORE INTO backup_garbage(object_key,account_id,queued_ms)
        SELECT object_key,account_id,started_ms FROM backup_upload_leases
        WHERE account_id=?1 AND started_ms<?2
        AND NOT EXISTS(SELECT 1 FROM backup_parts WHERE backup_parts.object_key=backup_upload_leases.object_key) LIMIT 64",
        &[account.into(), at],
    )
    .await?;
    run(
        db,
        "DELETE FROM backup_upload_leases WHERE object_key IN
        (SELECT lease.object_key FROM backup_upload_leases AS lease
         JOIN backup_parts AS part ON part.object_key=lease.object_key
         WHERE lease.account_id=?1 AND lease.started_ms<?2 LIMIT 64)",
        &[account.into(), ms(now().saturating_sub(LEASE_MS))],
    )
    .await?;
    #[derive(Deserialize)]
    struct Garbage {
        object_key: String,
    }
    let rows = stmt(
        db,
        "SELECT object_key FROM backup_garbage WHERE account_id=? ORDER BY queued_ms LIMIT 64",
        &[account.into()],
    )?
    .all()
    .await?
    .results::<Garbage>()?;
    let bucket = env.bucket("BACKUPS")?;
    for row in rows {
        bucket.delete(&row.object_key).await?;
        // Delete matching expired lease before retiring its journal entry.
        run(
            db,
            "DELETE FROM backup_upload_leases WHERE account_id=? AND object_key=?",
            &[account.into(), row.object_key.as_str().into()],
        )
        .await?;
        run(
            db,
            "DELETE FROM backup_garbage WHERE account_id=? AND object_key=?",
            &[account.into(), row.object_key.into()],
        )
        .await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    confirm: String,
}

fn fresh(user: &Principal, at: u64) -> bool {
    user.expires_at > at
        && at.saturating_sub(user.expires_at.saturating_sub(SESSION_MS)) <= FRESH_MS
}

pub(super) async fn route(req: &mut Request, env: &Env, db: &D1Database, user: &Principal) -> Api {
    user.browser()?;
    let origin = public_origin(req, env)?;
    if req
        .headers()
        .get("Origin")?
        .is_some_and(|value| value != origin)
        || req
            .headers()
            .get("Sec-Fetch-Site")?
            .is_some_and(|value| value == "cross-site")
        || req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|value| value != user.account_id)
    {
        return Err(DENIED);
    }
    let account = user.account_id.as_str();
    let path = req.path();
    let mode = path.strip_prefix("/api/backups/manage").ok_or(NOT_FOUND)?;
    let _ = cleanup(db, env, account).await;
    match (req.method(), mode) {
        (Method::Get, "") => {
            let offset = req
                .url()?
                .query_pairs()
                .find(|(key, _)| key == "after")
                .map(|(_, raw)| raw.parse::<u32>().map_err(|_| INVALID))
                .transpose()?
                .unwrap_or(0);
            let limit = capacity(req, env)?;
            let totals: Value = one(db, "SELECT coalesce(sum(length),0) AS usedBytes,
               count(DISTINCT CASE WHEN final=1 THEN stream END) AS completed,
               count(DISTINCT stream)-count(DISTINCT CASE WHEN final=1 THEN stream END) AS incomplete,
               max(CASE WHEN final=1 THEN created_ms END) AS latestSuccessAt
               FROM backup_parts WHERE account_id=?", &[account.into()]).await?.ok_or(UNAVAILABLE)?;
            let mut rows = stmt(
                db,
                "SELECT stream AS id,max(created_ms) AS updatedAt,
                sum(length) AS bytes,max(final)=1 AS complete FROM backup_parts WHERE account_id=?
                GROUP BY stream ORDER BY updatedAt DESC,stream LIMIT 101 OFFSET ?",
                &[account.into(), offset.into()],
            )?
            .all()
            .await?
            .results::<Value>()?;
            let more = rows.len() > PAGE;
            rows.truncate(PAGE);
            json(json!({
                "usedBytes":totals["usedBytes"],"limitBytes":limit,"completed":totals["completed"],
                "incomplete":totals["incomplete"],"latestSuccessAt":totals["latestSuccessAt"],
                "items":rows,"more":more,"recentLogin":fresh(user,now()),
                "maxVersions":retention::setting(db,account).await?
            }))
        }
        (Method::Put, "/retention") => {
            if !is_same_origin(req, &origin)? || !fresh(user, now()) {
                return Err(Fault(403, "backup_fresh_login_required"));
            }
            let settings = body::<retention::Settings>(req, 128).await?;
            retention::save(db, account, settings.max_versions).await?;
            let _ = retention::trim(db, account).await;
            Ok(Response::empty()?.with_status(204))
        }
        (Method::Delete, mode) if mode.starts_with('/') => {
            if !is_same_origin(req, &origin)? {
                return Err(DENIED);
            }
            if !fresh(user, now()) {
                return Err(Fault(403, "backup_fresh_login_required"));
            }
            let id = &mode[1..];
            let confirmation = body::<Confirmation>(req, 128).await?;
            if id == "all" {
                if confirmation.confirm != "reset" {
                    return Err(INVALID);
                }
                run(
                    db,
                    "INSERT INTO backup_resets(account_id,generation) VALUES (?,1)
                     ON CONFLICT(account_id) DO UPDATE SET generation=generation+1",
                    &[account.into()],
                )
                .await?;
            } else {
                if !opaque(id) || confirmation.confirm != "delete" {
                    return Err(INVALID);
                }
                if run(
                    db,
                    "DELETE FROM backup_parts WHERE account_id=? AND stream=?",
                    &[account.into(), id.into()],
                )
                .await?
                    == 0
                {
                    return Err(NOT_FOUND);
                }
            }
            let _ = cleanup(db, env, account).await;
            Ok(Response::empty()?.with_status(204))
        }
        _ => Err(NOT_FOUND),
    }
}
