//! Coalesce accepted task IDs per browser. Urgent events never enter this queue.

use super::device::Table;
use super::*;
use kiana_pm_core::Desk;

const WINDOW_MS: u64 = 120_000;
const LATER_MS: u64 = 600_000;

fn interval(env: &Env, normal: u64) -> u64 {
    // Only the isolated, loopback-only push fixture has a shorter clock.
    if value(env, "PUBLIC_ORIGIN").is_none()
        && value(env, "LOCAL_PUSH_ORIGIN")
            .and_then(|s| Url::parse(&s).ok())
            .is_some_and(|url| loopback(&url))
    {
        normal / 40
    } else {
        normal
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Preference {
    Immediate,
    Digest,
    Later,
}

pub(super) async fn preference(
    db: &D1Database,
    env: &Env,
    table: Table,
    sid: &str,
    desk: &str,
    preference: Preference,
) -> Api<()> {
    let at = now();
    let changed = match preference {
        Preference::Later => {
            let until = at + interval(env, LATER_MS);
            let sql = format!(
                "UPDATE {} SET hold_until=?, due_at=CASE WHEN due_at IS NOT NULL THEN max(due_at,?) END
                WHERE session_digest=? AND desk=? AND expires_at>?",
                table.name()
            );
            run(
                db,
                &sql,
                &[ms(until), ms(until), sid.into(), desk.into(), ms(at)],
            )
            .await?
        }
        other => {
            let combine = if matches!(other, Preference::Digest) {
                1
            } else {
                0
            };
            // Already queued deliveries keep their original deadline.
            let sql = format!(
                "UPDATE {} SET combine=?, hold_until=0 WHERE session_digest=? AND desk=? AND expires_at>?",
                table.name()
            );
            run(db, &sql, &[ms(combine), sid.into(), desk.into(), ms(at)]).await?
        }
    };
    if changed == 0 {
        return Err(NOT_FOUND);
    }
    Ok(())
}

#[derive(Deserialize)]
struct Due {
    due: Option<u64>,
}

// D1 limits each compound SELECT to five terms. Group deadlines while
// still choosing the minimum in a single read.
async fn next(db: &D1Database, desk: &str) -> Api<Option<u64>> {
    Ok(one::<Due>(
        db,
        "SELECT min(due) AS due FROM (
            SELECT min(due) AS due FROM (
                SELECT min(max(due_at,pause_until)) AS due FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND due_at IS NOT NULL
                UNION ALL
                SELECT min(max(deferred_until,pause_until)) FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND deferred_until IS NOT NULL
                UNION ALL
                SELECT min(max(due_at,pause_until)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND due_at IS NOT NULL
                UNION ALL
                SELECT min(max(deferred_until,pause_until)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND deferred_until IS NOT NULL
            )
            UNION ALL
            SELECT min(due) AS due FROM (
                SELECT min(max(pause_until,pause_retry_at,?2)) AS due FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND (paused_items<>'[]' OR paused_pending<>'{}' OR paused_overflow=1)
                UNION ALL
                SELECT min(max(pause_until,pause_retry_at,?2)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND (paused_items<>'[]' OR paused_pending<>'{}' OR paused_overflow=1)
                UNION ALL
                SELECT min(max(pause_until,pause_due_retry_at,?2)) FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND (pause_due<>'{}' OR (pause_legacy_summary=1 AND pause_due_retry_at>0))
                UNION ALL
                SELECT min(max(pause_until,pause_due_retry_at,?2)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND (pause_due<>'{}' OR (pause_legacy_summary=1 AND pause_due_retry_at>0))
            )
            UNION ALL
            SELECT min(due) AS due FROM (
                SELECT min(max(pause_until,?2)) AS due FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND (paused_notice_at IS NOT NULL OR paused_quota=1)
                UNION ALL
                SELECT min(max(pause_until,?2)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND (paused_notice_at IS NOT NULL OR paused_quota=1)
            )
            UNION ALL
            SELECT min(due) AS due FROM (
                SELECT min(max(pause_until,inflight_until)) AS due FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND inflight_id IS NOT NULL
                UNION ALL
                SELECT min(max(pause_until,inflight_until)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND inflight_id IS NOT NULL
                UNION ALL
                SELECT min(max(pause_until,inflight_until)) FROM pm_push
                WHERE desk=?1 AND expires_at>?2 AND inflight_id IS NULL AND (inflight_ready=1 OR inflight_retry=1)
                UNION ALL
                SELECT min(max(pause_until,inflight_until)) FROM pm_push_device
                WHERE desk=?1 AND expires_at>?2 AND inflight_id IS NULL AND (inflight_ready=1 OR inflight_retry=1)
            )
            UNION ALL
            SELECT min(due) AS due FROM (
                SELECT min(max(t.next_at,p.pause_until)) AS due FROM pm_push_digest_transport t
                JOIN pm_push p ON t.trusted=0 AND p.session_digest=t.session_digest AND p.endpoint=t.endpoint
                JOIN browser_sessions b ON b.digest=p.session_digest
                WHERE t.desk=?1 AND p.expires_at>?2 AND b.expires_at>?2 AND t.state='queued'
                UNION ALL
                SELECT min(max(t.next_at,p.pause_until)) FROM pm_push_digest_transport t
                JOIN pm_push_device p ON t.trusted=1 AND p.session_digest=t.session_digest AND p.endpoint=t.endpoint
                WHERE t.desk=?1 AND p.expires_at>?2 AND t.state='queued'
            )
        )",
        &[desk.into(), ms(now())],
    )
    .await?
    .and_then(|item| item.due))
}

pub(in crate::service) async fn arm(state: &worker::State, db: &D1Database, desk: &str) -> Api<()> {
    if let Some(due) = next(db, desk).await? {
        let storage = state.storage();
        if storage
            .get_alarm()
            .await?
            .is_none_or(|alarm| alarm > due as i64)
        {
            storage
                .set_alarm(due.saturating_sub(now()).max(1) as i64)
                .await?;
        }
    }
    Ok(())
}

pub(super) struct Queue<'a> {
    pub(super) state: &'a worker::State,
    pub(super) env: &'a Env,
    pub(super) db: &'a D1Database,
    pub(super) desk: &'a str,
    pub(super) after: &'a Desk,
    pub(super) ids: &'a Value,
    pub(super) has_urgent: bool,
    pub(super) hold: u64,
}

pub(super) async fn queue(batch: Queue<'_>) -> Api<()> {
    let Queue {
        state,
        env,
        db,
        desk,
        after,
        ids,
        has_urgent,
        hold,
    } = batch;
    let at = now();
    let deadline = at + interval(env, WINDOW_MS);
    let patch = kiana_json::stringify_native(ids);
    let mut changed = 0;
    // Quiet hours constrain this batch, not the device's explicit Later preference.
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET pending=json_patch(pending,?),
            due_at=max(coalesce(due_at,max(hold_until,?)),?),
            revision=CASE WHEN ?=1 THEN revision ELSE ? END
            WHERE desk=? AND expires_at>? AND revision<? AND (combine=1 OR hold_until>? OR ?>?)",
            table.name()
        );
        changed += run(
            db,
            &sql,
            &[
                patch.as_str().into(),
                ms(deadline),
                ms(hold),
                ms(if has_urgent { 1 } else { 0 }),
                ms(after.revision),
                desk.into(),
                ms(at),
                ms(after.revision),
                ms(at),
                ms(hold),
                ms(at),
            ],
        )
        .await?;
    }
    if changed != 0 {
        arm(state, db, desk).await?;
    }
    Ok(())
}

fn deferred_sql(table: Table) -> String {
    let name = table.name();
    let waiting = super::items::bounded_items(
        "items", "item_overflow", "item_overflow",
        "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(deferred,'$.items')
         UNION ALL SELECT json_object('kind','accepted','ticketId',value),1,0 FROM json_each(pending)
           WHERE typeof(value)='text' AND due_at<=?3 AND pause_recover=0
         UNION ALL SELECT value,2,CAST(key AS INTEGER) FROM json_each(items)",
    );
    format!(
        "UPDATE {name} SET
        inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,inflight_until=CASE WHEN (inflight_id IS NULL AND inflight_ready=0) OR inflight_retry=1 THEN ? ELSE inflight_until END,inflight_ready=CASE WHEN inflight_id IS NULL OR inflight_retry=1 THEN 1 ELSE inflight_ready END,
        urgent=json_extract(deferred,'$.urgent'),
        event=json_extract(deferred,'$.urgent'),
        urgent_until=?,
        digest_capture=CASE WHEN due_at<=?3 AND pause_recover=0 AND pending<>'{{}}' THEN lower(hex(randomblob(16))) ELSE digest_capture END,
        digest_capture_scope=CASE WHEN due_at<=?3 AND pause_recover=0 AND pending<>'{{}}' THEN pending ELSE digest_capture_scope END,
        digest_capture_due=CASE WHEN due_at<=?3 AND pause_recover=0 AND pending<>'{{}}' THEN due_at ELSE digest_capture_due END,
        {waiting},
        delivered_count=CASE WHEN due_at<=? AND pause_recover=0 THEN
            (SELECT count(*) FROM json_each({name}.pending)) ELSE delivered_count END,
        pending=CASE WHEN due_at<=? AND pause_recover=0 THEN '{{}}' ELSE pending END,
        pause_summary=CASE WHEN pause_recover=1 AND due_at<=? THEN pause_summary ELSE pause_summary END,
        pause_recover=CASE WHEN due_at<=? AND pause_recover=0 THEN 0 ELSE pause_recover END,
        due_at=CASE WHEN due_at<=? AND pause_recover=0 THEN NULL ELSE due_at END,
        deferred='[]',deferred_until=NULL
        WHERE deferred_until IS NOT NULL AND deferred_until<=?
          AND expires_at>? AND desk=? AND pause_until<=? AND session_digest=? AND deferred=?
        RETURNING endpoint,session_digest,{} AS trusted",
        table.trusted()
    )
}

fn pending_sql(table: Table) -> String {
    let name = table.name();
    let waiting = super::items::bounded_items(
        "items",
        "item_overflow",
        "item_overflow",
        "SELECT json_object('kind','accepted','ticketId',value) AS value,0 AS age,0 AS position
           FROM json_each(pending) WHERE typeof(value)='text'
         UNION ALL SELECT value,1,CAST(key AS INTEGER) FROM json_each(items)",
    );
    format!(
        "UPDATE {name} SET event='accepted',due_at=NULL,
        digest_capture=CASE WHEN pending<>'{{}}' THEN lower(hex(randomblob(16))) ELSE digest_capture END,
        digest_capture_scope=CASE WHEN pending<>'{{}}' THEN pending ELSE digest_capture_scope END,
        digest_capture_due=CASE WHEN pending<>'{{}}' THEN due_at ELSE digest_capture_due END,
        inflight_until=CASE WHEN pending='{{}}' AND ((inflight_id IS NULL AND inflight_ready=0) OR inflight_retry=1) THEN ? ELSE inflight_until END,
        inflight_ready=CASE WHEN pending='{{}}' AND (inflight_id IS NULL OR inflight_retry=1) THEN 1 ELSE inflight_ready END,
        delivered_count=(SELECT count(*) FROM json_each({name}.pending)),
        {waiting},
        pause_summary=CASE WHEN pause_recover=1 THEN (SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(pause_summary,{name}.pending)) ORDER BY key LIMIT 20)) ELSE pause_summary END,
        pause_recover=0,pending='{{}}'
        WHERE desk=? AND expires_at>? AND due_at<=? AND pause_until<=? AND pause_recover=0
        RETURNING endpoint,session_digest,{} AS trusted, CASE WHEN delivered_count>0 THEN 1 ELSE 0 END AS digest_only",
        table.trusted()
    )
}

/// The durable alarm shares a slot with route expiration. A conditional update
/// claims each due batch once, checking the live session again at delivery time.
pub(in crate::service) async fn flush(
    state: &worker::State,
    env: &Env,
    current: &Desk,
) -> Api<Option<u64>> {
    let Some(keys) = keys(env) else {
        return Ok(None);
    };
    let db = env.d1("DB")?;
    let desk = state.id().to_string();
    let at = now();
    let mut targets = Vec::new();
    for table in [Table::Legacy, Table::Device] {
        for row in prune_due(&db, &desk, current, at, table).await? {
            let rows: Vec<Target> = stmt(
                &db,
                &deferred_sql(table),
                &[
                    ms(at + 30_000),
                    ms(at + 120_000),
                    ms(at),
                    ms(at),
                    ms(at),
                    ms(at),
                    ms(at),
                    ms(at),
                    ms(at),
                    ms(at),
                    desk.as_str().into(),
                    ms(at),
                    row.session_digest.as_str().into(),
                    row.deferred.as_str().into(),
                ],
            )?
            .all()
            .await?
            .results()?;
            targets.extend(rows);
        }
    }
    // A batch delayed by this browser's pause must pass through resume,
    // which filters against the current Desk and notification preferences.
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET pause_due=(SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(pause_due,pending)) ORDER BY key LIMIT 20)), pending='{{}}',due_at=NULL,pause_recover=0,pause_due_retry_at=max(pause_due_retry_at,?) WHERE desk=? AND expires_at>? AND pause_until<=? AND pause_recover=1 AND due_at<=?",
            table.name()
        );
        run(
            &db,
            &sql,
            &[ms(at), desk.as_str().into(), ms(at), ms(at), ms(at)],
        )
        .await?;
    }
    for table in [Table::Legacy, Table::Device] {
        let rows: Vec<Target> = stmt(
            &db,
            &pending_sql(table),
            &[
                ms(at + 30_000),
                desk.as_str().into(),
                ms(at),
                ms(at),
                ms(at),
            ],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows);
    }
    targets.extend(resume_due(&db, &desk, current, at).await?);
    targets.extend(resume(&db, env, &desk, current, at).await?);
    targets.extend(super::resume_paused_alerts(&db, env, &desk, at).await?);
    targets.extend(retry_inflight(&db, env, &desk, current, at).await?);
    for table in [Table::Legacy, Table::Device] {
        let live = if table == Table::Legacy {
            "AND EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=p.session_digest AND b.expires_at>?2)"
        } else {
            ""
        };
        let sql = format!("SELECT DISTINCT p.endpoint,p.session_digest,{} AS trusted,1 AS digest_only FROM {} p
            JOIN pm_push_digest_transport t ON t.trusted={} AND t.session_digest=p.session_digest AND t.endpoint=p.endpoint
            WHERE p.desk=?1 AND p.expires_at>?2 AND p.pause_until<=?2 AND t.state='queued' AND t.next_at<=?2 {live}", table.trusted(), table.name(), table.trusted());
        targets.extend(
            stmt(&db, &sql, &[desk.as_str().into(), ms(at)])?
                .all()
                .await?
                .results::<Target>()?,
        );
    }
    for table in [Table::Legacy, Table::Device] {
        let alerts = super::device::pending_alerts(table, "?5");
        let empty = format!(
            "UPDATE {} SET inflight_retry=0,inflight_ready=0,inflight_until=0,inflight_attempts=0
             WHERE desk=?1 AND expires_at>?2 AND pause_until<=?3 AND inflight_id IS NULL
             AND inflight_retry=1 AND inflight_until<=?4 AND items='[]' AND event IS NULL
             AND test_pending=0 AND item_overflow=0 AND pause_summary='{{}}' AND pause_legacy_summary=0
             AND NOT {alerts}",
            table.name()
        );
        run(
            &db,
            &empty,
            &[
                desk.as_str().into(),
                ms(at),
                ms(at),
                ms(at),
                ms(at.saturating_sub(NOTICE_WAKE_MS)),
            ],
        )
        .await?;
        let sql = format!(
            "UPDATE {} SET inflight_until=?+min(3600000,30000*(1 << min(inflight_attempts+1,7))),inflight_attempts=min(inflight_attempts+1,7),inflight_ready=1 WHERE desk=? AND expires_at>? AND pause_until<=? AND inflight_id IS NULL AND (inflight_ready=1 OR inflight_retry=1) AND inflight_until<=? RETURNING endpoint,session_digest,{} AS trusted",
            table.name(),
            table.trusted()
        );
        let rows: Vec<Target> = stmt(
            &db,
            &sql,
            &[ms(at), desk.as_str().into(), ms(at), ms(at), ms(at)],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows);
    }
    let mut seen: std::collections::HashMap<_, usize> = std::collections::HashMap::new();
    let mut unique: Vec<Target> = Vec::new();
    for target in targets {
        let key = (
            target.trusted,
            target.session_digest.clone(),
            target.endpoint.clone(),
        );
        if let Some(&index) = seen.get(&key) {
            unique[index].digest_only &= target.digest_only;
        } else {
            seen.insert(key, unique.len());
            unique.push(target);
        }
    }
    let targets = unique;
    let safe: Vec<_> = targets
        .into_iter()
        .filter(|target| endpoint(&target.endpoint, env).is_ok())
        .collect();
    let next_due = next(&db, &desk).await?;
    if !safe.is_empty() {
        let storage = state.storage();
        state.wait_until(async move {
            super::deliver::send_ref(&db, &keys, safe).await;
            if let Ok(Some(due)) = next(&db, &desk).await
                && storage
                    .get_alarm()
                    .await
                    .ok()
                    .flatten()
                    .is_none_or(|alarm| alarm > due as i64)
            {
                let _ = storage
                    .set_alarm(due.saturating_sub(now()).max(1) as i64)
                    .await;
            }
        });
    }
    Ok(next_due.map(|due| due.max(at.saturating_add(1_000))))
}

