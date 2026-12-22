use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Settings {
    pub max_versions: u32,
}

pub(super) async fn setting(db: &D1Database, account: &str) -> Api<u32> {
    Ok(one::<Settings>(
        db,
        "SELECT max_versions AS maxVersions FROM backup_retention WHERE account_id=?",
        &[account.into()],
    )
    .await?
    .map_or(0, |row| row.max_versions))
}

pub(super) async fn save(db: &D1Database, account: &str, max_versions: u32) -> Api<()> {
    if max_versions > 20 || max_versions == 1 {
        return Err(INVALID);
    }
    run(
        db,
        "INSERT INTO backup_retention(account_id,max_versions) VALUES (?,?)
        ON CONFLICT(account_id) DO UPDATE SET max_versions=excluded.max_versions",
        &[account.into(), max_versions.into()],
    )
    .await?;
    Ok(())
}

/// Only prune streams carrying an explicit family from a compatible client.
/// Each retained stream needs its entire authenticated sequence.
pub(super) async fn trim(db: &D1Database, account: &str) -> Api<()> {
    run(db, "WITH complete AS (
          SELECT family,stream,max(created_ms) AS updated FROM backup_parts
          WHERE account_id=?1 AND family IS NOT NULL GROUP BY family,stream
          HAVING max(CASE WHEN final=1 THEN seq ELSE -1 END)=max(seq)),
        ordered AS (SELECT stream,row_number() OVER(PARTITION BY family ORDER BY updated DESC,stream DESC) AS position
          FROM complete)
        DELETE FROM backup_parts WHERE account_id=?1 AND stream IN
          (SELECT stream FROM ordered WHERE position>(SELECT max_versions FROM backup_retention WHERE account_id=?1 AND max_versions>=2) LIMIT 16)",
        &[account.into()]).await?;
    Ok(())
}

pub(in crate::service) async fn sweep(env: Env) -> Api<()> {
    let db = env.d1("DB")?;
    let rows = stmt(
        &db,
        "SELECT account_id FROM (
        SELECT account_id,min(queued_ms) AS oldest FROM backup_garbage GROUP BY account_id
        UNION ALL SELECT account_id,min(started_ms) FROM backup_upload_leases
            WHERE started_ms<?1 GROUP BY account_id
        )
        GROUP BY account_id ORDER BY min(oldest) LIMIT 12",
        &[ms(now().saturating_sub(3_600_000))],
    )?
    .all()
    .await?
    .results::<Value>()?;
    for row in rows {
        if let Some(account) = row["account_id"].as_str() {
            let _ = trim(&db, account).await;
            let _ = manage::cleanup(&db, &env, account).await;
        }
    }
    Ok(())
}
