//! Trusted push devices belong to the account, not to a browser session.
//! The device token lives in an HttpOnly cookie and is stored only as a digest.
use super::*;
use crate::domain::{digest, nonce, safe_label, valid_id};
use crate::service::auth::{COOKIE, PUSH_COOKIE};

pub(super) const TRUST_TTL: u64 = 90 * 24 * 60 * 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Table {
    Legacy,
    Device,
}

impl Table {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Legacy => "pm_push",
            Self::Device => "pm_push_device",
        }
    }

    pub(super) fn trusted(self) -> i64 {
        if matches!(self, Self::Device) { 1 } else { 0 }
    }
}

#[derive(Clone)]
pub(super) struct Selection {
    pub(super) table: Table,
    pub(super) sid: String,
    pub(super) desk: String,
    pub(super) device_id: Option<String>,
}

#[derive(Deserialize)]
struct Selected {
    id: String,
    desk: String,
}

/// Read-only alert snapshot for the common inflight wake. The generations
/// belong in inflight_body and are compared again when acknowledging it.
#[derive(Deserialize)]
struct Count {
    n: i64,
}

#[derive(Default, Deserialize)]
pub(super) struct AlertSnapshot {
    pub(super) notice: i64,
    pub(super) quota: i64,
    pub(super) notice_generation: u64,
    pub(super) quota_generation: u64,
}

pub(super) async fn peek_alerts(db: &D1Database, selection: &Selection) -> Api<AlertSnapshot> {
    let sql = if selection.table == Table::Device {
        "SELECT CASE WHEN notice_at>?2 THEN 1 ELSE 0 END AS notice,
          CASE WHEN quota_pending=1 THEN 1 ELSE 0 END AS quota,notice_generation,quota_generation
          FROM pm_push_device WHERE session_digest=?1"
    } else {
        "SELECT CASE WHEN EXISTS(SELECT 1 FROM notice_push_pending n WHERE n.session_digest=p.session_digest AND n.at_ms>?2) THEN 1 ELSE 0 END AS notice,
          CASE WHEN EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=p.session_digest AND q.pending=1) THEN 1 ELSE 0 END AS quota,
          notice_generation,quota_generation FROM pm_push p WHERE session_digest=?1"
    };
    Ok(one(
        db,
        sql,
        &[
            selection.sid.as_str().into(),
            ms(now().saturating_sub(NOTICE_WAKE_MS)),
        ],
    )
    .await?
    .unwrap_or_default())
}

pub(super) fn pending_alerts(table: Table, floor: &str) -> String {
    if table == Table::Device {
        format!("(quota_pending=1 OR coalesce(notice_at>{floor},0))")
    } else {
        format!("(EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=pm_push.session_digest AND q.pending=1)
          OR EXISTS(SELECT 1 FROM notice_push_pending n WHERE n.session_digest=pm_push.session_digest AND n.at_ms>{floor}))")
    }
}