#[derive(Deserialize)]
struct PauseDue {
    session_digest: String,
    pause_due: String,
    pause_legacy_summary: i64,
    hold_until: u64,
}

async fn resume_due(db: &D1Database, desk: &str, current: &Desk, at: u64) -> Api<Vec<Target>> {
    let prefs = super::filter::load(db, desk).await?;
    let quiet = super::filter::quiet_until(at, &prefs);
    let mut targets = Vec::new();
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "SELECT session_digest,pause_due,pause_legacy_summary,hold_until FROM {} WHERE desk=? AND expires_at>? AND pause_until<=? AND pause_due_retry_at<=? AND (pause_due<>'{{}}' OR (pause_legacy_summary=1 AND pause_due_retry_at>0))",
            table.name()
        );
        let rows: Vec<PauseDue> = stmt(db, &sql, &[desk.into(), ms(at), ms(at), ms(at)])?
            .all()
            .await?
            .results()?;
        for row in rows {
            let mut due: Value = serde_json::from_str(&row.pause_due).unwrap_or_else(|_| json!({}));
            if let Some(map) = due.as_object_mut() {
                map.retain(|_, value| {
                    prefs.accepted
                        && value
                            .as_str()
                            .and_then(|id| current.ticket(id))
                            .is_some_and(|ticket| {
                                prefs.projects.is_empty()
                                    || ticket
                                        .project
                                        .as_deref()
                                        .is_some_and(|p| prefs.allows_project(p))
                            })
                });
            }
            let legacy =
                row.pause_legacy_summary != 0 && prefs.accepted && prefs.projects.is_empty();
            let count = due.as_object().map_or(0, |map| map.len()) + usize::from(legacy);
            let deadline = quiet.unwrap_or(0).max(row.hold_until);
            let blocked = count != 0 && deadline > at;
            let keep = if blocked { due.clone() } else { json!({}) };
            let send = if blocked { json!({}) } else { due };
            let keep = kiana_json::stringify_native(&keep);
            let send = kiana_json::stringify_native(&send);
            let missing = format!(
                "SELECT json_group_object(j.key,j.value) FROM json_each(?4) j WHERE NOT EXISTS (SELECT 1 FROM pm_push_digest_transport t JOIN json_each(t.remaining) h ON h.value=j.value WHERE t.trusted={} AND t.session_digest={}.session_digest AND t.desk={}.desk AND t.state='held')",
                table.trusted(),
                table.name(),
                table.name()
            );
            let sql = format!(
                "UPDATE {} SET pause_due=?,pause_due_retry_at=?,pause_legacy_summary=?,pause_summary=(SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(pause_summary,?)) ORDER BY key LIMIT 20)), inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END, inflight_ready=CASE WHEN ?=1 AND inflight_id IS NULL AND (?4='{{}}' OR ?3=1) THEN 1 ELSE inflight_ready END, inflight_until=CASE WHEN ?=1 AND inflight_id IS NULL AND inflight_ready=0 AND (?4='{{}}' OR ?3=1) THEN ? ELSE inflight_until END, digest_capture=CASE WHEN ({missing})<>'{{}}' THEN lower(hex(randomblob(16))) ELSE digest_capture END,digest_capture_scope=CASE WHEN ({missing})<>'{{}}' THEN ({missing}) ELSE digest_capture_scope END,digest_capture_due=CASE WHEN ({missing})<>'{{}}' THEN ?7-30000 ELSE digest_capture_due END,digest_release_scope=?4 WHERE session_digest=? AND desk=? AND expires_at>? AND pause_until<=? AND pause_due=? AND pause_legacy_summary=? RETURNING endpoint,session_digest,{} AS trusted,CASE WHEN ?4<>'{{}}' AND ?3=0 THEN 1 ELSE 0 END AS digest_only",
                table.name(),
                table.trusted()
            );
            let deliver = count != 0 && !blocked;
            let rows: Vec<Target> = stmt(
                db,
                &sql,
                &[
                    keep.as_str().into(),
                    ms(if blocked { deadline } else { 0 }),
                    ms(u64::from(legacy)),
                    send.as_str().into(),
                    ms(u64::from(deliver)),
                    ms(u64::from(deliver)),
                    ms(at + 30_000),
                    row.session_digest.as_str().into(),
                    desk.into(),
                    ms(at),
                    ms(at),
                    row.pause_due.as_str().into(),
                    ms(u64::from(row.pause_legacy_summary != 0)),
                ],
            )?
            .all()
            .await?
            .results()?;
            if deliver {
                targets.extend(rows);
            }
        }
    }
    Ok(targets)
}

