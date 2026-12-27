//! Category-only notification items, resolved dismissal and quiet-hour pruning.
use super::device::Table;
use super::*;
use kiana_pm_core::Desk;
use serde_json::Map;

const RESOLVED_KEEP_MS: u64 = 24 * 60 * 60 * 1000;

pub(super) fn safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

pub(super) fn item(kind: &str, ticket_id: &str, request_id: Option<&str>) -> Option<Value> {
    if !matches!(kind, "approval" | "accepted" | "review") || !safe_token(ticket_id) {
        return None;
    }
    let mut object = Map::new();
    object.insert("kind".into(), Value::String(kind.into()));
    object.insert("ticketId".into(), Value::String(ticket_id.into()));
    if let Some(request_id) = request_id.filter(|id| safe_token(id)) {
        object.insert("requestId".into(), Value::String(request_id.into()));
    }
    Some(Value::Object(object))
}

pub(super) fn clean_item(value: &Value) -> Option<Value> {
    let kind = value.get("kind")?.as_str()?;
    let ticket = value.get("ticketId")?.as_str()?;
    if !matches!(kind, "approval" | "accepted" | "review") || !safe_token(ticket) {
        return None;
    }
    let request = value
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|id| safe_token(id));
    item(kind, ticket, request)
}

pub(super) fn clean_items(raw: &str) -> Vec<Value> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let values: Vec<Value> = match value {
        Value::Array(items) => items,
        Value::Object(map) => map.values().cloned().collect(),
        _ => return Vec::new(),
    };
    values.iter().filter_map(clean_item).collect()
}

/// Record what was handled and drop it from the items still waiting to be
/// shown, or the browser would announce an approval that is already done.
pub(super) async fn store_resolved(
    db: &D1Database,
    desk: &str,
    at: u64,
    patch: &Map<String, Value>,
) -> Api<()> {
    let patch = kiana_json::stringify_native(&Value::Object(patch.clone()));
    let keep = item_key();
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET resolved=CASE WHEN resolved_at<? THEN ? ELSE json_patch(resolved,?) END,
            resolved_at=?,items=(SELECT json_group_array(json(value))
              FROM json_each(items) WHERE {keep} NOT IN (SELECT key FROM json_each(?)))
            WHERE desk=? AND expires_at>?",
            table.name()
        );
        run(
            db,
            &sql,
            &[
                ms(at.saturating_sub(RESOLVED_KEEP_MS)),
                patch.as_str().into(),
                patch.as_str().into(),
                ms(at),
                patch.as_str().into(),
                desk.into(),
                ms(at),
            ],
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn clear_resolved(
    db: &D1Database,
    desk: &str,
    after: &Desk,
    waiting: bool,
    reviewing: bool,
) -> Api<()> {
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET event=CASE WHEN event=urgent THEN NULL ELSE event END,
            urgent=NULL,urgent_until=0 WHERE desk=? AND revision<?
            AND ((urgent='approval' AND ?=0) OR (urgent='review' AND ?=0))",
            table.name()
        );
        run(
            db,
            &sql,
            &[
                desk.into(),
                ms(after.revision),
                ms(if waiting { 1 } else { 0 }),
                ms(if reviewing { 1 } else { 0 }),
            ],
        )
        .await?;
    }
    Ok(())
}

/// Items stay until the browser fetches them, so a later revision adds to
/// what is still waiting instead of replacing it. The newest 20 are kept.
pub(super) fn waiting_items() -> &'static str {
    "(SELECT json_group_array(json(value)) FROM (
        SELECT value FROM (SELECT value,0 AS age FROM json_each(?)
          UNION ALL SELECT value,1 FROM json_each(items))
        GROUP BY value ORDER BY min(age),value LIMIT 20))"
}

/// A ticket that needs review again is no longer handled. Without this the
/// next wake would close the new notification as an already finished one.
pub(super) async fn reopen(db: &D1Database, desk: &str, items: &[Value]) -> Api<()> {
    let items = kiana_json::stringify_native(&json!(items));
    let key = item_key();
    for table in [Table::Legacy, Table::Device] {
        let sql = format!(
            "UPDATE {} SET resolved=(SELECT json_group_object(key,json(value))
              FROM json_each(resolved) WHERE key NOT IN (SELECT {key} FROM json_each(?)))
            WHERE desk=? AND resolved<>'{{}}'",
            table.name()
        );
        run(db, &sql, &[items.as_str().into(), desk.into()]).await?;
    }
    Ok(())
}

fn item_key() -> &'static str {
    "(json_extract(value,'$.kind') || ':' || json_extract(value,'$.ticketId') || coalesce(':' || json_extract(value,'$.requestId'),''))"
}

pub(super) async fn prune_deferred(
    db: &D1Database,
    desk: &str,
    at: u64,
    patch: &Map<String, Value>,
) -> Api<()> {
    let keys: Vec<String> = patch.keys().cloned().collect();
    let keys = kiana_json::stringify_native(&json!(keys));
    for table in [Table::Legacy, Table::Device] {
        let keep = item_key();
        let sql = format!(
            "UPDATE {} SET deferred=json_set(deferred,
              '$.items',json((SELECT json_group_array(json(value))
                FROM json_each(deferred,'$.items')
                WHERE {keep} NOT IN (SELECT value FROM json_each(?)))),
              '$.urgent',CASE
                WHEN EXISTS (SELECT 1 FROM json_each(deferred,'$.items')
                  WHERE {keep} NOT IN (SELECT value FROM json_each(?))
                    AND json_extract(value,'$.kind')='approval') THEN 'approval'
                WHEN EXISTS (SELECT 1 FROM json_each(deferred,'$.items')
                  WHERE {keep} NOT IN (SELECT value FROM json_each(?))
                    AND json_extract(value,'$.kind')='review') THEN 'review'
                ELSE json_extract(deferred,'$.urgent') END)
            WHERE desk=? AND expires_at>? AND deferred_until IS NOT NULL",
            table.name()
        );
        run(
            db,
            &sql,
            &[
                keys.as_str().into(),
                keys.as_str().into(),
                keys.as_str().into(),
                desk.into(),
                ms(at),
            ],
        )
        .await?;
        let clear = format!(
            "UPDATE {} SET deferred='[]',deferred_until=NULL
            WHERE desk=? AND expires_at>? AND deferred_until IS NOT NULL
              AND json_array_length(json_extract(deferred,'$.items'))=0",
            table.name()
        );
        run(db, &clear, &[desk.into(), ms(at)]).await?;
    }
    Ok(())
}
