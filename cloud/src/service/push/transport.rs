//! Transport attempts are recorded before network I/O. An interrupted request
//! stays unknown: a push provider may already have accepted it.
use super::*;

#[derive(Deserialize)]
pub(super) struct Attempt {
    id: String,
    attempt: u64,
}

pub(super) async fn lock(db: &D1Database, target: &Target, at: u64) -> Api<Option<String>> {
    let token = crate::domain::nonce();
    let sql = "INSERT INTO pm_push_transport_lock(trusted,session_digest,token,until_at)
        VALUES(?1,?2,?3,?4) ON CONFLICT(trusted,session_digest) DO UPDATE SET
        token=excluded.token,until_at=excluded.until_at WHERE until_at<=?5 RETURNING token";
    #[derive(Deserialize)]
    struct Lock {
        token: String,
    }
    let row: Option<Lock> = one(
        db,
        sql,
        &[
            ms(target.trusted as u64),
            target.session_digest.as_str().into(),
            token.as_str().into(),
            ms(at + 15_000),
            ms(at),
        ],
    )
    .await?;
    Ok(row.map(|row| row.token))
}

pub(super) async fn acquire(db: &D1Database, target: &Target) -> Api<Option<String>> {
    for _ in 0..70 {
        if let Some(token) = lock(db, target, now()).await? {
            return Ok(Some(token));
        }
        worker::Delay::from(std::time::Duration::from_millis(100)).await;
    }
    Ok(None)
}

pub(super) async fn allowed(db: &D1Database, target: &Target) -> Api<bool> {
    let table = if target.trusted != 0 {
        "pm_push_device"
    } else {
        "pm_push"
    };
    let live = if target.trusted != 0 {
        ""
    } else {
        "AND EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=pm_push.session_digest AND b.expires_at>?)"
    };
    let sql = format!(
        "SELECT 1 AS allowed FROM {table} WHERE session_digest=? AND endpoint=? AND expires_at>? AND pause_until<=? {live}"
    );
    let mut args = vec![
        target.session_digest.as_str().into(),
        target.endpoint.as_str().into(),
        ms(now()),
        ms(now()),
    ];
    if target.trusted == 0 {
        args.push(ms(now()));
    }
    Ok(one::<Value>(db, &sql, &args).await?.is_some())
}

pub(super) async fn unlock(db: &D1Database, target: &Target, token: &str) -> Api<()> {
    run(
        db,
        "DELETE FROM pm_push_transport_lock WHERE trusted=? AND session_digest=? AND token=?",
        &[
            ms(target.trusted as u64),
            target.session_digest.as_str().into(),
            token.into(),
        ],
    )
    .await?;
    Ok(())
}

pub(super) async fn claim(db: &D1Database, target: &Target, at: u64) -> Api<Vec<Attempt>> {
    let sql = "UPDATE pm_push_digest_transport SET state='unknown',provider_result='inflight',attempt=attempt+1,updated_at=?1
        WHERE trusted=?2 AND session_digest=?3 AND endpoint=?4 AND state='queued'
        AND (attempt=0 OR next_at<=?1) RETURNING id,attempt";
    Ok(stmt(
        db,
        sql,
        &[
            ms(at),
            ms(target.trusted as u64),
            target.session_digest.as_str().into(),
            target.endpoint.as_str().into(),
        ],
    )?
    .all()
    .await?
    .results()?)
}

pub(super) async fn finish(
    db: &D1Database,
    attempts: Vec<Attempt>,
    status: &Result<u16, JsValue>,
    at: u64,
) -> Api<()> {
    for attempt in attempts {
        let state = match status {
            Ok(200..=299) => "accepted",
            Ok(425 | 429 | 503) if attempt.attempt < 5 => "queued",
            Ok(404 | 410) => "invalid",
            Ok(425 | 429 | 503) => "exhausted",
            Ok(500..=599 | 408) => "unknown",
            Ok(_) => "rejected",
            Err(_) => "unknown",
        };
        // A browser can ACK before the provider replies. Only the first
        // completion owns this attempt, even when its final result is unknown.
        let sql = "UPDATE pm_push_digest_transport SET provider_result=?1,
            state=CASE WHEN state='acknowledged' THEN state
                       WHEN ack_started=1 AND ?1='queued' THEN 'pending_ack'
                       ELSE ?1 END,
            next_at=CASE WHEN ack_started=1 THEN next_at ELSE ?2 END,
            updated_at=max(updated_at,?3)
            WHERE id=?4 AND attempt=?5 AND provider_result='inflight'";
        run(
            db,
            sql,
            &[
                state.into(),
                ms(at + 30_000),
                ms(at),
                attempt.id.as_str().into(),
                ms(attempt.attempt),
            ],
        )
        .await?;
    }
    Ok(())
}