#[derive(Deserialize)]
struct Paused {
    session_digest: String,
    paused_items: String,
    paused_pending: String,
    paused_overflow: i64,
    pause_retry_at: u64,
    hold_until: u64,
    combine: i64,
}

// Compare the exact snapshot when claiming: concurrent pause or new deliveries
// must remain queued for the next alarm.
async fn resume(
    db: &D1Database,
    env: &Env,
    desk: &str,
    current: &Desk,
    at: u64,
) -> Api<Vec<Target>> {
    let mut targets = Vec::new();
    let prefs = super::filter::load(db, desk).await?;
    let quiet = super::filter::quiet_until(at, &prefs);
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "SELECT session_digest,paused_items,paused_pending,paused_overflow,pause_retry_at,hold_until,combine FROM {} WHERE desk=? AND expires_at>? AND pause_until<=? AND pause_retry_at<=? AND (paused_items<>'[]' OR paused_pending<>'{{}}' OR paused_overflow=1)",
            table.name()
        );
        let rows: Vec<Paused> = stmt(db, &sql, &[desk.into(), ms(at), ms(at), ms(at)])?
            .all()
            .await?
            .results()?;
        for row in rows {
            let valid: Vec<_> = live_items(&row.paused_items, current, at)
                .into_iter()
                .filter(|item| item_allowed(item, current, &prefs))
                .collect();
            let (items, deferred): (Vec<_>, Vec<_>) = valid.into_iter().partition(|item| {
                quiet.is_none() || (item["kind"] == "approval" && prefs.urgent_exempt)
            });
            let mut pending: Value =
                serde_json::from_str(&row.paused_pending).unwrap_or_else(|_| json!({}));
            if let Some(map) = pending.as_object_mut() {
                map.retain(|_, value| {
                    prefs.accepted
                        && value
                            .as_str()
                            .and_then(|id| current.ticket(id))
                            .is_some_and(|ticket| {
                                prefs.projects.is_empty()
                                    || ticket
                                        .project
                                        .as_deref()
                                        .is_some_and(|p| prefs.allows_project(p))
                            })
                });
            }
            let wait_combine = row.combine != 0 && row.pause_retry_at == 0;
            let ordinary_due = quiet.is_none() && row.hold_until <= at && !wait_combine;
            let summary = if ordinary_due {
                pending.clone()
            } else {
                json!({})
            };
            let remain_pending = if ordinary_due { json!({}) } else { pending };
            let count = summary.as_object().map_or(0, |items| items.len()) as u64;
            let mut retry = 0;
            let held_overflow = row.paused_overflow != 0 && quiet.is_some();
            let overflow = row.paused_overflow != 0 && quiet.is_none();
            if !deferred.is_empty() || held_overflow {
                retry = quiet.unwrap_or(at + 1);
            }
            if remain_pending.as_object().is_some_and(|m| !m.is_empty()) {
                let ordinary_at = quiet.unwrap_or(0).max(row.hold_until).max(if wait_combine {
                    at + interval(env, WINDOW_MS)
                } else {
                    at + 1
                });
                retry = if retry == 0 {
                    ordinary_at
                } else {
                    retry.min(ordinary_at)
                };
            }
            let deferred_json = kiana_json::stringify_native(&Value::Array(deferred));
            let remain_json = kiana_json::stringify_native(&remain_pending);
            let summary_json = kiana_json::stringify_native(&summary);
            let event = if items.iter().any(|v| v["kind"] == "approval") {
                "approval"
            } else if items.iter().any(|v| v["kind"] == "review") {
                "review"
            } else {
                "accepted"
            };
            let encoded = kiana_json::stringify_native(&Value::Array(items.clone()));
            let waiting = super::items::bounded_items(
                "items", "item_overflow", "max(item_overflow,?28)",
                "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(CASE WHEN ?16=1 THEN ?17 ELSE '[]' END)
                 UNION ALL SELECT value,1,CAST(key AS INTEGER) FROM json_each(items)",
            );
            let sql = format!("UPDATE {} SET paused_items=?1,paused_pending=?2,pause_retry_at=?3,
                pause_summary=(SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(pause_summary,?4)) ORDER BY key LIMIT 20)),
                pause_recover=CASE WHEN due_at IS NULL THEN 0 ELSE pause_recover END,
                inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,
                inflight_ready=CASE WHEN ?5=1 AND inflight_id IS NULL AND (?19>0 OR ?28=1 OR ?4='{{}}') THEN 1 ELSE inflight_ready END,
                inflight_until=CASE WHEN ?6=1 AND inflight_id IS NULL AND inflight_ready=0 AND (?19>0 OR ?28=1 OR ?4='{{}}') THEN ?7 ELSE inflight_until END,
                event=CASE WHEN ?8=1 THEN ?9 ELSE event END,
                urgent=CASE WHEN ?10=1 AND ?11<>'accepted' THEN ?12 ELSE urgent END,
                urgent_until=CASE WHEN ?13=1 AND ?14<>'accepted' THEN ?15 ELSE urgent_until END,
                {waiting},
                delivered_count=CASE WHEN ?18=1 THEN ?19 ELSE delivered_count END,
                paused_overflow=?27,
                digest_capture=CASE WHEN ?4<>'{{}}' THEN lower(hex(randomblob(16))) ELSE digest_capture END,
                digest_capture_scope=CASE WHEN ?4<>'{{}}' THEN ?4 ELSE digest_capture_scope END,
                digest_capture_due=CASE WHEN ?4<>'{{}}' THEN ?7-30000 ELSE digest_capture_due END
                WHERE session_digest=?20 AND desk=?21 AND expires_at>?22 AND pause_until<=?23 AND pause_retry_at=?24 AND paused_items=?25 AND paused_pending=?26 AND paused_overflow=?29
                RETURNING endpoint,session_digest,{} AS trusted,CASE WHEN ?4<>'{{}}' AND ?19=0 AND ?28=0 THEN 1 ELSE 0 END AS digest_only", table.name(), table.trusted());
            let has_items = u64::from(!items.is_empty());
            let work = u64::from(has_items != 0 || count != 0);
            let deliver = u64::from(work != 0 || overflow);
            let claimed: Vec<Target> = stmt(
                db,
                &sql,
                &[
                    deferred_json.as_str().into(),
                    remain_json.as_str().into(),
                    ms(retry),
                    summary_json.as_str().into(),
                    ms(deliver),
                    ms(deliver),
                    ms(at + 30_000),
                    ms(has_items),
                    event.into(),
                    ms(work),
                    event.into(),
                    event.into(),
                    ms(work),
                    event.into(),
                    ms(at + 120_000),
                    ms(work),
                    encoded.as_str().into(),
                    ms(has_items),
                    ms(items.len() as u64),
                    row.session_digest.as_str().into(),
                    desk.into(),
                    ms(at),
                    ms(at),
                    ms(row.pause_retry_at),
                    row.paused_items.as_str().into(),
                    row.paused_pending.as_str().into(),
                    ms(u64::from(held_overflow)),
                    ms(u64::from(overflow)),
                    ms(row.paused_overflow as u64),
                ],
            )?
            .all()
            .await?
            .results()?;
            if deliver != 0 {
                targets.extend(claimed);
            }
        }
    }
    Ok(targets)
}

