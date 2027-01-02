//! Turn a saved Desk revision into a category-only wake and per-ticket items.
//! Project names, commands and code never enter notifications.
use super::device::Table;
use super::filter::{self, Prefs};
pub(super) use super::items::clean_items;
use super::items::{
    clear_resolved, find_approval, item, key, prune_deferred, reopen, safe_token, store_resolved,
    waiting_approval, waiting_items,
};
use super::*;
use kiana_pm_core::{Desk, State};
use serde_json::Map;

struct Signal {
    kind: &'static str,
    ticket_id: String,
    request_id: Option<String>,
    instance_id: Option<String>,
    project: Option<String>,
}

fn signals(before: &Desk, after: &Desk) -> Vec<Signal> {
    let mut found = Vec::new();
    for task in &after.tickets {
        let old = before.ticket(&task.task_id);
        for card in &task.approvals {
            if waiting_approval(task, card)
                && old.is_none_or(|ticket| {
                    find_approval(ticket, &card.request_id, card.instance_id.as_deref()).is_none()
                })
            {
                let project = task
                    .project
                    .clone()
                    .or_else(|| (!card.project.is_empty()).then(|| card.project.clone()));
                found.push(Signal {
                    kind: "approval",
                    ticket_id: task.task_id.clone(),
                    request_id: Some(card.request_id.clone()),
                    instance_id: card.instance_id.clone(),
                    project,
                });
            }
        }
        if old.is_some_and(|ticket| ticket.state == task.state) {
            continue;
        }
        match task.state {
            State::Accepted | State::AcceptedManual => found.push(Signal {
                kind: "accepted",
                ticket_id: task.task_id.clone(),
                request_id: None,
                instance_id: None,
                project: task.project.clone(),
            }),
            State::NeedsReview | State::Failed => found.push(Signal {
                kind: "review",
                ticket_id: task.task_id.clone(),
                request_id: None,
                instance_id: None,
                project: task.project.clone(),
            }),
            _ => {}
        }
    }
    found
}

fn resolved_patch(before: &Desk, after: &Desk, prefs: &Prefs) -> Map<String, Value> {
    let mut patch = Map::new();
    let keep = |kind: &'static str, project: Option<&str>| {
        let signal = Signal {
            kind,
            ticket_id: String::new(),
            request_id: None,
            instance_id: None,
            project: project.map(str::to_string),
        };
        allowed(&signal, prefs)
    };
    for ticket in &before.tickets {
        let now = after.ticket(&ticket.task_id);
        let project = ticket.project.as_deref();
        for card in &ticket.approvals {
            let project = project.or((!card.project.is_empty()).then_some(card.project.as_str()));
            if waiting_approval(ticket, card)
                && now.is_none_or(|current| {
                    find_approval(current, &card.request_id, card.instance_id.as_deref()).is_none()
                })
                && keep("approval", project)
                && let Some(value) = item(
                    "approval",
                    &ticket.task_id,
                    Some(&card.request_id),
                    card.instance_id.as_deref(),
                )
            {
                patch.insert(key(&value), value);
            }
        }
        if matches!(ticket.state, State::NeedsReview | State::Failed)
            && keep("review", project)
            && now
                .is_none_or(|current| !matches!(current.state, State::NeedsReview | State::Failed))
            && let Some(value) = item("review", &ticket.task_id, None, None)
        {
            patch.insert(key(&value), value);
        }
    }
    patch
}

fn allowed(signal: &Signal, prefs: &Prefs) -> bool {
    let category = match signal.kind {
        "approval" => prefs.approval,
        "accepted" => prefs.accepted,
        "review" => prefs.review,
        _ => false,
    };
    if !category {
        return false;
    }
    prefs.projects.is_empty()
        || signal
            .project
            .as_deref()
            .is_some_and(|project| prefs.allows_project(project))
}

fn hint(before: &Desk, after: &Desk) -> Option<String> {
    after
        .tickets
        .iter()
        .rev()
        .find(|ticket| {
            let previous = before.ticket(&ticket.task_id);
            previous
                .is_none_or(|past| past.state != ticket.state || past.approvals != ticket.approvals)
                && (matches!(
                    ticket.state,
                    State::Accepted | State::AcceptedManual | State::NeedsReview | State::Failed
                ) || !ticket.approvals.is_empty())
        })
        .map(|ticket| ticket.task_id.clone())
        .filter(|id| safe_token(id))
}

