use super::*;

pub(in crate::service) async fn sweep(env: &Env) -> Api<()> {
    let db = env.d1("DB")?;
    let at = now();
    super::super::db::prune(&db).await?;
    run(
        &db,
        "DELETE FROM account_security_events WHERE id IN
        (SELECT id FROM account_security_events WHERE at_ms<?1 LIMIT 2000)",
        &[ms(at.saturating_sub(90 * 24 * 60 * 60_000))],
    )
    .await?;
    let rows = stmt(
        &db,
        "SELECT account_id FROM account_deletions WHERE due_at<=?1 ORDER BY due_at LIMIT 4",
        &[ms(at)],
    )?
    .all()
    .await?
    .results::<Value>()?;
    for row in rows {
        if let Some(account) = row["account_id"].as_str()
            && purge(env, &db, account, at).await.is_err()
        {
            worker::console_error!("Account cleanup deferred");
        }
    }
    Ok(())
}

async fn purge(env: &Env, db: &D1Database, account: &str, at: u64) -> Api<()> {
    let Some(deletion) = one::<Value>(
        db,
        "UPDATE account_deletions SET started_at=coalesce(started_at,?2)
       WHERE account_id=?1 AND due_at<=?2 RETURNING started_at",
        &[account.into(), ms(at)],
    )
    .await?
    else {
        return Ok(());
    };
    let started = deletion["started_at"].as_u64().ok_or(INVALID)?;
    let principal = Principal {
        account_id: account.into(),
        device_id: None,
        expires_at: at + 60_000,
        persistent: 1,
    };
    let response =
        super::super::relay::internal(env, &principal, "/account/delete", Some("{}".into()))
            .await?;
    if response.status_code() != 204 {
        return Err(Fault(503, "account_object_cleanup_pending"));
    }
    // Wait for uploads already in flight before final removal. Record and
    // object enumeration are retried while the account stays fenced.
    if at.saturating_sub(started) < 3_600_000 {
        return Ok(());
    }
    let prefix = format!("v1/{}/", crate::domain::digest(account));
    let bucket = env.bucket("BACKUPS")?;
    let page = bucket.list().prefix(prefix).limit(32).execute().await?;
    let objects = page.objects();
    for object in &objects {
        bucket.delete(object.key()).await?;
    }
    if !objects.is_empty() || page.truncated() {
        return Ok(());
    }
    let query = [
        "DELETE FROM pairing WHERE approved_by=?1",
        "DELETE FROM backup_upload_leases WHERE account_id=?1",
        "DELETE FROM backup_parts WHERE account_id=?1",
        // The parts delete trigger queues those keys again.
        "DELETE FROM backup_garbage WHERE account_id=?1",
        "DELETE FROM admin_account_audit WHERE account_id=?1",
        "DELETE FROM accounts WHERE id=?1",
    ];
    let args = [account.into()];
    let batch = query
        .into_iter()
        .map(|sql| stmt(db, sql, &args))
        .collect::<Api<Vec<_>>>()?;
    db.batch(batch).await?;
    Ok(())
}