fn live_items(raw: &str, current: &Desk, at: u64) -> Vec<Value> {
    super::items::clean_items(raw)
        .into_iter()
        .filter(|item| {
            let Some(ticket) = item
                .get("ticketId")
                .and_then(Value::as_str)
                .and_then(|id| current.ticket(id))
            else {
                return false;
            };
            match item.get("kind").and_then(Value::as_str) {
                Some("approval") => {
                    item.get("requestId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| {
                            super::items::find_approval(ticket, id, item["instanceId"].as_str())
                                .is_some_and(|card| card.expires_at > at)
                        })
                }
                Some("accepted") => true,
                Some("review") => matches!(
                    ticket.state,
                    kiana_pm_core::State::NeedsReview | kiana_pm_core::State::Failed
                ),
                _ => false,
            }
        })
        .collect()
}

fn item_allowed(item: &Value, current: &Desk, prefs: &super::filter::Prefs) -> bool {
    let Some(ticket) = item["ticketId"].as_str().and_then(|id| current.ticket(id)) else {
        return false;
    };
    let category = match item["kind"].as_str() {
        Some("approval") => prefs.approval,
        Some("review") => prefs.review,
        Some("accepted") => prefs.accepted,
        _ => false,
    };
    let project = ticket.project.as_deref().or_else(|| {
        item["requestId"]
            .as_str()
            .and_then(|id| super::items::find_approval(ticket, id, item["instanceId"].as_str()))
            .map(|card| card.project.as_str())
            .filter(|project| !project.is_empty())
    });
    category
        && (prefs.projects.is_empty()
            || project.is_some_and(|project| prefs.allows_project(project)))
}