/// Atomically acknowledge the exact inflight claim, preserve newer alerts,
/// and return quiet-hour held work to its independent queues.
pub(super) async fn ack_claim(
    db: &D1Database,
    selection: &Selection,
    claim: &str,
    expected_version: &str,
    retry_items: Option<&[Value]>,
    retry_overflow: bool,
) -> Api<bool> {
    let legacy = retry_items.is_none();
    let retry_items = retry_items.unwrap_or_default();
    let sid = selection.sid.as_str();
    let desk = selection.desk.as_str();
    let at = now();
    let args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        expected_version.into(),
        ms(at.saturating_sub(NOTICE_WAKE_MS)),
    ];
    let mut retry = Vec::new();
    if !retry_items.is_empty() || retry_overflow {
        #[derive(Deserialize)]
        struct ClaimBody {
            inflight_body: String,
        }
        let query = format!(
            "SELECT inflight_body FROM {} WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4 AND inflight_version=?5",
            selection.table.name()
        );
        let Some(row): Option<ClaimBody> = one(db, &query, &args[..5]).await? else {
            return Ok(false);
        };
        let body: Value = serde_json::from_str(&row.inflight_body).map_err(|_| INVALID)?;
        let items = body["items"].as_array().ok_or(INVALID)?;
        if retry_items.len() > items.len()
            || retry_items.iter().any(|item| !items.contains(item))
            || (retry_overflow && body["overflow"] != true)
        {
            return Err(INVALID);
        }
        // Keep the claim's order, regardless of the order in the ACK.
        retry.extend(
            items
                .iter()
                .filter(|item| retry_items.contains(item))
                .cloned(),
        );
    }
    let failed = kiana_json::stringify_native(&Value::Array(retry));
    let mut statements = Vec::new();
    // Remove only items this exact claim displayed successfully; overflow and
    // failed items remain associated with the original transport batch.
    let remaining = "typeof(j.value)='text' AND (NOT EXISTS(SELECT 1 FROM json_each((SELECT inflight_body FROM TABLE_NAME WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND inflight_version=?5),'$.items') i WHERE json_extract(i.value,'$.kind')='accepted' AND json_extract(i.value,'$.ticketId')=j.value) AND NOT EXISTS(SELECT 1 FROM json_each((SELECT inflight_body FROM TABLE_NAME WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND inflight_version=?5),'$.pauseSummary') p WHERE p.value=j.value) OR EXISTS(SELECT 1 FROM json_each(?7) r WHERE json_extract(r.value,'$.kind')='accepted' AND json_extract(r.value,'$.ticketId')=j.value))".replace("TABLE_NAME",selection.table.name());
    let batch_ack = format!("UPDATE pm_push_digest_transport SET
      state=CASE WHEN EXISTS(SELECT 1 FROM json_each(remaining) j WHERE {remaining}) THEN
        CASE WHEN state='queued' THEN 'pending_ack' ELSE state END
        ELSE 'acknowledged' END,
      ack_started=1,remaining=(SELECT json_group_object(j.key,j.value) FROM json_each(remaining) j WHERE {remaining}), updated_at=?4
      WHERE trusted=?6 AND session_digest=?1 AND desk=?2 AND state IN ('queued','unknown','accepted','pending_ack','exhausted','rejected')
      AND id IN (SELECT value FROM json_each((SELECT inflight_body FROM {table} WHERE session_digest=?1
        AND desk=?2 AND inflight_id=?3 AND expires_at>?4 AND pause_until<=?4 AND inflight_version=?5),'$.digestBatchIds'))", table=selection.table.name());
    let batch_args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        expected_version.into(),
        ms(u64::from(selection.table == Table::Device)),
        failed.as_str().into(),
    ];
    statements.push(stmt(db, &batch_ack, &batch_args)?);
    if selection.table == Table::Device {
        statements.push(stmt(db,"UPDATE pm_push_device SET
          notice_at=CASE WHEN json_extract(inflight_body,'$.notice')=1
            AND notice_generation=json_extract(inflight_body,'$.noticeGeneration') THEN NULL ELSE notice_at END,
          quota_pending=CASE WHEN json_extract(inflight_body,'$.quota')=1
            AND quota_generation=json_extract(inflight_body,'$.quotaGeneration') THEN 0 ELSE quota_pending END
          WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4 AND inflight_version=?5 AND ?6>=0",&args)?);
    } else {
        statements.push(stmt(
            db,
            "DELETE FROM notice_push_pending WHERE session_digest=?1 AND EXISTS
          (SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3
            AND pause_until<=?4 AND expires_at>?4 AND json_extract(inflight_body,'$.notice')=1
            AND notice_generation=json_extract(inflight_body,'$.noticeGeneration') AND inflight_version=?5 AND ?6>=0)",
            &args,
        )?);
        statements.push(stmt(
            db,
            "UPDATE model_quota_push SET pending=0 WHERE session_digest=?1 AND EXISTS
          (SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3
            AND pause_until<=?4 AND expires_at>?4 AND json_extract(inflight_body,'$.quota')=1
            AND quota_generation=json_extract(inflight_body,'$.quotaGeneration') AND inflight_version=?5 AND ?6>=0)",
            &args,
        )?);
    }
    let assoc_sql = format!(
        "UPDATE notice_push_deferred SET state='acknowledged'
      WHERE session_digest=?1 AND trusted=?6 AND state='pending' AND generation<=
        (SELECT json_extract(inflight_body,'$.noticeGeneration') FROM {} WHERE session_digest=?1
          AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4
          AND inflight_version=?5 AND json_extract(inflight_body,'$.notice')=1)",
        selection.table.name()
    );
    let assoc_args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        expected_version.into(),
        ms(selection.table.trusted() as u64),
    ];
    statements.push(stmt(db, &assoc_sql, &assoc_args)?);
    let finish_sql="UPDATE notice_delivery SET state='sent',last_result='accepted',updated_at=?4,lease_until=0
      WHERE state='pending' AND id IN (SELECT delivery_id FROM notice_push_deferred WHERE session_digest=?1 AND trusted=?6 AND state='acknowledged')
      AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='pending')
      AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='acknowledged')
      AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.session_digest=?1 AND d.trusted=?6)
      AND EXISTS(SELECT 1 FROM TABLE_FINISH p WHERE p.session_digest=?1 AND p.desk=?2 AND p.inflight_id=?3 AND p.pause_until<=?4 AND p.expires_at>?4 AND p.inflight_version=?5)".replace("TABLE_FINISH",selection.table.name());
    statements.push(stmt(db, &finish_sql, &assoc_args)?);
    let alerts = pending_alerts(selection.table, "?6");
    // If an old worker takes over a mixed claim prepared for a newer one,
    // it cannot display the overflow prompt along with the ordinary content.
    let legacy_overflow = "(?9=1 AND coalesce(json_extract(inflight_body,'$.overflow'),0)=1
        AND (json_array_length(json_extract(inflight_body,'$.items'))>0
          OR json_extract(inflight_body,'$.test')=1 OR json_extract(inflight_body,'$.notice')=1
          OR json_extract(inflight_body,'$.quota')=1 OR json_extract(inflight_body,'$.event') IS NOT NULL
          OR json_extract(inflight_body,'$.pauseLegacySummary')=1
          OR EXISTS (SELECT 1 FROM json_each(inflight_body,'$.pauseSummary'))))";
    let overflow = format!("max(item_overflow,?8,coalesce({legacy_overflow},0))");
    let merged = super::items::bounded_items(
        "items",
        "item_overflow",
        &overflow,
        "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(items)
         UNION ALL SELECT value,1,CAST(key AS INTEGER) FROM json_each(?7)",
    );
    let held = super::items::paused_items(
        "coalesce(json_extract(inflight_body,'$.heldItems'),'[]')",
        "max(paused_overflow,coalesce(json_extract(inflight_body,'$.heldOverflow'),0))",
    );
    let sql="UPDATE TABLE_NAME SET
      RETRY_MERGE,
      HELD_MERGE,
      paused_pending=(SELECT json_group_object(key,value) FROM
        (SELECT key,value FROM json_each(json_patch(paused_pending,coalesce(json_extract(inflight_body,'$.heldSummary'),'{}'))) ORDER BY key LIMIT 20)),
      pause_retry_at=CASE WHEN json_array_length(coalesce(json_extract(inflight_body,'$.heldItems'),'[]'))>0
          OR coalesce(json_extract(inflight_body,'$.heldSummary'),'{}')<>'{}'
          OR coalesce(json_extract(inflight_body,'$.heldOverflow'),0)=1
          THEN max(pause_retry_at,coalesce(json_extract(inflight_body,'$.heldUntil'),0)) ELSE pause_retry_at END,
      pause_legacy_summary=max(pause_legacy_summary,coalesce(json_extract(inflight_body,'$.heldLegacy'),0)),
      pause_due_retry_at=CASE WHEN coalesce(json_extract(inflight_body,'$.heldLegacy'),0)=1
          THEN max(pause_due_retry_at,coalesce(json_extract(inflight_body,'$.heldUntil'),0)) ELSE pause_due_retry_at END,
      inflight_ready=CASE WHEN FRESH THEN 1 ELSE 0 END,
      inflight_until=CASE WHEN FRESH THEN ?4 WHEN FAILED
          THEN ?4+min(3600000,30000*(1 << min(inflight_attempts+1,7))) ELSE 0 END,
      inflight_id=NULL,inflight_body=NULL,inflight_version=NULL,
      inflight_attempts=CASE WHEN FAILED THEN min(inflight_attempts+1,7) ELSE 0 END,
      inflight_retry=CASE WHEN FAILED THEN 1 ELSE 0 END
      WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4 AND inflight_version=?5 RETURNING session_digest";
    let fresh = format!(
        "(items<>'[]' OR item_overflow=1 OR event IS NOT NULL OR test_pending<>0
        OR pause_summary<>'{{}}' OR pause_legacy_summary<>0 OR {alerts} OR {legacy_overflow})"
    );
    let sql = sql
        .replace("TABLE_NAME", selection.table.name())
        .replace("FRESH", &fresh)
        .replace("FAILED", "(?7<>'[]' OR ?8=1)")
        .replace("RETRY_MERGE", &merged)
        .replace("HELD_MERGE", &held);
    let mut ack_args = args.to_vec();
    ack_args.push(failed.as_str().into());
    ack_args.push(ms(u64::from(retry_overflow)));
    ack_args.push(ms(u64::from(legacy)));
    statements.push(stmt(db, &sql, &ack_args)?);
    let result = db.batch(statements).await?;
    Ok(!result.last().ok_or(INVALID)?.results::<Value>()?.is_empty())
}

