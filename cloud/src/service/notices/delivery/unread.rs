//! Durable, account-scoped batches for opted-in progress email.
use super::*;

#[derive(Deserialize)]
struct Batch {
    id: String,
    account_id: String,
    generation: u64,
    attempts: u64,
    cutoff: Option<u64>,
    address_id: Option<String>,
}

pub(super) async fn sweep(env: &Env, db: &D1Database, at: u64) -> Api<()> {
    run(
        db,
        "DELETE FROM notice_unread_batch WHERE id IN (SELECT id FROM notice_unread_batch
        WHERE state='complete' AND completed_at<?1 LIMIT 500)",
        &[ms(at.saturating_sub(KEPT_MS))],
    )
    .await?;
    // The partial unique index serializes creation across Worker isolates. The
    // members are not frozen here: later quiet-hour windows must join the batch.
    run(
        db,
        "DELETE FROM notice_unread_late WHERE batch_id IS NULL AND NOT EXISTS(
        SELECT 1 FROM notice_events e JOIN notice_preferences p ON p.account_id=e.account_id
        AND p.category='progress' AND p.email=1 WHERE e.id=notice_unread_late.event_id)",
        &[],
    )
    .await?;
    run(db, "INSERT OR IGNORE INTO notice_unread_batch(account_id,due_at)
        SELECT account_id,min(due_at) FROM (
        SELECT d.account_id,d.due_at FROM notice_delivery d
        JOIN notice_unread_candidate c ON c.id=d.id
        WHERE d.due_at<=?1 AND d.closed_at<=?1 AND d.lease_until<=?1
          AND NOT EXISTS(SELECT 1 FROM notice_unread_member m WHERE m.delivery_id=d.id)
          AND NOT EXISTS(SELECT 1 FROM notice_unread_batch b WHERE b.account_id=d.account_id AND b.state='pending')
          AND NOT EXISTS(SELECT 1 FROM account_deletions a WHERE a.account_id=d.account_id AND a.started_at IS NOT NULL)
        UNION ALL SELECT e.account_id,d.due_at FROM notice_unread_late l
          JOIN notice_events e ON e.id=l.event_id JOIN notice_email_event x ON x.event_id=e.id
          JOIN notice_delivery d ON d.id=x.delivery_id
          JOIN notice_preferences p ON p.account_id=e.account_id AND p.category='progress' AND p.email=1
          WHERE l.batch_id IS NULL AND d.due_at<=?1
          AND NOT EXISTS(SELECT 1 FROM notice_unread_batch b WHERE b.account_id=e.account_id AND b.state='pending')
          AND NOT EXISTS(SELECT 1 FROM account_deletions a WHERE a.account_id=e.account_id AND a.started_at IS NOT NULL)
        ) GROUP BY account_id ORDER BY min(due_at),account_id LIMIT 12", &[ms(at)]).await?;
    let batches = stmt(
        db,
        "UPDATE notice_unread_batch SET lease_until=?2,generation=generation+1
        WHERE id IN (SELECT id FROM notice_unread_batch WHERE state='pending' AND due_at<=?1
        AND lease_until<=?1 AND NOT EXISTS(SELECT 1 FROM account_deletions a
          WHERE a.account_id=notice_unread_batch.account_id AND a.started_at IS NOT NULL)
        ORDER BY due_at,id LIMIT 12)
        RETURNING id,account_id,generation,attempts,cutoff,address_id",
        &[ms(at), ms(at + LEASE_MS)],
    )?
    .all()
    .await?
    .results::<Batch>()?;
    futures::future::join_all(batches.into_iter().map(|batch| async move {
        if process(env, db, &batch).await.is_err() {
            worker::console_error!("Unread progress delivery deferred");
        }
    }))
    .await;
    Ok(())
}

fn delay(quiet: Option<&Quiet>, time: u64) -> Option<u64> {
    quiet.and_then(|rule| quiet_until(time, rule).unwrap_or(Some(time + 900_000)))
}