fn js_hint(hint: Option<&str>) -> JsValue {
    hint.map_or(JsValue::NULL, Into::into)
}

async fn defer_urgent(
    state: &worker::State,
    db: &D1Database,
    desk: &str,
    after: &Desk,
    event: &str,
    items: &Value,
    until: u64,
) -> Api<()> {
    let at = now();
    let fresh = kiana_json::stringify_native(&json!({"urgent": event, "items": items}));
    let items = kiana_json::stringify_native(items);
    let waiting = waiting_items("?15");
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET
            deferred=CASE WHEN deferred_until IS NOT NULL AND deferred_until>? THEN
              json_object('urgent',CASE WHEN ?='approval' OR json_extract(deferred,'$.urgent')='approval'
                THEN 'approval' ELSE ? END,
                'items',json((SELECT json_group_array(json(value)) FROM (
                  SELECT value FROM json_each(deferred,'$.items')
                  UNION SELECT value FROM json_each(?))))) ELSE ? END,
            deferred_until=CASE WHEN deferred_until IS NOT NULL AND deferred_until>?
                THEN max(deferred_until,?) ELSE ? END,
            event=CASE WHEN ?='approval' OR (deferred_until IS NOT NULL AND deferred_until>?
                AND json_extract(deferred,'$.urgent')='approval') THEN 'approval' ELSE ? END,
            urgent=CASE WHEN ?='approval' OR (deferred_until IS NOT NULL AND deferred_until>?
                AND json_extract(deferred,'$.urgent')='approval') THEN 'approval' ELSE ? END,
            urgent_until=0,{waiting},revision=?,delivered_count=0
            WHERE desk=? AND expires_at>? AND revision<?",
            table.name()
        );
        run(
            db,
            &sql,
            &[
                ms(at),
                event.into(),
                event.into(),
                items.as_str().into(),
                fresh.as_str().into(),
                ms(at),
                ms(until),
                ms(until),
                event.into(),
                ms(at),
                event.into(),
                event.into(),
                ms(at),
                event.into(),
                items.as_str().into(),
                ms(after.revision),
                desk.into(),
                ms(at),
                ms(after.revision),
            ],
        )
        .await?;
    }
    digest::arm(state, db, desk).await
}

// The update queues every arrival. A browser already displaying a claim
// cannot read another one until its ACK (or lease recovery) re-arms delivery.
#[derive(Deserialize)]
struct ImmediateTarget {
    endpoint: Option<String>,
    session_digest: String,
    trusted: i64,
}

impl ImmediateTarget {
    fn ready(self) -> Option<Target> {
        Some(Target {
            endpoint: self.endpoint?,
            session_digest: self.session_digest,
            trusted: self.trusted,
            digest_only: 0,
        })
    }
}

async fn immediate_urgent(
    db: &D1Database,
    desk: &str,
    after: &Desk,
    event: &str,
    items: &Value,
    ticket_hint: Option<&str>,
) -> Api<Vec<Target>> {
    let at = now();
    let items = kiana_json::stringify_native(items);
    let mut targets = Vec::new();
    let waiting = waiting_items("?6");
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?,delivered_count=0,
            inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,inflight_until=CASE WHEN (inflight_id IS NULL AND inflight_ready=0) OR inflight_retry=1 THEN ? ELSE inflight_until END,inflight_ready=CASE WHEN inflight_id IS NULL OR inflight_retry=1 THEN 1 ELSE inflight_ready END,
            {waiting},ticket_hint=?
            WHERE desk=? AND expires_at>? AND revision<? AND pause_until<=?
            RETURNING CASE WHEN inflight_ready=1 THEN endpoint END AS endpoint,session_digest,{} AS trusted",
            table.name(),
            table.trusted()
        );
        let rows: Vec<ImmediateTarget> = stmt(
            db,
            &sql,
            &[
                event.into(),
                event.into(),
                ms(at + 120_000),
                ms(after.revision),
                ms(at + 30_000),
                items.as_str().into(),
                js_hint(ticket_hint),
                desk.into(),
                ms(at),
                ms(after.revision),
                ms(at),
            ],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows.into_iter().filter_map(ImmediateTarget::ready));
    }
    Ok(targets)
}