/// Split an old worker's individual items from its one anonymous summary.
/// The exact inflight body is compared by every statement so a concurrently
/// updated claim is never partly consumed.
pub(super) async fn advance_legacy_summary(
    db: &D1Database,
    selection: &Selection,
    claim: &str,
    expected_version: &str,
) -> Api<bool> {
    #[derive(Deserialize)]
    struct Body {
        inflight_body: String,
    }
    let at = now();
    let sid = selection.sid.as_str();
    let desk = selection.desk.as_str();
    let select = format!(
        "SELECT inflight_body FROM {} WHERE session_digest=?1 AND desk=?2
      AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4 AND inflight_version=?5
      AND (json_array_length(coalesce(json_extract(inflight_body,'$.items'),'[]'))>0
        OR coalesce(json_extract(inflight_body,'$.test'),0)=1
        OR coalesce(json_extract(inflight_body,'$.notice'),0)=1
        OR coalesce(json_extract(inflight_body,'$.quota'),0)=1
        OR (json_extract(inflight_body,'$.event') IS NOT NULL AND json_extract(inflight_body,'$.event')<>'accepted'))
      AND (coalesce(json_extract(inflight_body,'$.pauseLegacySummary'),0)=1 OR EXISTS
        (SELECT 1 FROM json_each(coalesce(json_extract(inflight_body,'$.pauseSummary'),'{{}}'))))",
        selection.table.name()
    );
    let row: Option<Body> = one(
        db,
        &select,
        &[
            sid.into(),
            desk.into(),
            claim.into(),
            ms(at),
            expected_version.into(),
        ],
    )
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let raw = row.inflight_body.as_str();
    let mut body: Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    let summary_count = body["pauseSummary"]
        .as_object()
        .map_or(0, |value| value.len())
        + usize::from(body["pauseLegacySummary"] == true);
    let map = body.as_object_mut().ok_or(INVALID)?;
    map.insert("items".into(), json!([]));
    map.insert("test".into(), json!(false));
    map.insert("notice".into(), json!(false));
    map.insert("quota".into(), json!(false));
    map.insert("event".into(), Value::Null);
    map.insert("urgent".into(), Value::Null);
    map.insert("ticketId".into(), Value::Null);
    map.insert("deliveryCount".into(), json!(summary_count));
    let encoded = kiana_json::stringify_native(&body);
    let new_version = digest(&encoded);
    let args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        raw.into(),
        expected_version.into(),
    ];
    let mut statements = Vec::new();
    if selection.table == Table::Device {
        statements.push(stmt(db,"UPDATE pm_push_device SET
          notice_at=CASE WHEN json_extract(inflight_body,'$.notice')=1 AND notice_generation=json_extract(inflight_body,'$.noticeGeneration') THEN NULL ELSE notice_at END,
          quota_pending=CASE WHEN json_extract(inflight_body,'$.quota')=1 AND quota_generation=json_extract(inflight_body,'$.quotaGeneration') THEN 0 ELSE quota_pending END
          WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4 AND inflight_body=?5 AND inflight_version=?6",&args)?);
    } else {
        statements.push(stmt(db,"DELETE FROM notice_push_pending WHERE session_digest=?1 AND EXISTS
          (SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4
           AND inflight_body=?5 AND inflight_version=?6 AND json_extract(inflight_body,'$.notice')=1 AND notice_generation=json_extract(inflight_body,'$.noticeGeneration'))",&args)?);
        statements.push(stmt(db,"UPDATE model_quota_push SET pending=0 WHERE session_digest=?1 AND EXISTS
          (SELECT 1 FROM pm_push WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4
           AND inflight_body=?5 AND inflight_version=?6 AND json_extract(inflight_body,'$.quota')=1 AND quota_generation=json_extract(inflight_body,'$.quotaGeneration'))",&args)?);
    }
    let assoc=format!("UPDATE notice_push_deferred SET state='acknowledged' WHERE session_digest=?1 AND trusted=?7
      AND state='pending' AND generation<=(SELECT json_extract(inflight_body,'$.noticeGeneration') FROM {}
        WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4
          AND inflight_body=?5 AND inflight_version=?6 AND json_extract(inflight_body,'$.notice')=1)",selection.table.name());
    let assoc_args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        raw.into(),
        expected_version.into(),
        ms(selection.table.trusted() as u64),
    ];
    statements.push(stmt(db, &assoc, &assoc_args)?);
    let finish=format!("UPDATE notice_delivery SET state='sent',last_result='accepted',updated_at=?4,lease_until=0
      WHERE state='pending' AND EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id
        AND d.session_digest=?1 AND d.trusted=?7 AND d.state='acknowledged')
      AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id AND d.state='pending')
      AND EXISTS(SELECT 1 FROM {} p WHERE p.session_digest=?1 AND p.desk=?2 AND p.inflight_id=?3
        AND p.pause_until<=?4 AND p.expires_at>?4 AND p.inflight_body=?5 AND p.inflight_version=?6)",selection.table.name());
    statements.push(stmt(db, &finish, &assoc_args)?);
    let split = format!(
        "UPDATE {} SET inflight_body=?7,inflight_version=?8,
      inflight_ready=1,inflight_until=?4+1,inflight_attempts=0
      WHERE session_digest=?1 AND desk=?2 AND inflight_id=?3 AND pause_until<=?4 AND expires_at>?4
        AND inflight_body=?5 AND inflight_version=?6 RETURNING session_digest",
        selection.table.name()
    );
    let split_args = [
        sid.into(),
        desk.into(),
        claim.into(),
        ms(at),
        raw.into(),
        expected_version.into(),
        encoded.as_str().into(),
        new_version.as_str().into(),
    ];
    statements.push(stmt(db, &split, &split_args)?);
    let result = db.batch(statements).await?;
    Ok(!result.last().ok_or(INVALID)?.results::<Value>()?.is_empty())
}

pub(super) async fn select(
    req: &Request,
    db: &D1Database,
    user: &Principal,
    desk: &str,
) -> Api<Selection> {
    if let Some(device) = user.device_id.as_deref() {
        let Some(id) = device.strip_prefix("push:") else {
            return Err(DENIED);
        };
        let token = cookie(req, PUSH_COOKIE)?.ok_or(UNAUTHORIZED)?;
        let sid = digest(&token);
        let found: Option<Selected> = one(
            db,
            "SELECT id,desk FROM pm_push_device
            WHERE session_digest=? AND id=? AND account_id=? AND desk=? AND expires_at>?",
            &[
                sid.as_str().into(),
                id.into(),
                user.account_id.as_str().into(),
                desk.into(),
                ms(now()),
            ],
        )
        .await?;
        let found = found.ok_or(UNAUTHORIZED)?;
        return Ok(Selection {
            table: Table::Device,
            sid,
            desk: found.desk,
            device_id: Some(found.id),
        });
    }
    user.browser()?;
    let session = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    let legacy = digest(&session);
    if let Some(token) = cookie(req, PUSH_COOKIE)? {
        let sid = digest(&token);
        let found: Option<Selected> = one(
            db,
            "SELECT id,desk FROM pm_push_device
            WHERE session_digest=? AND account_id=? AND desk=? AND expires_at>?",
            &[
                sid.as_str().into(),
                user.account_id.as_str().into(),
                desk.into(),
                ms(now()),
            ],
        )
        .await?;
        if let Some(found) = found {
            return Ok(Selection {
                table: Table::Device,
                sid,
                desk: found.desk,
                device_id: Some(found.id),
            });
        }
    }
    Ok(Selection {
        table: Table::Legacy,
        sid: legacy,
        desk: desk.into(),
        device_id: None,
    })
}

pub(super) async fn touch(db: &D1Database, selection: &Selection) -> Api<()> {
    if selection.table != Table::Device {
        return Ok(());
    }
    let at = now();
    run(
        db,
        "UPDATE pm_push_device SET last_used_at=?,expires_at=max(expires_at,?)
        WHERE session_digest=? AND expires_at>?",
        &[
            ms(at),
            ms(at + TRUST_TTL * 1000),
            selection.sid.as_str().into(),
            ms(at),
        ],
    )
    .await?;
    Ok(())
}

pub(super) struct Trusted {
    pub(super) selection: Selection,
    pub(super) token: String,
}

pub(super) struct TrustContext<'a> {
    pub(super) db: &'a D1Database,
    pub(super) env: &'a Env,
    pub(super) user: &'a Principal,
    pub(super) desk: &'a str,
    pub(super) legacy_sid: &'a str,
}

pub(super) struct TrustInput {
    pub(super) endpoint: String,
    pub(super) name: Option<String>,
    pub(super) platform: Option<String>,
}

pub(super) async fn trust(ctx: TrustContext<'_>, input: TrustInput) -> Api<Trusted> {
    let TrustContext {
        db,
        env,
        user,
        desk,
        legacy_sid,
    } = ctx;
    let TrustInput {
        endpoint: raw_endpoint,
        name,
        platform,
    } = input;
    let name = name.unwrap_or_else(|| "常用设备".into());
    if !safe_label(&name, 64) {
        return Err(INVALID);
    }
    let platform = platform.unwrap_or_else(|| "other".into());
    if !matches!(platform.as_str(), "ios" | "android" | "desktop" | "other") {
        return Err(INVALID);
    }
    let url = endpoint(&raw_endpoint, env)?;
    let at = now();
    let token = nonce();
    let sid = digest(&token);
    let id = uuid::Uuid::new_v4().to_string();
    let expires = at + TRUST_TTL * 1000;
    // One guarded write owns both the check and insertion. In particular,
    // neither another account's endpoint nor this session's legacy queue can
    // be deleted or silently replaced, even if requests race.
    let inserted: Option<Value> = one(db, "INSERT INTO pm_push_device
        (session_digest,id,account_id,desk,name,platform,endpoint,created_at,last_used_at,expires_at)
        SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?8,?9
        WHERE EXISTS(SELECT 1 FROM browser_sessions b WHERE b.digest=?10 AND b.account_id=?3 AND b.expires_at>?8
          AND NOT EXISTS(SELECT 1 FROM admin_account_controls c WHERE c.account_id=b.account_id AND c.disabled=1)
          AND NOT EXISTS(SELECT 1 FROM account_deletions a WHERE a.account_id=b.account_id AND a.started_at IS NOT NULL))
          AND NOT EXISTS(SELECT 1 FROM pm_push WHERE session_digest=?10)
          AND NOT EXISTS(SELECT 1 FROM pm_push WHERE endpoint=?7)
          AND NOT EXISTS(SELECT 1 FROM pm_push_device WHERE endpoint=?7)
          AND (SELECT count(*) FROM pm_push_device WHERE account_id=?3 AND expires_at>?8)<8
        RETURNING session_digest", &[
            sid.as_str().into(), id.as_str().into(), user.account_id.as_str().into(), desk.into(),
            name.as_str().into(), platform.as_str().into(), url.as_str().into(), ms(at), ms(expires), legacy_sid.into(),
        ]).await?;
    if inserted.is_none() {
        // These reads only select a useful error; the INSERT above is the
        // authority, so a concurrent change cannot make it unsafe.
        let session: Option<Value> = one(db,"SELECT 1 AS ok FROM browser_sessions b
          WHERE b.digest=?1 AND b.account_id=?2 AND b.expires_at>?3
            AND NOT EXISTS(SELECT 1 FROM admin_account_controls c WHERE c.account_id=b.account_id AND c.disabled=1)
            AND NOT EXISTS(SELECT 1 FROM account_deletions a WHERE a.account_id=b.account_id AND a.started_at IS NOT NULL)",
            &[legacy_sid.into(),user.account_id.as_str().into(),ms(at)]).await?;
        if session.is_none() {
            return Err(UNAUTHORIZED);
        }
        let legacy: Option<Value> = one(
            db,
            "SELECT 1 AS found FROM pm_push WHERE session_digest=?",
            &[legacy_sid.into()],
        )
        .await?;
        if legacy.is_some() {
            return Err(Fault(409, "push_legacy_reset_required"));
        }
        let occupied: Option<Value> = one(
            db,
            "SELECT 1 AS found FROM pm_push WHERE endpoint=?1
          UNION ALL SELECT 1 FROM pm_push_device WHERE endpoint=?1 LIMIT 1",
            &[url.as_str().into()],
        )
        .await?;
        if occupied.is_some() {
            return Err(Fault(409, "push_endpoint_in_use"));
        }
        let count: Option<Count> = one(
            db,
            "SELECT count(*) AS n FROM pm_push_device WHERE account_id=? AND expires_at>?",
            &[user.account_id.as_str().into(), ms(at)],
        )
        .await?;
        if count.is_some_and(|value| value.n >= 8) {
            return Err(LIMIT);
        }
        return Err(Fault(409, "push_state_changed"));
    }
    Ok(Trusted {
        selection: Selection {
            table: Table::Device,
            sid,
            desk: desk.into(),
            device_id: Some(id),
        },
        token,
    })
}

pub(super) struct Revoked {
    pub(super) session_digest: String,
}

#[derive(Deserialize)]
struct DeviceEndpoint {
    session_digest: String,
    endpoint: String,
}

async fn remove(
    db: &D1Database,
    account: &str,
    desk: &str,
    id: &str,
    session_digest: &str,
    endpoint: &str,
) -> Api<()> {
    run(
        db,
        "DELETE FROM pm_push_device WHERE id=? AND account_id=? AND session_digest=?",
        &[id.into(), account.into(), session_digest.into()],
    )
    .await?;
    run(
        db,
        "DELETE FROM pm_push WHERE desk=? AND endpoint=?",
        &[desk.into(), endpoint.into()],
    )
    .await?;
    run(
        db,
        "INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
        VALUES (?,?,?,?)",
        &[account.into(), ms(now()), "push_revoked".into(), id.into()],
    )
    .await?;
    Ok(())
}

pub(super) async fn revoke(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    id: &str,
) -> Api<Revoked> {
    if !valid_id(id) {
        return Err(INVALID);
    }
    let found: Option<DeviceEndpoint> = one(
        db,
        "SELECT session_digest,endpoint FROM pm_push_device
        WHERE id=? AND account_id=? AND desk=?",
        &[id.into(), user.account_id.as_str().into(), desk.into()],
    )
    .await?;
    let found = found.ok_or(NOT_FOUND)?;
    remove(
        db,
        &user.account_id,
        desk,
        id,
        &found.session_digest,
        &found.endpoint,
    )
    .await?;
    Ok(Revoked {
        session_digest: found.session_digest,
    })
}

pub(super) async fn revoke_current(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    session_digest: &str,
) -> Api<Option<Revoked>> {
    #[derive(Deserialize)]
    struct Current {
        id: String,
        endpoint: String,
    }
    let found: Option<Current> = one(
        db,
        "SELECT id,endpoint FROM pm_push_device
        WHERE session_digest=? AND account_id=? AND desk=?",
        &[
            session_digest.into(),
            user.account_id.as_str().into(),
            desk.into(),
        ],
    )
    .await?;
    let Some(found) = found else {
        return Ok(None);
    };
    remove(
        db,
        &user.account_id,
        desk,
        &found.id,
        session_digest,
        &found.endpoint,
    )
    .await?;
    Ok(Some(Revoked {
        session_digest: session_digest.into(),
    }))
}

#[derive(Deserialize)]
struct DeviceRow {
    id: String,
    name: String,
    platform: String,
    created_at: u64,
    last_used_at: u64,
    expires_at: u64,
    last_delivered_at: Option<u64>,
}

pub(super) async fn list(db: &D1Database, account: &str, current: Option<&str>) -> Api<Vec<Value>> {
    let rows: Vec<DeviceRow> = stmt(
        db,
        "SELECT id,name,platform,created_at,last_used_at,expires_at,last_delivered_at
        FROM pm_push_device WHERE account_id=? AND expires_at>?
        ORDER BY created_at DESC LIMIT 20",
        &[account.into(), ms(now())],
    )?
    .all()
    .await?
    .results()?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let current = current == Some(row.id.as_str());
            json!({
                "id": row.id,
                "name": row.name,
                "platform": row.platform,
                "createdAt": row.created_at,
                "lastUsedAt": row.last_used_at,
                "expiresAt": row.expires_at,
                "lastDeliveredAt": row.last_delivered_at,
                "current": current,
            })
        })
        .collect())
}