async fn process(env: &Env, db: &D1Database, batch: &Batch) -> Api<()> {
    let at = now();
    let flags = one::<Value>(
        db,
        "SELECT p.email,coalesce(o.progress_email,0) AS enabled
        FROM notice_preferences p LEFT JOIN notice_unread_option o ON o.account_id=p.account_id
        WHERE p.account_id=?1 AND p.category='progress'",
        &[batch.account_id.as_str().into()],
    )
    .await?;
    if !flags
        .as_ref()
        .is_some_and(|v| v["email"].as_u64() == Some(1))
    {
        return complete(db, batch, at, "cancelled", Some("disabled")).await;
    }
    if batch.cutoff.is_none()
        && !flags
            .as_ref()
            .is_some_and(|v| v["enabled"].as_u64() == Some(1))
    {
        let pending_late = one::<Value>(
            db,
            "SELECT e.id FROM notice_unread_late l JOIN notice_events e ON e.id=l.event_id
            WHERE e.account_id=?1 AND l.batch_id IS NULL LIMIT 1",
            &[batch.account_id.as_str().into()],
        )
        .await?;
        if pending_late.is_none() {
            return complete(db, batch, at, "cancelled", None).await;
        }
    }
    let quiet = one::<Quiet>(
        db,
        "SELECT start_minute,end_minute,offset_minute,timezone,revision FROM notice_quiet WHERE account_id=?",
        &[batch.account_id.as_str().into()],
    )
    .await?;
    let revision = quiet.as_ref().map_or(0, |rule| rule.revision);
    let until = delay(quiet.as_ref(), at);
    if batch.cutoff.is_none() {
        // Leave the batch open during quiet hours only while it has live
        // work. Otherwise freeze it now so all-read windows can be retired.
        if let Some(until) = until
            && one::<Value>(db, "SELECT 1 AS waiting FROM notice_delivery d
                JOIN notice_email_event x ON x.delivery_id=d.id JOIN notice_events e ON e.id=x.event_id
                WHERE d.account_id=?1 AND d.closed_at>?2 AND d.due_at<=?3 AND d.closed_at<=?3
                  AND (e.in_inbox=0 OR e.read_at IS NULL)
                  AND (EXISTS(SELECT 1 FROM notice_unread_candidate c WHERE c.id=d.id AND d.lease_until<=?3)
                    OR EXISTS(SELECT 1 FROM notice_unread_late l WHERE l.event_id=e.id AND l.batch_id IS NULL))
                LIMIT 1", &[batch.account_id.as_str().into(),ms(at.saturating_sub(MAX_DELIVERY_AGE_MS)),ms(at)]).await?.is_some()
        {
            return postpone_quiet(db, batch, until, revision).await;
        }
        // Freezing the upper event id and the member windows is one D1
        // transaction. New windows remain eligible for a later batch.
        db.batch(vec![
            stmt(db,"UPDATE notice_unread_batch SET cutoff=coalesce((SELECT max(id) FROM notice_events),0)
                WHERE id=?1 AND state='pending' AND generation=?2 AND cutoff IS NULL",
                &[batch.id.as_str().into(),ms(batch.generation)])?,
            stmt(db,"INSERT OR IGNORE INTO notice_unread_member(batch_id,delivery_id)
                SELECT b.id,d.id FROM notice_unread_batch b JOIN notice_delivery d ON d.account_id=b.account_id
                WHERE b.id=?1 AND b.state='pending' AND b.generation=?2 AND b.cutoff IS NOT NULL
                  AND d.due_at<=?3 AND d.closed_at<=?3 AND d.lease_until<=?3
                  AND EXISTS(SELECT 1 FROM notice_unread_candidate c WHERE c.id=d.id)",
                &[batch.id.as_str().into(),ms(batch.generation),ms(at)])?,
            stmt(db,"INSERT OR IGNORE INTO notice_unread_event(batch_id,event_id)
                SELECT m.batch_id,x.event_id FROM notice_unread_member m JOIN notice_email_event x ON x.delivery_id=m.delivery_id
                JOIN notice_unread_batch b ON b.id=m.batch_id
                WHERE b.id=?1 AND b.generation=?2 AND b.state='pending' AND x.event_id<=b.cutoff",
                &[batch.id.as_str().into(),ms(batch.generation)])?,
            stmt(db,"UPDATE notice_unread_late SET batch_id=?1 WHERE batch_id IS NULL AND event_id IN
                (SELECT e.id FROM notice_events e JOIN notice_unread_batch b ON b.account_id=e.account_id
                 JOIN notice_email_event x ON x.event_id=e.id JOIN notice_delivery d ON d.id=x.delivery_id
                 WHERE b.id=?1 AND b.generation=?2 AND b.state='pending' AND e.id<=b.cutoff AND d.closed_at<=?3 AND d.due_at<=?3)",
                &[batch.id.as_str().into(),ms(batch.generation),ms(at)])?,
        ]).await?;
    }
    let unread = one::<Value>(
        db,
        "SELECT 1 AS present FROM notice_unread_batch b WHERE b.id=?1 AND b.generation=?2
        AND b.state='pending' AND EXISTS(SELECT 1 FROM notice_unread_remaining r
            WHERE r.batch_id=b.id AND r.account_id=b.account_id AND r.closed_at>?3)",
        &[
            batch.id.as_str().into(),
            ms(batch.generation),
            ms(at.saturating_sub(MAX_DELIVERY_AGE_MS)),
        ],
    )
    .await?;
    if unread.is_none() {
        return complete(db, batch, at, "cancelled", Some("already_read")).await;
    }
    if let Some(until) = until {
        return postpone_quiet(db, batch, until, revision).await;
    }
    let Some(client) = mail::client(env) else {
        return complete(db, batch, at, "cancelled", Some("not_configured")).await;
    };
    let Some(origin) = value(env, "PUBLIC_ORIGIN")
        .or_else(|| value(env, "KIANA_NOTICE_LOCAL_ORIGIN"))
        .filter(|raw| safe_origin(raw))
    else {
        return complete(db, batch, at, "cancelled", Some("not_configured")).await;
    };
    let address = one::<Value>(db,"SELECT id,address FROM notice_emails WHERE account_id=?1
        AND verified_at IS NOT NULL AND blocked_at IS NULL AND (?2='' OR id=?2) ORDER BY verified_at,id LIMIT 1",
        &[batch.account_id.as_str().into(),batch.address_id.as_deref().unwrap_or_default().into()]).await?;
    let Some(address) = address else {
        return complete(db, batch, at, "cancelled", Some("no_target")).await;
    };
    let recipient_id = address["id"].as_str().ok_or(INVALID)?;
    let to = address["address"].as_str().ok_or(INVALID)?;
    let language = mail::language(db, &batch.account_id).await?;
    // A batch can cross the quiet boundary while waiting for earlier work or
    // fetching its recipient. Re-evaluate using the current clock before send.
    if let Some(until) = delay(quiet.as_ref(), now()) {
        return postpone_quiet(db, batch, until, revision).await;
    }
    // A fresh generation check also prevents an expired owner from making a
    // new decision. The adapter must deduplicate this batch id if an older
    // request had already crossed the network boundary.
    let checked = now();
    let eligible=one::<Value>(db,"UPDATE notice_unread_batch SET address_id=?3 WHERE id=?1 AND generation=?2
        AND state='pending' AND lease_until>?4
        AND NOT EXISTS(SELECT 1 FROM account_deletions a WHERE a.account_id=notice_unread_batch.account_id AND a.started_at IS NOT NULL)
        AND EXISTS(SELECT 1 FROM notice_emails n WHERE n.account_id=notice_unread_batch.account_id
          AND n.id=?3 AND n.verified_at IS NOT NULL AND n.blocked_at IS NULL)
        AND coalesce((SELECT revision FROM notice_quiet WHERE account_id=notice_unread_batch.account_id),0)=?6
        AND EXISTS(SELECT 1 FROM notice_preferences p
          WHERE p.account_id=notice_unread_batch.account_id AND p.category='progress' AND p.email=1)
        AND EXISTS(SELECT 1 FROM notice_unread_remaining r WHERE r.batch_id=notice_unread_batch.id
          AND r.account_id=notice_unread_batch.account_id AND r.closed_at>?5)
        RETURNING lease_until",
        &[batch.id.as_str().into(),ms(batch.generation),recipient_id.into(),ms(checked),ms(checked.saturating_sub(MAX_DELIVERY_AGE_MS)),ms(revision)]).await?;
    let Some(eligible) = eligible else {
        // Recheck with a fresh lease. Lost eligibility can also mean a
        // blocked address, a disabled channel or a read during preparation.
        return release(db, batch, now()).await;
    };
    let sending = now();
    if sending >= eligible["lease_until"].as_u64().ok_or(INVALID)? {
        return Ok(());
    }
    if let Some(until) = delay(quiet.as_ref(), sending) {
        return postpone_quiet(db, batch, until, revision).await;
    }
    let link = format!("{}/notices", origin.trim_end_matches('/'));
    let result = client
        .send(to, &batch.id, language, "progress", &link, recipient_id)
        .await;
    match result {
        ResultKind::Accepted => complete(db, batch, at, "sent", Some("accepted")).await,
        ResultKind::Rejected => complete(db, batch, at, "failed", Some("rejected")).await,
        ResultKind::Temporary if batch.attempts >= 4 => {
            complete(db, batch, at, "failed", Some("temporary")).await
        }
        ResultKind::Temporary => {
            run(
                db,
                "UPDATE notice_unread_batch SET attempts=attempts+1,due_at=?3,lease_until=0,quiet_original_due=NULL
                WHERE id=?1 AND generation=?2 AND state='pending' AND lease_until>?4",
                &[
                    batch.id.as_str().into(),
                    ms(batch.generation),
                    ms(at + 900_000 * (1 << batch.attempts)),
                    ms(now()),
                ],
            )
            .await?;
            Ok(())
        }
    }
}

async fn postpone_quiet(db: &D1Database, batch: &Batch, until: u64, revision: u64) -> Api<()> {
    db.batch(vec![
        stmt(db,"UPDATE notice_unread_batch SET quiet_original_due=coalesce(quiet_original_due,due_at),due_at=?3,lease_until=0
            WHERE id=?1 AND generation=?2 AND state='pending' AND lease_until>?4
            AND coalesce((SELECT revision FROM notice_quiet WHERE account_id=?5),0)=?6",
            &[batch.id.as_str().into(),ms(batch.generation),ms(until),ms(now()),batch.account_id.as_str().into(),ms(revision)])?,
        stmt(db,"UPDATE notice_unread_batch SET lease_until=0 WHERE id=?1 AND generation=?2 AND state='pending'
            AND coalesce((SELECT revision FROM notice_quiet WHERE account_id=?3),0)<>?4",
            &[batch.id.as_str().into(),ms(batch.generation),batch.account_id.as_str().into(),ms(revision)])?,
    ]).await?;
    Ok(())
}

async fn release(db: &D1Database, batch: &Batch, until: u64) -> Api<()> {
    run(db,"UPDATE notice_unread_batch SET due_at=?3,lease_until=0 WHERE id=?1 AND generation=?2 AND state='pending' AND lease_until>?4",
        &[batch.id.as_str().into(),ms(batch.generation),ms(until),ms(now())]).await?;
    Ok(())
}

async fn complete(
    db: &D1Database,
    batch: &Batch,
    at: u64,
    state: &str,
    outcome: Option<&str>,
) -> Api<()> {
    use wasm_bindgen::JsValue;
    let outcome = outcome.map_or(JsValue::NULL, Into::into);
    let checked = now();
    db.batch(vec![
        stmt(db,"UPDATE notice_delivery SET state=CASE WHEN closed_at<=?7 THEN 'cancelled' ELSE ?3 END,
            last_result=CASE WHEN closed_at<=?7 THEN 'expired' ELSE nullif(?4,'already_read') END,
            skipped_read=CASE WHEN closed_at>?7 AND ?4='already_read' THEN 1 ELSE 0 END,updated_at=?5,lease_until=0,attempts=attempts+1,quiet_original_due=NULL
            WHERE id IN (SELECT delivery_id FROM notice_unread_member WHERE batch_id=?1)
              AND EXISTS(SELECT 1 FROM notice_unread_batch WHERE id=?1 AND generation=?2 AND state='pending' AND lease_until>?6)",
            &[batch.id.as_str().into(),ms(batch.generation),state.into(),outcome,ms(at),ms(checked),ms(at.saturating_sub(MAX_DELIVERY_AGE_MS))])?,
        stmt(db,"UPDATE notice_unread_batch SET state='complete',lease_until=0,completed_at=?4 WHERE id=?1 AND generation=?2 AND state='pending' AND lease_until>?3",
            &[batch.id.as_str().into(),ms(batch.generation),ms(checked),ms(at)])?,
    ]).await?;
    Ok(())
}
