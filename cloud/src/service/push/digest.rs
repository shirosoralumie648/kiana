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

async fn next(db: &D1Database, desk: &str) -> Api<Option<u64>> {
    Ok(one::<Due>(
        db,
        "SELECT min(due) AS due FROM (
            SELECT min(due_at) AS due FROM pm_push
            WHERE desk=?1 AND expires_at>?2 AND due_at IS NOT NULL
            UNION ALL
            SELECT min(deferred_until) FROM pm_push
            WHERE desk=?1 AND expires_at>?2 AND deferred_until IS NOT NULL
            UNION ALL
            SELECT min(due_at) FROM pm_push_device
            WHERE desk=?1 AND expires_at>?2 AND due_at IS NOT NULL
            UNION ALL
            SELECT min(deferred_until) FROM pm_push_device
            WHERE desk=?1 AND expires_at>?2 AND deferred_until IS NOT NULL
        )",
        &[desk.into(), ms(now())],
    )
    .await?
    .and_then(|item| item.due))
}

pub(super) async fn arm(state: &worker::State, db: &D1Database, desk: &str) -> Api<()> {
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
    format!(
        "UPDATE {name} SET
        urgent=json_extract(deferred,'$.urgent'),
        event=json_extract(deferred,'$.urgent'),
        urgent_until=?,
        items=(SELECT json_group_array(json(value)) FROM (SELECT value FROM (
            SELECT value,0 AS age FROM json_each({name}.deferred,'$.items')
            UNION ALL
            SELECT json_object('kind','accepted','ticketId',value),1
            FROM json_each({name}.pending)
            WHERE typeof(value)='text' AND {name}.due_at<=?
            UNION ALL
            SELECT value,2 FROM json_each({name}.items)
        ) GROUP BY value ORDER BY min(age),value LIMIT 20)),
        delivered_count=CASE WHEN due_at<=? THEN
            (SELECT count(*) FROM json_each({name}.pending)) ELSE delivered_count END,
        pending=CASE WHEN due_at<=? THEN '{{}}' ELSE pending END,
        due_at=CASE WHEN due_at<=? THEN NULL ELSE due_at END,
        deferred='[]',deferred_until=NULL
        WHERE deferred_until IS NOT NULL AND deferred_until<=?
          AND expires_at>? AND desk=?
        RETURNING endpoint,session_digest,{} AS trusted",
        table.trusted()
    )
}

fn pending_sql(table: Table) -> String {
    let name = table.name();
    format!(
        "UPDATE {name} SET event='accepted',due_at=NULL,
        delivered_count=(SELECT count(*) FROM json_each({name}.pending)),
        items=(SELECT json_group_array(json(value)) FROM (SELECT value FROM (
            SELECT json_object('kind','accepted','ticketId',value) AS value,0 AS age
            FROM json_each({name}.pending) WHERE typeof(value)='text'
            UNION ALL
            SELECT value,1 FROM json_each({name}.items)
        ) GROUP BY value ORDER BY min(age),value LIMIT 20)),
        pending='{{}}'
        WHERE desk=? AND expires_at>? AND due_at<=?
        RETURNING endpoint,session_digest,{} AS trusted",
        table.trusted()
    )
}

/// The durable alarm shares a slot with route expiration. A conditional update
/// claims each due batch once, checking the live session again at delivery time.
pub(in crate::service) async fn flush(state: &worker::State, env: &Env) -> Api<Option<u64>> {
    let Some(keys) = keys(env) else {
        return Ok(None);
    };
    let db = env.d1("DB")?;
    let desk = state.id().to_string();
    let at = now();
    let mut targets = Vec::new();
    for table in [Table::Legacy, Table::Device] {
        let rows: Vec<Target> = stmt(
            &db,
            &deferred_sql(table),
            &[
                ms(at + 120_000),
                ms(at),
                ms(at),
                ms(at),
                ms(at),
                ms(at),
                ms(at),
                desk.as_str().into(),
            ],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows);
    }
    for table in [Table::Legacy, Table::Device] {
        let rows: Vec<Target> = stmt(
            &db,
            &pending_sql(table),
            &[desk.as_str().into(), ms(at), ms(at)],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows);
    }
    let next_due = next(&db, &desk).await;
    super::deliver::deliver(state, env, db, keys, targets);
    next_due
}
