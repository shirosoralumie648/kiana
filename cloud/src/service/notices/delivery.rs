use super::mail::ResultKind;
use super::*;

const LEASE_MS: u64 = 2 * 60_000;
const KEPT_MS: u64 = 90 * 86_400_000;
const MAX_DELIVERY_AGE_MS: u64 = 2 * 86_400_000;

#[derive(Deserialize)]
struct Job {
    id: String,
    account_id: String,
    category: String,
    channel: String,
    address_id: Option<String>,
    attempts: u64,
    closed_at: u64,
}

#[derive(Deserialize)]
struct Quiet {
    start_minute: Option<i64>,
    end_minute: Option<i64>,
    offset_minute: i64,
}

pub(in crate::service) async fn sweep(env: &Env) -> Api<()> {
    let db = env.d1("DB")?;
    let at = now();
    run(
        &db,
        "UPDATE notice_delivery SET state='cancelled',last_result='expired',updated_at=?2
        WHERE id IN (SELECT id FROM notice_delivery WHERE state='pending' AND closed_at<=?1
            AND lease_until<=?2 LIMIT 1000)",
        &[ms(at.saturating_sub(MAX_DELIVERY_AGE_MS)), ms(at)],
    )
    .await?;
    run(
        &db,
        "DELETE FROM notice_delivery WHERE id IN
        (SELECT id FROM notice_delivery WHERE coalesce(updated_at,closed_at)<? LIMIT 500)",
        &[ms(at.saturating_sub(KEPT_MS))],
    )
    .await?;
    run(&db,"DELETE FROM notice_events WHERE id IN (SELECT id FROM notice_events WHERE at_ms<? LIMIT 500)",
        &[ms(at.saturating_sub(KEPT_MS))]).await?;
    let jobs = stmt(
        &db,
        "UPDATE notice_delivery SET lease_until=?2 WHERE id IN (
        SELECT candidate.id FROM notice_delivery candidate WHERE state='pending' AND due_at<=?1
          AND lease_until<=?1 AND NOT EXISTS(SELECT 1 FROM account_deletions a
              WHERE a.account_id=candidate.account_id AND a.started_at IS NOT NULL)
          ORDER BY due_at,id LIMIT 12
        ) RETURNING id,account_id,category,channel,address_id,attempts,closed_at",
        &[ms(at), ms(at + LEASE_MS)],
    )?
    .all()
    .await?
    .results::<Job>()?;
    let db = &db;
    futures::future::join_all(jobs.into_iter().map(|job| async move {
        if process(env, db, &job, at).await.is_err() {
            worker::console_error!("Notice delivery deferred");
        }
    }))
    .await;
    Ok(())
}

async fn process(env: &Env, db: &D1Database, job: &Job, at: u64) -> Api<()> {
    if at.saturating_sub(job.closed_at) >= MAX_DELIVERY_AGE_MS {
        return finish(db, job, at, "cancelled", "expired", at).await;
    }
    let flags = one::<Value>(
        db,
        "SELECT email,push FROM notice_preferences WHERE account_id=?1 AND category=?2",
        &[job.account_id.as_str().into(), job.category.as_str().into()],
    )
    .await?;
    if !flags.is_some_and(|row| row[&job.channel].as_u64() == Some(1)) {
        return finish(db, job, at, "cancelled", "disabled", at).await;
    }
    let quiet = one::<Quiet>(
        db,
        "SELECT start_minute,end_minute,offset_minute FROM notice_quiet WHERE account_id=?",
        &[job.account_id.as_str().into()],
    )
    .await?;
    if let Some(until) = quiet.and_then(|rule| quiet_until(at, &rule)) {
        postpone(db, job, at, until).await?;
        return Ok(());
    }
    if job.channel == "push" {
        use super::super::push::{NoticeWake, notice_wake};
        let outcome = match notice_wake(env, &job.account_id, at).await? {
            NoticeWake::Sent => ResultKind::Accepted,
            NoticeWake::Temporary => ResultKind::Temporary,
            NoticeWake::Rejected => ResultKind::Rejected,
            NoticeWake::NoTarget => return finish(db, job, at, "cancelled", "no_target", at).await,
        };
        return finish_transport(db, job, at, outcome).await;
    }
    let Some(client) = mail::client(env) else {
        return finish(db, job, at, "cancelled", "not_configured", at).await;
    };
    let Some(origin) = value(env, "PUBLIC_ORIGIN")
        .or_else(|| value(env, "KIANA_NOTICE_LOCAL_ORIGIN"))
        .filter(|raw| safe_origin(raw))
    else {
        return finish(db, job, at, "cancelled", "not_configured", at).await;
    };
    let Some(address) = recipient(db, job, at).await? else {
        return finish(db, job, at, "cancelled", "no_target", at).await;
    };
    let to = address["address"].as_str().ok_or(INVALID)?;
    let recipient_id = address["id"].as_str().ok_or(INVALID)?;
    let language = mail::language(db, &job.account_id).await?;
    let link = format!("{}/notices", origin.trim_end_matches('/'));
    let result = client
        .send(to, &job.id, language, &job.category, &link, recipient_id)
        .await;
    finish_transport(db, job, at, result).await
}