#[derive(Deserialize)]
struct Deferred {
    session_digest: String,
    deferred: String,
}

async fn prune_due(
    db: &D1Database,
    desk: &str,
    current: &Desk,
    at: u64,
    table: Table,
) -> Api<Vec<Deferred>> {
    let sql = format!(
        "SELECT session_digest,deferred FROM {} WHERE desk=? AND expires_at>? AND deferred_until<=? AND pause_until<=?",
        table.name()
    );
    let rows: Vec<Deferred> = stmt(db, &sql, &[desk.into(), ms(at), ms(at), ms(at)])?
        .all()
        .await?
        .results()?;
    let mut validated = Vec::new();
    let prefs = super::filter::load(db, desk).await?;
    let quiet = super::filter::quiet_until(at, &prefs);
    for row in rows {
        let value: Value = serde_json::from_str(&row.deferred).unwrap_or(Value::Null);
        let valid: Vec<_> = live_items(&kiana_json::stringify_native(&value["items"]), current, at)
            .into_iter()
            .filter(|item| item_allowed(item, current, &prefs))
            .collect();
        let (items, held): (Vec<_>, Vec<_>) = valid.into_iter().partition(|item| {
            quiet.is_none() || (item["kind"] == "approval" && prefs.urgent_exempt)
        });
        let held_json = kiana_json::stringify_native(&json!(held));
        let urgent = if items.iter().any(|v| v["kind"] == "approval") {
            "approval"
        } else {
            "review"
        };
        let updated = kiana_json::stringify_native(&json!({"urgent": urgent, "items": items}));
        let held = super::items::paused_items("?3", "paused_overflow");
        let sql = format!(
            "UPDATE {} SET deferred=?, deferred_until=CASE WHEN ?=0 THEN NULL ELSE deferred_until END, {held}, pause_retry_at=CASE WHEN ?=1 THEN max(pause_retry_at,?) ELSE pause_retry_at END WHERE session_digest=? AND desk=? AND deferred=? AND pause_until<=?",
            table.name()
        );
        let changed = run(
            db,
            &sql,
            &[
                updated.as_str().into(),
                ms(items.len() as u64),
                held_json.as_str().into(),
                ms(u64::from(!held.is_empty())),
                ms(quiet.unwrap_or(0)),
                row.session_digest.as_str().into(),
                desk.into(),
                row.deferred.as_str().into(),
                ms(at),
            ],
        )
        .await?;
        if changed == 1 && !items.is_empty() {
            validated.push(Deferred {
                session_digest: row.session_digest,
                deferred: updated,
            });
        }
    }
    Ok(validated)
}

