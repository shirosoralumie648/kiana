//! Coalesce accepted task IDs per browser. Urgent events never enter this queue.

use super::*;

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
    sid: &str,
    desk: &str,
    preference: Preference,
) -> Api<()> {
    let at = now();
    let changed = match preference {
        Preference::Later => {
            let until = at + interval(env, LATER_MS);
            run(db, "UPDATE pm_push SET hold_until=?, due_at=CASE WHEN due_at IS NOT NULL THEN max(due_at,?) END
                WHERE session_digest=? AND desk=? AND expires_at>?",
                &[ms(until),ms(until),sid.into(),desk.into(),ms(at)]).await?
        }
        other => {
            let combine = u64::from(matches!(other, Preference::Digest));
            // Already queued deliveries keep their original deadline.
            run(db,"UPDATE pm_push SET combine=?, hold_until=0 WHERE session_digest=? AND desk=? AND expires_at>?",
                &[ms(combine),sid.into(),desk.into(),ms(at)]).await?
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
    Ok(one::<Due>(db, "SELECT min(due_at) AS due FROM pm_push WHERE desk=? AND expires_at>? AND due_at IS NOT NULL",
        &[desk.into(),ms(now())]).await?.and_then(|item|item.due))
}

pub(super) async fn queue(
    state: &worker::State,
    env: &Env,
    db: &D1Database,
    desk: &str,
    after: &Desk,
    ids: &Value,
    has_urgent: bool,
) -> Api<()> {
    let at = now();
    let deadline = at + interval(env, WINDOW_MS);
    let count = run(
        db,
        "UPDATE pm_push SET pending=json_patch(pending,?),
        due_at=coalesce(due_at,max(hold_until,?)), revision=CASE WHEN ?=1 THEN revision ELSE ? END
        WHERE desk=? AND expires_at>? AND revision<? AND (combine=1 OR hold_until>?)",
        &[
            kiana_json::stringify_native(ids).into(),
            ms(deadline),
            ms(u64::from(has_urgent)),
            ms(after.revision),
            desk.into(),
            ms(at),
            ms(after.revision),
            ms(at),
        ],
    )
    .await?;
    if count != 0
        && let Some(due) = next(db, desk).await?
    {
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

/// The durable alarm shares a slot with route expiration. A conditional update
/// claims each due batch once, checking the live session again at delivery time.
pub(in crate::service) async fn flush(state: &worker::State, env: &Env) -> Api<Option<u64>> {
    let Some(keys) = keys(env) else {
        return Ok(None);
    };
    let db = env.d1("DB")?;
    let desk = state.id().to_string();
    let at = now();
    let targets = stmt(
        &db,
        "UPDATE pm_push SET event='accepted', due_at=NULL,
        delivered_count=(SELECT count(*) FROM json_each(pm_push.pending)), pending='{}'
        WHERE desk=? AND expires_at>? AND due_at<=? RETURNING endpoint,session_digest",
        &[desk.as_str().into(), ms(at), ms(at)],
    )?
    .all()
    .await?
    .results::<Target>()?;
    let next_due = next(&db, &desk).await;
    deliver(state, env, db, keys, targets);
    next_due
}