async fn finish_transport(db: &D1Database, job: &Job, at: u64, result: ResultKind) -> Api<()> {
    let (state, outcome, next) = match result {
        ResultKind::Accepted => ("sent", "accepted", at),
        ResultKind::Rejected => ("failed", "rejected", at),
        ResultKind::Temporary if job.attempts >= 4 => ("failed", "temporary", at),
        ResultKind::Temporary => ("pending", "temporary", at + 900_000 * (1 << job.attempts)),
    };
    finish(db, job, at, state, outcome, next).await
}

async fn recipient(db: &D1Database, job: &Job, at: u64) -> Api<Option<Value>> {
    let address = one::<Value>(
        db,
        "SELECT id,address FROM notice_emails
        WHERE account_id=?1 AND verified_at IS NOT NULL AND blocked_at IS NULL
          AND (?2='' OR id=?2)
        ORDER BY CASE WHEN ?3='billing' THEN billing ELSE 0 END DESC,verified_at,id LIMIT 1",
        &[
            job.account_id.as_str().into(),
            job.address_id.as_deref().unwrap_or_default().into(),
            job.category.as_str().into(),
        ],
    )
    .await?;
    if let Some(address) = address.as_ref() {
        run(
            db,
            "UPDATE notice_delivery SET address_id=?3 WHERE id=?1 AND lease_until=?2",
            &[
                job.id.as_str().into(),
                ms(at + LEASE_MS),
                address["id"].as_str().ok_or(INVALID)?.into(),
            ],
        )
        .await?;
    }
    Ok(address)
}

async fn finish(
    db: &D1Database,
    job: &Job,
    at: u64,
    state: &str,
    outcome: &str,
    next: u64,
) -> Api<()> {
    run(
        db,
        "UPDATE notice_delivery SET state=?3,last_result=?4,attempts=attempts+1,
        updated_at=?5,due_at=?6,lease_until=0 WHERE id=?1 AND lease_until=?2",
        &[
            job.id.as_str().into(),
            ms(at + LEASE_MS),
            state.into(),
            outcome.into(),
            ms(at),
            ms(next),
        ],
    )
    .await?;
    Ok(())
}

async fn postpone(db: &D1Database, job: &Job, at: u64, until: u64) -> Api<()> {
    run(
        db,
        "UPDATE notice_delivery SET due_at=?3,lease_until=0 WHERE id=?1 AND lease_until=?2",
        &[job.id.as_str().into(), ms(at + LEASE_MS), ms(until)],
    )
    .await?;
    Ok(())
}

fn safe_origin(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        (url.scheme() == "https" || (url.scheme() == "http" && crate::domain::loopback(&url)))
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

fn quiet_until(at: u64, quiet: &Quiet) -> Option<u64> {
    let start = quiet.start_minute?;
    let end = quiet.end_minute?;
    let minute = ((at / 60_000) as i64 + quiet.offset_minute).rem_euclid(1440);
    if (start < end && (start..end).contains(&minute))
        || (start > end && (minute >= start || minute < end))
    {
        Some(at - at % 60_000 + (end - minute).rem_euclid(1440) as u64 * 60_000)
    } else {
        None
    }
}