async fn immediate_accepted(
    db: &D1Database,
    desk: &str,
    after: &Desk,
    count: u64,
    items: &Value,
    ticket_hint: Option<&str>,
) -> Api<Vec<Target>> {
    let at = now();
    let items = kiana_json::stringify_native(items);
    let mut targets = Vec::new();
    let waiting = waiting_items("?4");
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET event='accepted',revision=?,delivered_count=?,
            inflight_attempts=CASE WHEN inflight_id IS NULL AND inflight_ready=0 THEN 0 ELSE inflight_attempts END,inflight_until=CASE WHEN (inflight_id IS NULL AND inflight_ready=0) OR inflight_retry=1 THEN ? ELSE inflight_until END,inflight_ready=CASE WHEN inflight_id IS NULL OR inflight_retry=1 THEN 1 ELSE inflight_ready END,
            {waiting},ticket_hint=?
            WHERE desk=? AND expires_at>? AND revision<? AND combine=0 AND hold_until<=? AND pause_until<=?
            RETURNING CASE WHEN inflight_ready=1 THEN endpoint END AS endpoint,session_digest,{} AS trusted",
            table.name(),
            table.trusted()
        );
        let rows: Vec<ImmediateTarget> = stmt(
            db,
            &sql,
            &[
                ms(after.revision),
                ms(count),
                ms(at + 30_000),
                items.as_str().into(),
                js_hint(ticket_hint),
                desk.into(),
                ms(at),
                ms(after.revision),
                ms(at),
                ms(at),
            ],
        )?
        .all()
        .await?
        .results()?;
        targets.extend(rows.into_iter().filter_map(ImmediateTarget::ready));
    }
    Ok(targets)
}

struct Delivery {
    desk: String,
    urgent: Option<&'static str>,
    urgent_items: Vec<Value>,
    accepted_items: Vec<Value>,
    count: u64,
    hint: Option<String>,
}

async fn finish(
    state: &worker::State,
    env: &Env,
    db: D1Database,
    keys: Keys,
    after: &Desk,
    delivery: Delivery,
) -> Api<()> {
    let Delivery {
        desk,
        urgent,
        urgent_items,
        accepted_items,
        count,
        hint,
    } = delivery;
    let urgent_json = Value::Array(urgent_items);
    if let Some(event) = urgent {
        let targets =
            immediate_urgent(&db, &desk, after, event, &urgent_json, hint.as_deref()).await?;
        digest::arm(state, &db, &desk).await?;
        super::deliver::deliver(state, env, db, keys, targets);
        return Ok(());
    }
    if count != 0 {
        let targets = immediate_accepted(
            &db,
            &desk,
            after,
            count,
            &Value::Array(accepted_items),
            hint.as_deref(),
        )
        .await?;
        digest::arm(state, &db, &desk).await?;
        super::deliver::deliver(state, env, db, keys, targets);
    }
    Ok(())
}