fn legacy_summary(
    map: &serde_json::Map<String, Value>,
    items_empty: bool,
    prefs: &super::filter::Prefs,
) -> bool {
    let named_summary = ["pauseSummary", "heldSummary"].iter().any(|key| {
        map.get(*key)
            .and_then(Value::as_object)
            .is_some_and(|items| !items.is_empty())
    });
    // Older paused rows could synthesize `accepted` for the named summary
    // alone. That marker did not represent another delivery.
    let old_accepted = map.get("event").and_then(Value::as_str) == Some("accepted")
        && items_empty
        && (!named_summary
            || map
                .get("deliveryCount")
                .and_then(Value::as_u64)
                .is_some_and(|count| count > 0));
    prefs.accepted
        && prefs.projects.is_empty()
        && (old_accepted
            || map.get("pauseLegacySummary") == Some(&Value::Bool(true))
            || map.get("heldLegacy") == Some(&Value::Bool(true)))
}

#[cfg(test)]
mod pause_legacy_tests {
    use super::*;

    #[test]
    fn a_named_pause_summary_does_not_generate_anonymous_delivery() {
        let prefs = super::super::filter::Prefs::default();
        let mut body = json!({"event":"accepted","items":[],"deliveryCount":0,
            "pauseSummary":{"a":"A","b":"B"}});
        assert!(!legacy_summary(body.as_object().unwrap(), true, &prefs));
        body.as_object_mut().unwrap().remove("deliveryCount");
        assert!(!legacy_summary(body.as_object().unwrap(), true, &prefs));
        body["pauseLegacySummary"] = json!(true);
        assert!(legacy_summary(body.as_object().unwrap(), true, &prefs));
    }

    #[test]
    fn old_anonymous_delivery_obeys_current_category_and_project_scope() {
        let body = json!({"event":"accepted","items":[],"deliveryCount":3});
        let mut prefs = super::super::filter::Prefs::default();
        assert!(legacy_summary(body.as_object().unwrap(), true, &prefs));
        let mixed = json!({"event":"accepted","items":[],"deliveryCount":3,"pauseSummary":{"a":"A","b":"B"}});
        assert!(legacy_summary(mixed.as_object().unwrap(), true, &prefs));
        prefs.accepted = false;
        assert!(!legacy_summary(body.as_object().unwrap(), true, &prefs));
        prefs.accepted = true;
        prefs.projects.push("docs".into());
        assert!(!legacy_summary(body.as_object().unwrap(), true, &prefs));
        prefs.projects.clear();
        assert!(!legacy_summary(body.as_object().unwrap(), false, &prefs));
    }
}

#[derive(Deserialize)]
struct Inflight {
    session_digest: String,
    inflight_id: String,
    inflight_body: String,
    inflight_version: Option<String>,
    account_id: Option<String>,
    notice_at: Option<u64>,
    notice_generation: u64,
    quota_generation: u64,
    quota_pending: i64,
    inflight_attempts: u64,
}

async fn retry_inflight(
    db: &D1Database,
    env: &Env,
    desk: &str,
    current: &Desk,
    at: u64,
) -> Api<Vec<Target>> {
    Ok(filter_inflight(db, env, desk, current, at, None)
        .await?
        .into_iter()
        .map(|(target, _)| target)
        .collect())
}

pub(in crate::service) async fn filter_claim(
    db: &D1Database,
    env: &Env,
    desk: &str,
    current: &Desk,
    at: u64,
    claim: (bool, &str, &str),
) -> Api<Option<Value>> {
    let table = if claim.0 {
        Table::Device
    } else {
        Table::Legacy
    };
    Ok(
        filter_inflight(db, env, desk, current, at, Some((table, claim.1, claim.2)))
            .await?
            .into_iter()
            .next()
            .map(|(_, body)| body),
    )
}

