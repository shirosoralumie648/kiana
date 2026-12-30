mod unread;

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
    due_at: u64,
}

#[derive(Deserialize)]
struct Quiet {
    start_minute: Option<i64>,
    end_minute: Option<i64>,
    offset_minute: i64,
    timezone: Option<String>,
    revision: u64,
}

pub(in crate::service) async fn sweep(env: &Env) -> Api<()> {
    let db = env.d1("DB")?;
    let at = now();
    // Recover associations whose subscription disappeared and retire stale wakes.
    // Retain acknowledged rows until the whole delivery reaches a terminal state.
    db.batch(vec![
        stmt(&db,"UPDATE notice_push_deferred SET state='invalid' WHERE state='pending' AND
          (at_ms<=?2 OR (trusted=0 AND NOT EXISTS(SELECT 1 FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
             WHERE p.session_digest=notice_push_deferred.session_digest AND p.expires_at>?1 AND b.expires_at>?1))
           OR (trusted=1 AND NOT EXISTS(SELECT 1 FROM pm_push_device p WHERE p.session_digest=notice_push_deferred.session_digest AND p.expires_at>?1)))",
          &[ms(at),ms(at.saturating_sub(super::super::push::NOTICE_WAKE_MS))])?,
        stmt(&db,"UPDATE notice_delivery SET state='sent',last_result='accepted',updated_at=?1,lease_until=0
          WHERE state='pending' AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='acknowledged')
          AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='pending')",
          &[ms(at)])?,
        stmt(&db,"UPDATE notice_delivery SET state='cancelled',last_result='expired',updated_at=?1,lease_until=0
          WHERE state='pending' AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id)
          AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state<>'invalid')
          AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.at_ms>?2)",
          &[ms(at),ms(at.saturating_sub(super::super::push::NOTICE_WAKE_MS))])?,
        stmt(&db,"DELETE FROM notice_push_deferred WHERE delivery_id IN (SELECT n.id FROM notice_delivery n
          WHERE n.state='pending' AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=n.id)
          AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=n.id AND d.state<>'invalid'))",&[])?,
    ]).await?;
    // Transport history is bounded, including unknown outcomes. Removing an
    // old record never schedules a send or creates a new attempt.
    run(&db, "DELETE FROM pm_push_digest_transport WHERE id IN (
        SELECT id FROM pm_push_digest_transport WHERE updated_at<?1 ORDER BY updated_at,id LIMIT 500)",
        &[ms(at.saturating_sub(90 * 24 * 60 * 60 * 1000))]).await?;
    // Recover account alarms that could not be scheduled by the event path.
    #[derive(Deserialize)]
    struct DueAccount {
        account_id: String,
    }
    let accounts: Vec<DueAccount>=stmt(&db,"SELECT account_id FROM (
      SELECT b.account_id,min(p.alarm_retry_at) AS due FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
      WHERE p.alarm_retry_at<=?1 AND p.expires_at>?1 AND b.expires_at>?1 AND
        (p.inflight_id IS NOT NULL OR p.inflight_ready=1 OR p.paused_items<>'[]' OR p.paused_pending<>'{}'
         OR p.pause_due<>'{}' OR p.pause_legacy_summary<>0 OR p.paused_notice_at IS NOT NULL OR p.paused_quota=1
         OR EXISTS(SELECT 1 FROM pm_push_digest_transport t WHERE t.trusted=0 AND t.session_digest=p.session_digest AND t.endpoint=p.endpoint AND t.state='queued'))
      GROUP BY b.account_id UNION ALL SELECT account_id,min(alarm_retry_at) FROM pm_push_device
      WHERE alarm_retry_at<=?1 AND expires_at>?1 AND
        (inflight_id IS NOT NULL OR inflight_ready=1 OR paused_items<>'[]' OR paused_pending<>'{}'
         OR pause_due<>'{}' OR pause_legacy_summary<>0 OR paused_notice_at IS NOT NULL OR paused_quota=1
         OR EXISTS(SELECT 1 FROM pm_push_digest_transport t WHERE t.trusted=1 AND t.session_digest=pm_push_device.session_digest AND t.endpoint=pm_push_device.endpoint AND t.state='queued')) GROUP BY account_id
    ) GROUP BY account_id ORDER BY min(due),account_id LIMIT 100",&[ms(at)])?.all().await?.results()?;
    for account in accounts {
        let retry = at.saturating_add(900_000);
        // Advance a separate recovery cursor on every attempt, including errors,
        // so unhealthy early accounts cannot starve the rest of the queue.
        db.batch(vec![
            stmt(&db,"UPDATE pm_push SET alarm_retry_at=?2 WHERE alarm_retry_at<=?1 AND expires_at>?1
              AND EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=pm_push.session_digest AND b.account_id=?3)",
              &[ms(at),ms(retry),account.account_id.as_str().into()])?,
            stmt(&db,"UPDATE pm_push_device SET alarm_retry_at=?2 WHERE alarm_retry_at<=?1 AND expires_at>?1 AND account_id=?3",
              &[ms(at),ms(retry),account.account_id.as_str().into()])?,
        ]).await?;
        let _ = super::super::relay::schedule_push(env, &account.account_id).await;
    }
    run(
        &db,
        "UPDATE notice_delivery SET state='cancelled',last_result='expired',updated_at=?2
        WHERE id IN (SELECT id FROM notice_delivery WHERE state='pending' AND closed_at<=?1
            AND lease_until<=?2 AND NOT EXISTS(SELECT 1 FROM notice_unread_member m JOIN notice_unread_batch b ON b.id=m.batch_id WHERE m.delivery_id=notice_delivery.id AND b.state='pending') LIMIT 1000)",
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
          AND lease_until<=?1 AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=candidate.id)
          AND NOT EXISTS(SELECT 1 FROM notice_unread_member m WHERE m.delivery_id=candidate.id)
          AND NOT EXISTS(SELECT 1 FROM notice_unread_candidate c WHERE c.id=candidate.id)
          AND NOT EXISTS(SELECT 1 FROM account_deletions a
              WHERE a.account_id=candidate.account_id AND a.started_at IS NOT NULL)
          ORDER BY due_at,id LIMIT 12
        ) RETURNING id,account_id,category,channel,address_id,attempts,closed_at,due_at",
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
    // A slow progress digest must not consume the ordinary deliveries' leases.
    unread::sweep(env, db, now()).await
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
        "SELECT start_minute,end_minute,offset_minute,timezone,revision FROM notice_quiet WHERE account_id=?",
        &[job.account_id.as_str().into()],
    )
    .await?;
    if hold_delivery(db, job, at, quiet.as_ref()).await? {
        return Ok(());
    }
    if job.channel == "push" {
        if stop_before_send(db, job, at, quiet.as_ref()).await? {
            return Ok(());
        }
        use super::super::push::{NoticeWake, notice_wake};
        let outcome = match notice_wake(env, &job.account_id, &job.id, at).await? {
            NoticeWake::Sent => ResultKind::Accepted,
            NoticeWake::Temporary => ResultKind::Temporary,
            NoticeWake::Rejected => ResultKind::Rejected,
            NoticeWake::Deferred(until) => {
                return postpone(db, job, at, until.max(at + 60_000)).await;
            }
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
    if stop_before_send(db, job, at, quiet.as_ref()).await? {
        return Ok(());
    }
    let result = client
        .send(to, &job.id, language, &job.category, &link, recipient_id)
        .await;
    finish_transport(db, job, at, result).await
}

async fn hold_delivery(db: &D1Database, job: &Job, at: u64, quiet: Option<&Quiet>) -> Api<bool> {
    let checked = now();
    if checked >= at + LEASE_MS {
        return Ok(true);
    }
    if checked.saturating_sub(job.closed_at) >= MAX_DELIVERY_AGE_MS {
        finish(db, job, at, "cancelled", "expired", checked).await?;
        return Ok(true);
    }
    if let Some(rule) = quiet {
        // Keep an unresolvable zone quiet and avoid blocking the head of
        // the queue. A settings change can release this delay immediately.
        let until = quiet_until(checked, rule).unwrap_or(Some(checked + 900_000));
        if let Some(until) = until {
            // Saving settings increments revision and restores the old deadline.
            // A worker holding an old rule may not postpone over that change.
            db.batch(vec![
                stmt(db, "UPDATE notice_delivery SET due_at=?3,quiet_original_due=coalesce(quiet_original_due,?4),lease_until=0
                    WHERE id=?1 AND lease_until=?2 AND EXISTS
                    (SELECT 1 FROM notice_quiet WHERE account_id=?5 AND revision=?6)",
                    &[job.id.as_str().into(),ms(at+LEASE_MS),ms(until),ms(job.due_at),job.account_id.as_str().into(),ms(rule.revision)])?,
                stmt(db, "UPDATE notice_delivery SET lease_until=0 WHERE id=?1 AND lease_until=?2
                    AND NOT EXISTS(SELECT 1 FROM notice_quiet WHERE account_id=?3 AND revision=?4)",
                    &[job.id.as_str().into(),ms(at+LEASE_MS),job.account_id.as_str().into(),ms(rule.revision)])?,
            ]).await?;
            return Ok(true);
        }
    }
    Ok(false)
}

// Revision checks stop work whose quiet decision predates a completed save.
// Once transport has started, its external effect cannot be recalled here.
async fn stop_before_send(db: &D1Database, job: &Job, at: u64, quiet: Option<&Quiet>) -> Api<bool> {
    let checked = now();
    let revision = quiet.map_or(0, |rule| rule.revision);
    let current = one::<Value>(
        db,
        "UPDATE notice_delivery SET lease_until=lease_until
         WHERE id=?1 AND lease_until=?2 AND account_id=?3 AND state='pending' AND lease_until>?5 AND closed_at>?6
         AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=?3 AND started_at IS NOT NULL)
         AND coalesce((SELECT revision FROM notice_quiet WHERE account_id=?3),0)=?4 RETURNING id",
        &[
            job.id.as_str().into(),
            ms(at + LEASE_MS),
            job.account_id.as_str().into(),
            ms(revision),
            ms(checked),
            ms(checked.saturating_sub(MAX_DELIVERY_AGE_MS)),
        ],
    )
    .await?;
    if current.is_none() {
        run(
            db,
            "UPDATE notice_delivery SET lease_until=0 WHERE id=?1 AND lease_until=?2",
            &[job.id.as_str().into(), ms(at + LEASE_MS)],
        )
        .await?;
        return Ok(true);
    }
    hold_delivery(db, job, at, quiet).await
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
        updated_at=?5,due_at=?6,lease_until=0,quiet_original_due=NULL WHERE id=?1 AND lease_until=?2",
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
        "UPDATE notice_delivery SET due_at=?3,lease_until=0,quiet_original_due=NULL WHERE id=?1 AND lease_until=?2",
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

fn quiet_until(at: u64, quiet: &Quiet) -> Option<Option<u64>> {
    let (Some(start), Some(end)) = (quiet.start_minute, quiet.end_minute) else {
        return Some(None);
    };
    if let Some(zone) = &quiet.timezone {
        let zone = zone.parse().ok()?;
        return crate::notice_quiet::intervals(
            at,
            zone,
            u32::try_from(start).ok()?,
            u32::try_from(end).ok()?,
        )
        .map(|x| x.0);
    }
    let minute = ((at / 60_000) as i64 + quiet.offset_minute).rem_euclid(1440);
    if (start < end && (start..end).contains(&minute))
        || (start > end && (minute >= start || minute < end))
    {
        Some(Some(
            at - at % 60_000 + (end - minute).rem_euclid(1440) as u64 * 60_000,
        ))
    } else {
        Some(None)
    }
}