pub(in crate::service) async fn notify(
    state: &worker::State,
    env: &Env,
    before: &Desk,
    after: &Desk,
) -> Api<()> {
    let desk = state.id().to_string();
    let db = env.d1("DB")?;
    let prefs = filter::load(&db, &desk).await?;
    let all = signals(before, after);
    let patch = resolved_patch(before, after, &prefs);
    let filtered: Vec<_> = all
        .into_iter()
        .filter(|signal| allowed(signal, &prefs))
        .collect();
    let urgent_items: Vec<Value> = filtered
        .iter()
        .filter(|signal| matches!(signal.kind, "approval" | "review"))
        .filter_map(|signal| {
            item(
                signal.kind,
                &signal.ticket_id,
                signal.request_id.as_deref(),
                signal.instance_id.as_deref(),
            )
        })
        .collect();
    let urgent = if filtered.iter().any(|signal| signal.kind == "approval") {
        Some("approval")
    } else if filtered.iter().any(|signal| signal.kind == "review") {
        Some("review")
    } else {
        None
    };
    let mut accepted = Map::new();
    for signal in filtered.iter().filter(|signal| signal.kind == "accepted") {
        accepted.insert(
            crate::domain::digest(&signal.ticket_id),
            Value::String(signal.ticket_id.clone()),
        );
    }
    let count = accepted.len() as u64;
    let accepted_items: Vec<Value> = filtered
        .iter()
        .filter(|signal| signal.kind == "accepted")
        .filter_map(|signal| item("accepted", &signal.ticket_id, None, None))
        .collect();
    let waiting = |desk: &Desk| {
        desk.tickets
            .iter()
            .any(|t| t.approvals.iter().any(|card| waiting_approval(t, card)))
    };
    let reviewing = |desk: &Desk| {
        desk.tickets
            .iter()
            .any(|t| matches!(t.state, State::NeedsReview | State::Failed))
    };
    let resolved = urgent.is_none()
        && ((waiting(before) && !waiting(after)) || (reviewing(before) && !reviewing(after)));
    if !resolved && urgent.is_none() && count == 0 && patch.is_empty() {
        return Ok(());
    }
    let Some(keys) = keys(env) else { return Ok(()) };
    let at = now();
    let quiet = filter::quiet_until(at, &prefs);
    if !patch.is_empty() {
        store_resolved(&db, &desk, at, &patch).await?;
        prune_deferred(&db, &desk, at, &patch).await?;
    }
    if !urgent_items.is_empty() {
        reopen(&db, &desk, &urgent_items).await?;
    }
    if resolved {
        clear_resolved(&db, &desk, after, waiting(after), reviewing(after)).await?;
    }
    if count != 0 {
        let result = digest::queue(digest::Queue {
            state,
            env,
            db: &db,
            desk: &desk,
            after,
            ids: &Value::Object(accepted.clone()),
            has_urgent: urgent.is_some(),
            hold: quiet.unwrap_or(0),
        })
        .await;
        // A digest failure must never suppress an approval in the same revision.
        if urgent.is_none() {
            result?;
        }
    }
    // Keep paused deliveries separate from the desk quiet-hours and Later queues.
    // This allows an early resume without changing either original deadline.
    let pause_urgent =
        urgent.is_some_and(|event| quiet.is_none() || (event == "approval" && prefs.urgent_exempt));
    let paused_items = if pause_urgent {
        kiana_json::stringify_native(&Value::Array(urgent_items.clone()))
    } else {
        "[]".to_string()
    };
    let paused_pending = if quiet.is_none() {
        kiana_json::stringify_native(&Value::Object(accepted.clone()))
    } else {
        "{}".to_string()
    };
    if pause_urgent || (count != 0 && quiet.is_none()) {
        let waiting = super::items::bounded_items(
            "paused_items",
            "paused_overflow",
            "paused_overflow",
            "SELECT value,0 AS age,-CAST(key AS INTEGER) AS position FROM json_each(?1)
             UNION ALL SELECT value,1,CAST(key AS INTEGER) FROM json_each(paused_items)",
        );
        for table in [Table::Legacy, Table::Device] {
            let sql = format!(
                "UPDATE {} SET {waiting},
                paused_pending=CASE WHEN combine=0 AND hold_until<=? THEN (SELECT json_group_object(key,value) FROM (SELECT key,value FROM json_each(json_patch(paused_pending,?)) ORDER BY key LIMIT 20)) ELSE paused_pending END
                WHERE desk=? AND expires_at>? AND pause_until>? AND revision<?",
                table.name()
            );
            run(
                &db,
                &sql,
                &[
                    paused_items.as_str().into(),
                    ms(at),
                    paused_pending.as_str().into(),
                    desk.as_str().into(),
                    ms(at),
                    ms(at),
                    ms(after.revision),
                ],
            )
            .await?;
        }
        digest::arm(state, &db, &desk).await?;
    }
    let hint = hint(before, after);
    if let Some(event) = urgent {
        let delayed = quiet.is_some() && !(event == "approval" && prefs.urgent_exempt);
        if delayed {
            let urgent_json = Value::Array(urgent_items);
            defer_urgent(
                state,
                &db,
                &desk,
                after,
                event,
                &urgent_json,
                quiet.unwrap_or(at),
            )
            .await?;
            return Ok(());
        }
    }
    finish(
        state,
        env,
        db,
        keys,
        after,
        Delivery {
            desk,
            urgent,
            urgent_items,
            accepted_items,
            count,
            hint,
        },
    )
    .await
}