async fn filter_inflight(
    db: &D1Database,
    env: &Env,
    desk: &str,
    current: &Desk,
    at: u64,
    only: Option<(Table, &str, &str)>,
) -> Api<Vec<(Target, Value)>> {
    let prefs = super::filter::load(db, desk).await?;
    let quiet = super::filter::quiet_until(at, &prefs);
    let mut targets = Vec::new();
    for table in [Table::Legacy, Table::Device] {
        if only.is_some_and(|(wanted, _, _)| wanted != table) {
            continue;
        }
        let (account, notice, quota) = if table == Table::Device {
            ("account_id", "notice_at", "quota_pending")
        } else {
            (
                "(SELECT account_id FROM browser_sessions WHERE digest=p.session_digest)",
                "(SELECT at_ms FROM notice_push_pending WHERE session_digest=p.session_digest)",
                "coalesce((SELECT pending FROM model_quota_push WHERE session_digest=p.session_digest),0)",
            )
        };
        let sql = format!(
            "SELECT session_digest,inflight_id,inflight_body,inflight_version,inflight_attempts,notice_generation,quota_generation,{account} AS account_id,{notice} AS notice_at,{quota} AS quota_pending FROM {} p WHERE desk=? AND expires_at>? AND pause_until<=? AND inflight_id IS NOT NULL AND (?=1 OR inflight_until<=?)",
            table.name()
        );
        let rows: Vec<Inflight> = stmt(
            db,
            &sql,
            &[
                desk.into(),
                ms(at),
                ms(at),
                ms(u64::from(only.is_some())),
                ms(at),
            ],
        )?
        .all()
        .await?
        .results()?;
        for row in rows {
            if only.is_some_and(|(_, sid, claim)| {
                row.session_digest != sid || row.inflight_id != claim
            }) {
                continue;
            }
            let valid_version = row
                .inflight_version
                .as_deref()
                .is_some_and(|version| version == crate::domain::digest(&row.inflight_body));
            let mut body: Value = match serde_json::from_str::<Value>(&row.inflight_body) {
                Ok(value @ Value::Object(_)) if valid_version => value,
                _ => {
                    // Keep the evidence and retry no sooner than one hour; a corrupt
                    // record must not cause a hot alarm loop or be silently discarded.
                    let sql = format!(
                        "UPDATE {} SET inflight_until=?,inflight_ready=0 WHERE session_digest=? AND desk=? AND inflight_id=? AND inflight_body=? AND inflight_version IS ?",
                        table.name()
                    );
                    run(
                        db,
                        &sql,
                        &[
                            ms(at.saturating_add(3_600_000)),
                            row.session_digest.as_str().into(),
                            desk.into(),
                            row.inflight_id.as_str().into(),
                            row.inflight_body.as_str().into(),
                            row.inflight_version
                                .as_deref()
                                .map_or(JsValue::NULL, JsValue::from_str),
                        ],
                    )
                    .await?;
                    continue;
                }
            };
            let newer_alert = (row
                .notice_at
                .is_some_and(|value| at.saturating_sub(value) < NOTICE_WAKE_MS)
                && body["noticeGeneration"].as_u64() != Some(row.notice_generation))
                || (row.quota_pending != 0
                    && body["quotaGeneration"].as_u64() != Some(row.quota_generation));
            if body["notice"] == true {
                let valid = body["noticeGeneration"].as_u64() == Some(row.notice_generation)
                    && row
                        .notice_at
                        .is_some_and(|value| at.saturating_sub(value) < NOTICE_WAKE_MS);
                body["notice"] = json!(valid);
            }
            let mut clear_quota = false;
            if body["quota"] == true {
                let generation_matches = body["quotaGeneration"].as_u64()
                    == Some(row.quota_generation)
                    && row.quota_pending != 0;
                let active = if generation_matches {
                    if let Some(account) = &row.account_id {
                        match super::super::quota::alert_still_active(db, env, account, at).await {
                            Ok(active) => active,
                            Err(_) => {
                                let sql = format!(
                                    "UPDATE {} SET inflight_until=?,inflight_ready=0 WHERE session_digest=? AND desk=? AND inflight_id=? AND inflight_body=? AND inflight_version IS ?",
                                    table.name()
                                );
                                run(
                                    db,
                                    &sql,
                                    &[
                                        ms(at + 30_000),
                                        row.session_digest.as_str().into(),
                                        desk.into(),
                                        row.inflight_id.as_str().into(),
                                        row.inflight_body.as_str().into(),
                                        row.inflight_version
                                            .as_deref()
                                            .map_or(JsValue::NULL, JsValue::from_str),
                                    ],
                                )
                                .await?;
                                continue;
                            }
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                clear_quota = generation_matches && !active;
                body["quota"] = json!(active);
            }
            let clear_quota_sql = if table == Table::Device {
                "UPDATE pm_push_device SET quota_pending=0 WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND inflight_body=?4 AND notice_generation=?5 AND quota_generation=?6 AND pause_until<=?7 AND expires_at>?7 AND inflight_version IS ?8"
            } else {
                "UPDATE model_quota_push SET pending=0 WHERE session_digest=?1 AND EXISTS (SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND inflight_body=?4 AND notice_generation=?5 AND quota_generation=?6 AND pause_until<=?7 AND expires_at>?7 AND inflight_version IS ?8)"
            };
            let clear_quota_args = [
                row.session_digest.as_str().into(),
                desk.into(),
                row.inflight_id.as_str().into(),
                row.inflight_body.as_str().into(),
                ms(row.notice_generation),
                ms(row.quota_generation),
                ms(at),
                row.inflight_version
                    .as_deref()
                    .map_or(JsValue::NULL, JsValue::from_str),
            ];
            let mut incoming = body["items"].as_array().cloned().unwrap_or_default();
            incoming.extend(body["heldItems"].as_array().cloned().unwrap_or_default());
            let raw = kiana_json::stringify_native(&json!(incoming));
            let items: Vec<Value> = live_items(&raw, current, at)
                .into_iter()
                .filter(|item| item_allowed(item, current, &prefs))
                .collect();
            let Some(map) = body.as_object_mut() else {
                return Err(INVALID);
            };
            let legacy = legacy_summary(
                map,
                !incoming.iter().any(|item| item["kind"] == "accepted"),
                &prefs,
            );
            let held_legacy = legacy && quiet.is_some();
            let visible_legacy = legacy && quiet.is_none();
            map.insert("pauseLegacySummary".into(), json!(visible_legacy));
            map.insert("heldLegacy".into(), json!(held_legacy));
            let mut summary = map
                .remove("pauseSummary")
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            if let Some(held) = map
                .remove("heldSummary")
                .and_then(|v| v.as_object().cloned())
            {
                summary.extend(held);
            }
            summary.retain(|_, value| {
                prefs.accepted
                    && value
                        .as_str()
                        .and_then(|id| current.ticket(id))
                        .is_some_and(|ticket| {
                            prefs.projects.is_empty()
                                || ticket
                                    .project
                                    .as_deref()
                                    .is_some_and(|p| prefs.allows_project(p))
                        })
            });
            let mut visible = Vec::new();
            let mut held = Vec::new();
            let mut held_summary = serde_json::Map::new();
            for item in items {
                if quiet.is_some() && !(item["kind"] == "approval" && prefs.urgent_exempt) {
                    if item["kind"] == "accepted" {
                        if let Some(id) = item["ticketId"].as_str() {
                            held_summary.insert(crate::domain::digest(id), json!(id));
                        }
                    } else {
                        held.push(item);
                    }
                } else {
                    visible.push(item);
                }
            }
            if quiet.is_some() {
                held_summary.extend(summary);
                summary = serde_json::Map::new();
            }
            let overflow = map.get("overflow") == Some(&Value::Bool(true))
                || map.get("heldOverflow") == Some(&Value::Bool(true));
            let held_overflow = overflow && quiet.is_some();
            map.insert("overflow".into(), json!(overflow && !held_overflow));
            map.insert("heldOverflow".into(), json!(held_overflow));
            let is_held =
                !held.is_empty() || !held_summary.is_empty() || held_legacy || held_overflow;
            let held_json = kiana_json::stringify_native(&json!(held));
            let held_summary_json = kiana_json::stringify_native(&json!(held_summary));
            if visible.is_empty()
                && matches!(
                    map.get("event").and_then(Value::as_str),
                    Some("approval" | "review" | "accepted")
                )
            {
                map.insert("event".into(), Value::Null);
                map.insert("urgent".into(), Value::Null);
            }
            map.insert("items".into(), Value::Array(visible));
            map.insert(
                "pauseSummaryCount".into(),
                json!(summary.len() + usize::from(visible_legacy)),
            );
            map.insert("pauseSummary".into(), Value::Object(summary));
            map.insert(
                "heldItems".into(),
                serde_json::from_str(&held_json).unwrap_or_else(|_| json!([])),
            );
            map.insert(
                "heldSummary".into(),
                serde_json::from_str(&held_summary_json).unwrap_or_else(|_| json!({})),
            );
            map.insert("heldUntil".into(), json!(quiet.unwrap_or(0)));
            let has_content = body["items"].as_array().is_some_and(|v| !v.is_empty())
                || body["pauseSummary"]
                    .as_object()
                    .is_some_and(|v| !v.is_empty())
                || body["pauseLegacySummary"] == true
                || body["test"] == true
                || body["notice"] == true
                || body["quota"] == true
                || body["event"].as_str().is_some()
                || body["overflow"] == true;
            if !has_content {
                // Nothing may be shown now. Return held content to the regular
                // queues in the same CAS that clears the claim; new producers survive.
                let parked = super::items::paused_items("?1", "max(paused_overflow,?19)");
                let sql = format!(
                    "UPDATE {} SET {parked}, paused_pending=(SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(paused_pending,?2)) ORDER BY key LIMIT 20)), pause_retry_at=CASE WHEN ?3=1 THEN max(pause_retry_at,?4) ELSE pause_retry_at END, pause_legacy_summary=max(pause_legacy_summary,?5), pause_due_retry_at=CASE WHEN ?6=1 THEN max(pause_due_retry_at,?7) ELSE pause_due_retry_at END, inflight_id=NULL,inflight_body=NULL,inflight_version=NULL,inflight_attempts=0,inflight_retry=0,inflight_until=CASE WHEN ?8=1 OR event IS NOT NULL OR items<>'[]' OR pause_summary<>'{{}}' OR test_pending=1 OR item_overflow=1 THEN ?9 ELSE 0 END,inflight_ready=CASE WHEN ?10=1 OR event IS NOT NULL OR items<>'[]' OR pause_summary<>'{{}}' OR test_pending=1 OR item_overflow=1 THEN 1 ELSE 0 END WHERE session_digest=?11 AND desk=?12 AND pause_until<=?13 AND inflight_id=?14 AND inflight_body=?15 AND inflight_version IS ?16 AND notice_generation=?17 AND quota_generation=?18",
                    table.name()
                );
                let update = stmt(
                    db,
                    &sql,
                    &[
                        held_json.as_str().into(),
                        held_summary_json.as_str().into(),
                        ms(u64::from(is_held)),
                        ms(quiet.unwrap_or(0)),
                        ms(u64::from(held_legacy)),
                        ms(u64::from(held_legacy)),
                        ms(quiet.unwrap_or(0)),
                        ms(u64::from(newer_alert)),
                        ms(at + 30_000),
                        ms(u64::from(newer_alert)),
                        row.session_digest.as_str().into(),
                        desk.into(),
                        ms(at),
                        row.inflight_id.as_str().into(),
                        row.inflight_body.as_str().into(),
                        row.inflight_version
                            .as_deref()
                            .map_or(JsValue::NULL, JsValue::from_str),
                        ms(row.notice_generation),
                        ms(row.quota_generation),
                        ms(u64::from(held_overflow)),
                    ],
                )?;
                if clear_quota {
                    db.batch(vec![stmt(db, clear_quota_sql, &clear_quota_args)?, update])
                        .await?;
                } else {
                    update.run().await?;
                }
                continue;
            }
            let encoded = kiana_json::stringify_native(&body);
            let version = crate::domain::digest(&encoded);
            let next_attempt = if only.is_some() {
                row.inflight_attempts
            } else {
                row.inflight_attempts.saturating_add(1).min(7)
            };
            let delay = 30_000u64
                .saturating_mul(1u64 << next_attempt.min(7))
                .min(3_600_000);
            let due = at.saturating_add(delay);
            let sql = format!(
                "UPDATE {} SET inflight_body=?,inflight_version=?,inflight_until=?,inflight_ready=?,inflight_attempts=? WHERE session_digest=? AND desk=? AND expires_at>? AND pause_until<=? AND inflight_id=? AND inflight_body=? AND inflight_version IS ? AND notice_generation=? AND quota_generation=? AND inflight_attempts=? AND (?=1 OR inflight_until<=?) RETURNING endpoint,session_digest,{} AS trusted",
                table.name(),
                table.trusted()
            );
            let update = stmt(
                db,
                &sql,
                &[
                    encoded.as_str().into(),
                    version.as_str().into(),
                    ms(due),
                    ms(u64::from(only.is_none())),
                    ms(next_attempt),
                    row.session_digest.as_str().into(),
                    desk.into(),
                    ms(at),
                    ms(at),
                    row.inflight_id.as_str().into(),
                    row.inflight_body.as_str().into(),
                    row.inflight_version
                        .as_deref()
                        .map_or(JsValue::NULL, JsValue::from_str),
                    ms(row.notice_generation),
                    ms(row.quota_generation),
                    ms(row.inflight_attempts),
                    ms(u64::from(only.is_some())),
                    ms(at),
                ],
            )?;
            let changed: Vec<Target> = if clear_quota {
                let results = db
                    .batch(vec![stmt(db, clear_quota_sql, &clear_quota_args)?, update])
                    .await?;
                results.get(1).ok_or(INVALID)?.results()?
            } else {
                update.all().await?.results()?
            };
            targets.extend(changed.into_iter().map(|target| (target, body.clone())));
        }
    }
    Ok(targets)
}
