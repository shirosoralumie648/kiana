//! The push settings endpoint. It serves both a signed-in browser and a
//! trusted device whose login has expired, but only a browser may change
//! trust, filters or subscriptions.
use super::device::{self, Selection, TRUST_TTL, Table};
use super::digest as coalesce;
use super::filter;
use super::*;
use worker::Response;

const RESOLVED_KEEP_MS: u64 = 24 * 60 * 60 * 1000;

async fn reset_pause_retry(db: &D1Database, desk: &str, selection: Option<&Selection>) -> Api<()> {
    for table in [Table::Legacy, Table::Device] {
        if let Some(selected) = selection {
            if table != selected.table {
                continue;
            }
            let sql = format!(
                "UPDATE {} SET pause_retry_at=0,pause_due_retry_at=0 WHERE desk=? AND session_digest=?",
                table.name()
            );
            run(db, &sql, &[desk.into(), selected.sid.as_str().into()]).await?;
        } else {
            let sql = format!(
                "UPDATE {} SET pause_retry_at=0,pause_due_retry_at=0 WHERE desk=?",
                table.name()
            );
            run(db, &sql, &[desk.into()]).await?;
        }
    }
    Ok(())
}

async fn schedule_pause(env: &Env, user: &Principal) -> Api<()> {
    let response =
        crate::service::relay::internal(env, user, "/pm/push-alarm", Some("{}".into())).await?;
    if response.status_code() != 204 {
        return Err(Fault(503, "push_schedule_unavailable"));
    }
    Ok(())
}

#[derive(Deserialize)]
struct OtherCount {
    n: u64,
}

// This counts configured, unexpired subscriptions, not OS permission or live
// connectivity. Never return their endpoint or private device identity here.
async fn other_approval_devices(
    db: &D1Database,
    desk: &str,
    selection: &Selection,
    prefs: &filter::Prefs,
    at: u64,
) -> Api<u64> {
    if !prefs.approval || (filter::quiet_until(at, prefs).is_some() && !prefs.urgent_exempt) {
        return Ok(0);
    }
    let row: Option<OtherCount> = one(db,
        "SELECT count(*) AS n FROM (
          SELECT p.session_digest FROM pm_push p JOIN browser_sessions b ON b.digest=p.session_digest
            WHERE p.desk=?1 AND p.expires_at>?2 AND b.expires_at>?2
              AND p.pause_until<=?2 AND p.session_digest<>?3
          UNION ALL
          SELECT session_digest FROM pm_push_device
            WHERE desk=?1 AND expires_at>?2 AND pause_until<=?2 AND session_digest<>?3
        )",
        &[desk.into(), ms(at), selection.sid.as_str().into()]).await?;
    Ok(row.map_or(0, |count| count.n))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustRequest {
    endpoint: String,
    name: Option<String>,
    platform: Option<String>,
}

struct Ctx<'a> {
    req: &'a Request,
    env: &'a Env,
    db: &'a D1Database,
    user: &'a Principal,
    desk: &'a str,
    keys: Option<&'a Keys>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Change {
    Trust {
        endpoint: String,
        trust: bool,
        name: Option<String>,
        platform: Option<String>,
    },
    TrustNested {
        trust: TrustRequest,
    },
    DeviceNested {
        device: TrustRequest,
    },
    Preference {
        preference: coalesce::Preference,
    },
    Pause {
        #[serde(rename = "pauseUntil")]
        pause_until: u64,
    },
    Ack {
        #[serde(rename = "ackClaim")]
        ack_claim: String,
        #[serde(rename = "ackVersion")]
        ack_version: String,
    },
    PartialAck {
        #[serde(rename = "partialClaim")]
        claim: String,
        #[serde(rename = "partialVersion")]
        version: String,
        #[serde(rename = "retryItems")]
        retry_items: Vec<Value>,
        #[serde(rename = "retryOverflow", default)]
        retry_overflow: bool,
    },
    Filters {
        filters: filter::Filters,
    },
    Test {
        test: bool,
    },
    Revoke {
        revoke: String,
    },
    Subscription {
        endpoint: Value,
    },
}

#[derive(Deserialize)]
struct StatusRow {
    event: Option<String>,
    revision: i64,
    combine: i64,
    hold_until: u64,
    pause_until: u64,
    pause_summary: String,
    pause_legacy_summary: i64,
    inflight_id: Option<String>,
    inflight_body: Option<String>,
    inflight_ready: i64,
    inflight_retry: i64,
    item_overflow: i64,
    delivered_count: u64,
    urgent: Option<String>,
    urgent_until: u64,
    ticket_hint: Option<String>,
    items: String,
    resolved: String,
    resolved_at: u64,
    last_delivered_at: Option<u64>,
    last_failure_at: Option<u64>,
    failure_count: u64,
    test_pending: i64,
}

#[derive(Deserialize)]
struct EndpointRow {
    endpoint: String,
}

enum CookieAction {
    None,
    Refresh,
    Set(String),
    Clear,
}

fn endpoint_sql(table: Table) -> String {
    format!(
        "SELECT endpoint FROM {} WHERE session_digest=? AND desk=? AND expires_at>?",
        table.name()
    )
}

async fn test_change(db: &D1Database, keys: &Keys, selection: &Selection) -> Api<()> {
    let row: Option<EndpointRow> = one(
        db,
        &endpoint_sql(selection.table),
        &[
            selection.sid.as_str().into(),
            selection.desk.as_str().into(),
            ms(now()),
        ],
    )
    .await?;
    let row = row.ok_or(NOT_FOUND)?;
    let sql = format!(
        "UPDATE {} SET test_pending=1 WHERE session_digest=? AND desk=? AND expires_at>? AND pause_until<=?",
        selection.table.name()
    );
    let changed = run(
        db,
        &sql,
        &[
            selection.sid.as_str().into(),
            selection.desk.as_str().into(),
            ms(now()),
            ms(now()),
        ],
    )
    .await?;
    if changed == 0 {
        return Err(Fault(409, "push_paused_or_missing"));
    }
    deliver::send_ref(
        db,
        keys,
        vec![Target {
            session_digest: selection.sid.clone(),
            endpoint: row.endpoint,
            trusted: selection.table.trusted(),
            digest_only: 0,
        }],
    )
    .await;
    Ok(())
}

async fn endpoint_in_use(db: &D1Database, endpoint: &str, selection: &Selection) -> Api<bool> {
    let row: Option<Value> = one(db, "SELECT 1 AS present FROM pm_push WHERE endpoint=?1 AND NOT (?3=0 AND session_digest=?2)
      UNION ALL SELECT 1 FROM pm_push_device WHERE endpoint=?1 AND NOT (?3=1 AND session_digest=?2) LIMIT 1",
      &[endpoint.into(), selection.sid.as_str().into(), ms(selection.table.trusted() as u64)]).await?;
    Ok(row.is_some())
}

async fn subscribe(
    ctx: &Ctx<'_>,
    selection: Selection,
    value: Value,
) -> Api<(Selection, CookieAction)> {
    let req = ctx.req;
    let env = ctx.env;
    let db = ctx.db;
    let user = ctx.user;
    let desk = ctx.desk;
    let keys = ctx.keys;
    match value {
        Value::String(raw) => {
            if keys.is_none() {
                return Err(Fault(503, "push_not_configured"));
            }
            let url = endpoint(&raw, env)?;
            let at = now();
            match selection.table {
                Table::Device => {
                    let changed = run(
                        db,
                        "UPDATE pm_push_device SET endpoint=?1,last_used_at=?2,expires_at=max(expires_at,?3)
                        WHERE session_digest=?4 AND desk=?5 AND expires_at>?2
                        AND NOT EXISTS(SELECT 1 FROM pm_push_device p WHERE p.endpoint=?1 AND p.session_digest<>?4)
                        AND NOT EXISTS(SELECT 1 FROM pm_push p WHERE p.endpoint=?1)",
                        &[
                            url.as_str().into(), ms(at), ms(at + TRUST_TTL * 1000),
                            selection.sid.as_str().into(), selection.desk.as_str().into(),
                        ],
                    ).await?;
                    if changed == 0 {
                        if endpoint_in_use(db, &url, &selection).await? {
                            return Err(Fault(409, "push_endpoint_in_use"));
                        }
                        return Err(NOT_FOUND);
                    }
                }
                Table::Legacy => {
                    let sid = selection.sid.as_str();
                    // Never take another subscription's endpoint or its state.
                    let changed = run(
                        db,
                        "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at)
                        SELECT ?1,?2,?3,?4 WHERE (SELECT count(*) FROM pm_push WHERE desk=?2 AND expires_at>?5 AND session_digest<>?1)<8
                          AND NOT EXISTS(SELECT 1 FROM pm_push_device WHERE endpoint=?3)
                        ON CONFLICT(session_digest) DO UPDATE SET endpoint=excluded.endpoint
                          WHERE NOT EXISTS(SELECT 1 FROM pm_push p WHERE p.endpoint=excluded.endpoint AND p.session_digest<>excluded.session_digest)
                            AND NOT EXISTS(SELECT 1 FROM pm_push_device p WHERE p.endpoint=excluded.endpoint)
                        ON CONFLICT(endpoint) DO NOTHING",
                        &[sid.into(), desk.into(), url.as_str().into(), ms(user.expires_at), ms(at)],
                    ).await?;
                    if changed == 0 {
                        if endpoint_in_use(db, &url, &selection).await? {
                            return Err(Fault(409, "push_endpoint_in_use"));
                        }
                        return Err(LIMIT);
                    }
                }
            }
            Ok((selection, CookieAction::Refresh))
        }
        Value::Null => {
            let had_cookie = cookie(req, PUSH_COOKIE)?.is_some();
            match selection.table {
                Table::Device => {
                    device::revoke_current(db, user, desk, &selection.sid).await?;
                    Ok((selection, CookieAction::Clear))
                }
                Table::Legacy => {
                    run(
                        db,
                        "DELETE FROM pm_push WHERE session_digest=?",
                        &[selection.sid.as_str().into()],
                    )
                    .await?;
                    let action = if had_cookie {
                        CookieAction::Clear
                    } else {
                        CookieAction::None
                    };
                    Ok((selection, action))
                }
            }
        }
        _ => Err(INVALID),
    }
}

async fn trust_change(
    ctx: &Ctx<'_>,
    selection: Selection,
    endpoint: String,
    name: Option<String>,
    platform: Option<String>,
) -> Api<(Selection, CookieAction)> {
    let req = ctx.req;
    let env = ctx.env;
    let db = ctx.db;
    let user = ctx.user;
    let desk = ctx.desk;
    user.browser()?;
    if ctx.keys.is_none() {
        return Err(Fault(503, "push_not_configured"));
    }
    // Reconnecting this already authenticated trusted browser must not replace
    // its identity, queued notices or delivery preferences.
    if selection.table == Table::Device {
        if name
            .as_deref()
            .is_some_and(|value| !crate::domain::safe_label(value, 64))
            || platform
                .as_deref()
                .is_some_and(|value| !matches!(value, "ios" | "android" | "desktop" | "other"))
        {
            return Err(INVALID);
        }
        let (selection, action) = subscribe(ctx, selection, Value::String(endpoint)).await?;
        run(db, "UPDATE pm_push_device SET name=coalesce(?,name),platform=coalesce(?,platform) WHERE session_digest=? AND account_id=? AND desk=?",
            &[name.as_deref().map_or(JsValue::NULL, JsValue::from_str),
              platform.as_deref().map_or(JsValue::NULL, JsValue::from_str),
              selection.sid.as_str().into(), user.account_id.as_str().into(), desk.into()]).await?;
        return Ok((selection, action));
    }
    let session = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    let legacy_sid = crate::domain::digest(&session);
    let trusted = device::trust(
        device::TrustContext {
            db,
            env,
            user,
            desk,
            legacy_sid: &legacy_sid,
        },
        device::TrustInput {
            endpoint,
            name,
            platform,
        },
    )
    .await?;
    Ok((trusted.selection, CookieAction::Set(trusted.token)))
}

async fn revoke_change(
    ctx: &Ctx<'_>,
    selection: Selection,
    id: String,
) -> Api<(Selection, CookieAction)> {
    let req = ctx.req;
    let db = ctx.db;
    let user = ctx.user;
    let desk = ctx.desk;
    user.browser()?;
    let revoked = device::revoke(db, user, desk, &id).await?;
    let current = (selection.table == Table::Device && selection.sid == revoked.session_digest)
        || cookie(req, PUSH_COOKIE)?
            .is_some_and(|token| crate::domain::digest(&token) == revoked.session_digest);
    if current {
        Ok((selection, CookieAction::Clear))
    } else {
        Ok((selection, CookieAction::Refresh))
    }
}

async fn apply_post(
    ctx: &Ctx<'_>,
    selection: Selection,
    change: Change,
) -> Api<(Selection, CookieAction)> {
    let env = ctx.env;
    let db = ctx.db;
    let user = ctx.user;
    let desk = ctx.desk;
    let keys = ctx.keys;
    if matches!(&change, Change::Ack { .. }) {
        rate(db, &format!("push-ack/{}", selection.sid), 32).await?;
    } else {
        rate(db, &format!("push/{desk}"), 32).await?;
    }
    match change {
        Change::Subscription { endpoint } => subscribe(ctx, selection, endpoint).await,
        Change::Trust {
            endpoint,
            trust,
            name,
            platform,
        } => {
            if trust {
                trust_change(ctx, selection, endpoint, name, platform).await
            } else {
                user.browser()?;
                let had = cookie(ctx.req, PUSH_COOKIE)?.is_some();
                match selection.table {
                    Table::Device => {
                        device::revoke_current(db, user, desk, &selection.sid).await?;
                        Ok((selection, CookieAction::Clear))
                    }
                    Table::Legacy => {
                        run(
                            db,
                            "DELETE FROM pm_push WHERE session_digest=?",
                            &[selection.sid.as_str().into()],
                        )
                        .await?;
                        let action = if had {
                            CookieAction::Clear
                        } else {
                            CookieAction::None
                        };
                        Ok((selection, action))
                    }
                }
            }
        }
        Change::TrustNested { trust } => {
            trust_change(ctx, selection, trust.endpoint, trust.name, trust.platform).await
        }
        Change::DeviceNested { device } => {
            trust_change(
                ctx,
                selection,
                device.endpoint,
                device.name,
                device.platform,
            )
            .await
        }
        Change::Preference { preference } => {
            coalesce::preference(db, env, selection.table, &selection.sid, desk, preference)
                .await?;
            reset_pause_retry(db, desk, Some(&selection)).await?;
            let _ = schedule_pause(env, user).await;
            Ok((selection, CookieAction::Refresh))
        }
        Change::Pause { pause_until } => {
            user.browser()?;
            let at = now();
            // Dates are passed as local-time selections converted to Unix milliseconds.
            // The upper bound is the last date representable by JavaScript Date.
            if pause_until != 0 && (pause_until <= at || pause_until > 8_640_000_000_000_000) {
                return Err(INVALID);
            }
            let sql = format!(
                "UPDATE {} SET pause_until=?,pause_recover=CASE WHEN ?>0 THEN 1 ELSE pause_recover END WHERE session_digest=? AND desk=? AND expires_at>?",
                selection.table.name()
            );
            let changed = run(
                db,
                &sql,
                &[
                    ms(pause_until),
                    ms(pause_until),
                    selection.sid.as_str().into(),
                    desk.into(),
                    ms(at),
                ],
            )
            .await?;
            if changed == 0 {
                return Err(NOT_FOUND);
            }
            schedule_pause(env, user).await?;
            Ok((selection, CookieAction::Refresh))
        }
        Change::Ack {
            ack_claim,
            ack_version,
        } => {
            acknowledge_claim(db, &selection, &ack_claim, &ack_version, None, false).await?;
            let _ = schedule_pause(env, user).await;
            Ok((selection, CookieAction::Refresh))
        }
        Change::PartialAck {
            claim,
            version,
            retry_items,
            retry_overflow,
        } => {
            acknowledge_claim(
                db,
                &selection,
                &claim,
                &version,
                Some(&retry_items),
                retry_overflow,
            )
            .await?;
            let _ = schedule_pause(env, user).await;
            Ok((selection, CookieAction::Refresh))
        }
        Change::Filters { filters } => {
            user.browser()?;
            // Serialize preference changes with claim filtering in the account DO.
            let payload = kiana_json::stringify_native(&json!(filters));
            let response =
                crate::service::relay::internal(env, user, "/pm/push-filters", Some(payload))
                    .await?;
            if response.status_code() == 400 {
                return Err(INVALID);
            }
            if response.status_code() != 204 {
                return Err(Fault(503, "push_filter_unavailable"));
            }
            Ok((selection, CookieAction::Refresh))
        }
        Change::Test { test } => {
            if !test {
                return Err(INVALID);
            }
            let keys = keys.ok_or(Fault(503, "push_not_configured"))?;
            test_change(db, keys, &selection).await?;
            Ok((selection, CookieAction::Refresh))
        }
        Change::Revoke { revoke } => revoke_change(ctx, selection, revoke).await,
    }
}

// A wake is leased to one reader until it acknowledges the exact claim. The
// snapshot survives a pause between delivery and display or a worker restart.
async fn wake_status(
    db: &D1Database,
    env: &Env,
    user: &Principal,
    desk: &str,
    selection: &Selection,
    partial: bool,
) -> Api<Value> {
    let sql = format!(
        "SELECT event,revision,combine,hold_until,pause_until,pause_summary,pause_legacy_summary,inflight_id,inflight_body,inflight_ready,inflight_retry,item_overflow,delivered_count,urgent,urgent_until, ticket_hint,items,resolved,resolved_at,last_delivered_at,last_failure_at,failure_count,test_pending FROM {} WHERE session_digest=? AND desk=? AND expires_at>?",
        selection.table.name()
    );
    loop {
        let at = now();
        let Some(row): Option<StatusRow> = one(
            db,
            &sql,
            &[selection.sid.as_str().into(), desk.into(), ms(at)],
        )
        .await?
        else {
            return Ok(json!({"enabled":false,"wakeClaimed":false}));
        };
        if row.pause_until > at {
            return Ok(json!({"enabled":true,"pauseUntil":row.pause_until,"wakeClaimed":false}));
        }
        if let Some(id) = &row.inflight_id {
            let Some(raw) = &row.inflight_body else {
                return Err(Fault(503, "push_claim_invalid"));
            };
            if row.inflight_ready == 0 {
                return Ok(
                    json!({"enabled":true,"pauseUntil":row.pause_until,"wakeClaimed":false}),
                );
            }
            let claim = format!(
                "UPDATE {} SET inflight_ready=0 WHERE session_digest=? AND desk=? AND expires_at>? AND pause_until<=? AND inflight_id=? AND inflight_body=? AND inflight_ready=1",
                selection.table.name()
            );
            if run(
                db,
                &claim,
                &[
                    selection.sid.as_str().into(),
                    desk.into(),
                    ms(at),
                    ms(at),
                    id.as_str().into(),
                    raw.as_str().into(),
                ],
            )
            .await?
                == 0
            {
                continue;
            }
            return validate_claim(env, user, selection, id, row.pause_until, partial).await;
        }
        let alerts = device::peek_alerts(db, selection).await?;
        let summary: Value = serde_json::from_str(&row.pause_summary).unwrap_or_else(|_| json!({}));
        let has_summary =
            row.pause_legacy_summary != 0 || summary.as_object().is_some_and(|s| !s.is_empty());
        let has_work =
            row.event.is_some() || row.items != "[]" || row.test_pending != 0 || has_summary;
        let has_alerts = alerts.notice != 0 || alerts.quota != 0;
        // Retry-only work waits until the alarm marks it ready. New producer
        // writes, a summary or an alert may wake it earlier.
        let backoff = row.inflight_retry != 0
            && row.inflight_ready == 0
            && row.event.is_none()
            && row.test_pending == 0
            && !has_summary
            && !has_alerts;
        let overflow = row.item_overflow != 0 && (partial || !(has_work || has_alerts));
        if backoff || (!has_work && !has_alerts && !overflow) {
            return Ok(
                json!({"enabled":true,"pauseUntil":row.pause_until,"wakeClaimed":false,
                "resolved":notify::clean_items(&row.resolved)}),
            );
        }
        // Bind the claim to the exact batches represented in this snapshot.
        // A later batch, even for the same ticket, is absent from this list.
        #[derive(Deserialize)]
        struct DigestBatch {
            id: String,
        }
        let batches: Vec<DigestBatch> = stmt(db,
            "SELECT id FROM pm_push_digest_transport t WHERE trusted=?1 AND session_digest=?2 AND desk=?3
             AND state IN ('queued','unknown','accepted','pending_ack','exhausted','rejected') AND (
               (?5=1 AND NOT EXISTS(SELECT 1 FROM json_each(t.remaining) j WHERE typeof(j.value)='text')) OR EXISTS (
                SELECT 1 FROM json_each(t.remaining) j WHERE EXISTS (SELECT 1 FROM json_each(?4) i
                  WHERE json_extract(i.value,'$.kind')='accepted' AND json_extract(i.value,'$.ticketId')=j.value)
                  OR EXISTS (SELECT 1 FROM json_each(?6) p WHERE p.value=j.value)))",
            &[ms(u64::from(selection.table==Table::Device)), selection.sid.as_str().into(), desk.into(), row.items.as_str().into(), ms(u64::from(row.event.as_deref()==Some("accepted"))), row.pause_summary.as_str().into()])?.all().await?.results()?;
        let batch_ids: Vec<String> = batches.into_iter().map(|batch| batch.id).collect();
        let id = crate::domain::nonce();
        let resolved = if row.resolved_at.saturating_add(RESOLVED_KEEP_MS) > at {
            notify::clean_items(&row.resolved)
        } else {
            Vec::new()
        };
        let body = json!({"enabled":true,"claimId":id.clone(),"wakeClaimed":true,
            "event":row.event.clone(),"deliveryCount":row.delivered_count,
            "urgent":if row.urgent_until > at {row.urgent.as_deref()} else {None},
            "ticketId":row.ticket_hint.clone(),"revision":row.revision,"items":notify::clean_items(&row.items),
            "resolved":resolved,"overflow":overflow,"test":row.test_pending!=0,"quota":alerts.quota!=0,"notice":alerts.notice!=0,
            "noticeGeneration":alerts.notice_generation,"quotaGeneration":alerts.quota_generation,
            "pauseSummary":summary,"pauseLegacySummary":row.pause_legacy_summary!=0,"digestBatchIds":batch_ids});
        let raw = kiana_json::stringify_native(&body);
        let version = crate::domain::digest(&raw);
        let claim = format!(
            "UPDATE {} SET items='[]',event=NULL,test_pending=0,pause_summary='{{}}',pause_legacy_summary=0,inflight_id=?,inflight_body=?,inflight_version=?,inflight_until=?,inflight_ready=0,inflight_attempts=CASE WHEN inflight_retry=1 THEN inflight_attempts ELSE 0 END,inflight_retry=0,item_overflow=CASE WHEN ? THEN 0 ELSE item_overflow END WHERE session_digest=? AND desk=? AND expires_at>? AND pause_until<=? AND inflight_id IS NULL AND revision=? AND items=? AND event IS ? AND test_pending=? AND pause_summary=? AND pause_legacy_summary=? AND notice_generation=? AND quota_generation=? AND delivered_count=? AND urgent IS ? AND urgent_until=? AND ticket_hint IS ? AND resolved=? AND resolved_at=? AND item_overflow=? AND inflight_retry=? AND inflight_ready=?",
            selection.table.name()
        );
        let changed = run(
            db,
            &claim,
            &[
                id.as_str().into(),
                raw.as_str().into(),
                version.as_str().into(),
                ms(at + 30_000),
                ms(u64::from(overflow)),
                selection.sid.as_str().into(),
                desk.into(),
                ms(at),
                ms(at),
                JsValue::from_f64(row.revision as f64),
                row.items.as_str().into(),
                row.event
                    .as_deref()
                    .map_or(JsValue::NULL, JsValue::from_str),
                ms(row.test_pending as u64),
                row.pause_summary.as_str().into(),
                ms(row.pause_legacy_summary as u64),
                ms(alerts.notice_generation),
                ms(alerts.quota_generation),
                ms(row.delivered_count),
                row.urgent
                    .as_deref()
                    .map_or(JsValue::NULL, JsValue::from_str),
                ms(row.urgent_until),
                row.ticket_hint
                    .as_deref()
                    .map_or(JsValue::NULL, JsValue::from_str),
                row.resolved.as_str().into(),
                ms(row.resolved_at),
                ms(row.item_overflow as u64),
                ms(row.inflight_retry as u64),
                ms(row.inflight_ready as u64),
            ],
        )
        .await?;
        if changed == 0 {
            continue;
        }
        // The DO retries an unacknowledged claim even if this response is lost.
        let _ = schedule_pause(env, user).await;
        return validate_claim(env, user, selection, &id, row.pause_until, partial).await;
    }
}

async fn validate_claim(
    env: &Env,
    user: &Principal,
    selection: &Selection,
    claim: &str,
    pause_until: u64,
    partial: bool,
) -> Api<Value> {
    let payload = kiana_json::stringify_native(&json!({
        "trusted":selection.table==Table::Device,"sid":selection.sid.as_str(),"claim_id":claim
    }));
    let mut response =
        crate::service::relay::internal(env, user, "/pm/push-claim", Some(payload)).await?;
    if response.status_code() != 200 {
        return Err(Fault(503, "push_claim_unavailable"));
    }
    let value: Value = response.json().await?;
    if value["claim"].is_null() {
        return Ok(json!({"enabled":true,"pauseUntil":pause_until,"wakeClaimed":false}));
    }
    public_claim(
        &kiana_json::stringify_native(&value["claim"]),
        pause_until,
        partial,
    )
}

fn public_claim(raw: &str, pause_until: u64, partial: bool) -> Api<Value> {
    let version = crate::domain::digest(raw);
    let mut body: Value =
        serde_json::from_str(raw).map_err(|_| Fault(503, "push_claim_invalid"))?;
    let map = body
        .as_object_mut()
        .ok_or(Fault(503, "push_claim_invalid"))?;
    let count = map
        .remove("pauseSummary")
        .and_then(|value| value.as_object().map(|items| items.len()))
        .unwrap_or(0)
        + usize::from(
            map.remove("pauseLegacySummary")
                .is_some_and(|value| value == true),
        );
    map.remove("digestBatchIds");
    map.remove("heldLegacy");
    map.remove("noticeGeneration");
    map.remove("quotaGeneration");
    map.remove("heldItems");
    map.remove("heldSummary");
    map.remove("heldUntil");
    map.remove("heldOverflow");
    map.insert("claimVersion".into(), json!(version));
    if partial {
        map.insert("partialAck".into(), json!(true));
    } else if map.remove("overflow").is_some_and(|value| value == true) {
        let has_regular = count > 0
            || map
                .get("items")
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty())
            || ["test", "notice", "quota"]
                .iter()
                .any(|key| map.get(*key).is_some_and(|v| v == true))
            || map.get("event").and_then(Value::as_str).is_some();
        if !has_regular {
            // A legacy worker can display a generic category without a ticket ID.
            map.insert("event".into(), json!("overflow"));
            map.insert("urgent".into(), Value::Null);
            map.insert("ticketId".into(), Value::Null);
        }
    }
    map.insert("pauseSummaryCount".into(), json!(count));
    map.insert("pauseUntil".into(), json!(pause_until));
    Ok(body)
}

async fn acknowledge_claim(
    db: &D1Database,
    selection: &Selection,
    claim: &str,
    version: &str,
    retry_items: Option<&[Value]>,
    retry_overflow: bool,
) -> Api<()> {
    let valid = |value: &str| {
        value.len() == 43
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    if !valid(claim) || !valid(version) {
        return Err(INVALID);
    }
    if !device::ack_claim(db, selection, claim, version, retry_items, retry_overflow).await? {
        return Err(Fault(409, "push_claim_changed"));
    }
    Ok(())
}

async fn status(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    selection: &Selection,
    keys: Option<&Keys>,
) -> Api<Value> {
    let at = now();
    let sql = format!(
        "SELECT event,revision,combine,hold_until,pause_until,pause_summary,pause_legacy_summary,inflight_id,inflight_body,inflight_ready,inflight_retry,item_overflow,delivered_count,urgent,urgent_until,
        ticket_hint,items,resolved,resolved_at,last_delivered_at,last_failure_at,
        failure_count,test_pending FROM {} WHERE session_digest=? AND desk=? AND expires_at>?",
        selection.table.name()
    );
    let item: Option<StatusRow> = one(
        db,
        &sql,
        &[selection.sid.as_str().into(), desk.into(), ms(at)],
    )
    .await?;
    let prefs = filter::load(db, desk).await?;
    let devices = device::list(db, &user.account_id, selection.device_id.as_deref()).await?;
    let others = other_approval_devices(db, desk, selection, &prefs, at).await?;
    #[derive(Deserialize)]
    struct DigestStatus {
        id: String,
        state: String,
        scope: String,
        provider_result: String,
        remaining: String,
        due_at: u64,
        updated_at: u64,
        attempt: u64,
    }
    let batches: Vec<DigestStatus> = if item.is_some() {
        stmt(db, "SELECT t.id,t.state,t.scope,
            CASE WHEN t.provider_result='inflight' THEN 'unknown' ELSE t.provider_result END AS provider_result,
            t.remaining,t.due_at,t.updated_at,t.attempt FROM pm_push_digest_transport t
            JOIN TABLE_NAME p ON p.session_digest=t.session_digest AND p.endpoint=t.endpoint AND p.desk=t.desk
            WHERE t.trusted=?1 AND t.session_digest=?2 AND t.desk=?3 AND p.expires_at>?4 AND t.state<>'invalid'
            ORDER BY t.due_at DESC,t.id DESC LIMIT 20".replace("TABLE_NAME",selection.table.name()).as_str(),
            &[ms(u64::from(selection.table==Table::Device)),selection.sid.as_str().into(),desk.into(),ms(at)])?.all().await?.results()?
    } else {
        Vec::new()
    };
    let batches: Vec<Value> = batches.into_iter().map(|batch| json!({
        "id":batch.id,"state":batch.state,"dueAt":batch.due_at,"updatedAt":batch.updated_at,
        "attempt":batch.attempt,"providerResult":batch.provider_result,
        "remaining":kiana_json::parse_native(&batch.remaining).unwrap_or_else(|_| json!({})),
        "scope":kiana_json::parse_native(&batch.scope).unwrap_or_else(|_| json!({}))
    })).collect();
    Ok(json!({
        "publicKey":keys.map(|k| k.public.clone()),
        "enabled":item.is_some(),
        "event":item.as_ref().and_then(|s| s.event.as_deref()),
        "combine":item.as_ref().is_some_and(|s| s.combine != 0),
        "holdUntil":item.as_ref().map(|s| s.hold_until),
        "pauseUntil":item.as_ref().map_or(0, |s| s.pause_until),
        "deliveryCount":item.as_ref().map(|s| s.delivered_count),
        "urgent":item.as_ref().filter(|s| s.urgent_until > at).and_then(|s| s.urgent.as_deref()),
        "ticketId":item.as_ref().and_then(|s| s.ticket_hint.as_deref()),
        "revision":item.as_ref().map(|s| s.revision),
        "items":item.as_ref().map_or_else(Vec::new, |s| notify::clean_items(&s.items)),
        "resolved":item.as_ref().map_or_else(Vec::new, |s| if s.resolved_at.saturating_add(RESOLVED_KEEP_MS)>at {notify::clean_items(&s.resolved)} else {Vec::new()}),
        "lastDeliveredAt":item.as_ref().and_then(|s| s.last_delivered_at),
        "lastFailureAt":item.as_ref().and_then(|s| s.last_failure_at),
        "failureCount":item.as_ref().map_or(0, |s| s.failure_count),
        "digestBatches":batches,
        "trusted":selection.table==Table::Device,
        "test":false,"wakeClaimed":false,"quota":false,"notice":false,
        "otherApprovalDevices":others,"filters":filter::status_json(&prefs),"devices":devices,
    }))
}

fn apply_cookie(
    response: &mut Response,
    req: &Request,
    origin: &str,
    selection: &Selection,
    action: &CookieAction,
) -> Api<()> {
    match action {
        CookieAction::Set(token) => set_cookie(response, origin, PUSH_COOKIE, token, TRUST_TTL),
        CookieAction::Clear => set_cookie(response, origin, PUSH_COOKIE, "", 0),
        CookieAction::Refresh => {
            if selection.table == Table::Device
                && let Some(token) = cookie(req, PUSH_COOKIE)?
            {
                set_cookie(response, origin, PUSH_COOKIE, &token, TRUST_TTL)?;
            }
            Ok(())
        }
        CookieAction::None => Ok(()),
    }
}

pub async fn route(req: &mut Request, env: &Env, user: &Principal) -> Api {
    let push = user
        .device_id
        .as_deref()
        .is_some_and(|d| d.starts_with("push:"));
    if user.device_id.is_some() && !push {
        return Err(DENIED);
    }
    if push
        && req.method() != Method::Get
        && !(req.method() == Method::Post && query(&req.url()?, "ack").as_deref() == Some("1"))
    {
        return Err(DENIED);
    }
    let db = env.d1("DB")?;
    let desk = env
        .durable_object("ACCOUNTS")?
        .id_from_name(&user.account_id)?
        .to_string();
    let origin = public_origin(req, env)?;
    let keys = keys(env);
    let mut selection = device::select(req, &db, user, &desk).await?;
    device::touch(&db, &selection).await?;
    match req.method() {
        Method::Get => {
            let url = req.url()?;
            let wake_mode = query(&url, "wake");
            let wake = matches!(wake_mode.as_deref(), Some("1" | "2"));
            if query(&url, "pause").as_deref() == Some("1") {
                #[derive(Deserialize)]
                struct PauseRow {
                    pause_until: u64,
                }
                let sql = format!(
                    "SELECT pause_until FROM {} WHERE session_digest=? AND desk=? AND expires_at>?",
                    selection.table.name()
                );
                let row: Option<PauseRow> = one(
                    &db,
                    &sql,
                    &[
                        selection.sid.as_str().into(),
                        desk.as_str().into(),
                        ms(now()),
                    ],
                )
                .await?;
                return json(json!({"pauseUntil": row.ok_or(NOT_FOUND)?.pause_until}));
            }
            let mut body = if wake {
                let partial = wake_mode.as_deref() == Some("2")
                    && query(&url, "partial").as_deref() == Some("1");
                wake_status(&db, env, user, &desk, &selection, partial).await?
            } else {
                status(&db, user, &desk, &selection, keys.as_ref()).await?
            };
            // Older service workers do not send an ACK. Preserve their original
            // one-shot semantics so a legacy wake cannot occupy the lease forever.
            // New workers opt into the recoverable protocol with wake=2.
            if wake_mode.as_deref() == Some("1") {
                let count = body["pauseSummaryCount"].as_u64().unwrap_or(0);
                let other = body["items"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
                    || body["test"] == true
                    || body["notice"] == true
                    || body["quota"] == true
                    || body["event"]
                        .as_str()
                        .is_some_and(|event| event != "accepted");
                if count > 0 && other {
                    // An old worker displays per-item/alert content and then
                    // returns. Retain the entire summary in the same claim for
                    // a separate wake; never turn it into per-ticket notices.
                    let claim = body["claimId"].as_str().ok_or(INVALID)?;
                    let version = body["claimVersion"].as_str().ok_or(INVALID)?;
                    if !device::advance_legacy_summary(&db, &selection, claim, version).await? {
                        return json(
                            json!({"enabled":true,"pauseUntil":body["pauseUntil"],"wakeClaimed":false}),
                        );
                    }
                    let _ = schedule_pause(env, user).await;
                    if let Some(map) = body.as_object_mut() {
                        map.remove("claimId");
                        map.remove("claimVersion");
                        map.insert("pauseSummaryCount".into(), json!(0));
                    }
                } else {
                    if count > 0
                        && let Some(map) = body.as_object_mut()
                    {
                        map.insert("event".into(), json!("accepted"));
                        map.insert("urgent".into(), Value::Null);
                        map.insert("ticketId".into(), Value::Null);
                        map.insert("deliveryCount".into(), json!(count));
                    }
                    if let Some(claim) = body["claimId"].as_str() {
                        let version = body["claimVersion"].as_str().ok_or(INVALID)?;
                        acknowledge_claim(&db, &selection, claim, version, None, false).await?;
                        let _ = schedule_pause(env, user).await;
                    }
                    if let Some(map) = body.as_object_mut() {
                        map.remove("claimId");
                        map.remove("claimVersion");
                    }
                }
            }
            if !wake && body["enabled"] == true {
                // Retry a failed or lost schedule when this browser reconnects.
                let _ = schedule_pause(env, user).await;
            }
            let mut response = json(body)?;
            apply_cookie(
                &mut response,
                req,
                &origin,
                &selection,
                &CookieAction::Refresh,
            )?;
            Ok(response)
        }
        Method::Post => {
            let change = body::<Change>(req, 8192).await?;
            if push && !matches!(&change, Change::Ack { .. } | Change::PartialAck { .. }) {
                return Err(DENIED);
            }
            let ctx = Ctx {
                req,
                env,
                db: &db,
                user,
                desk: &desk,
                keys: keys.as_ref(),
            };
            let (next, action) = apply_post(&ctx, selection, change).await?;
            if matches!(action, CookieAction::Clear) {
                selection = device::select(req, &db, user, &desk).await?;
            } else {
                selection = next;
            }
            let body = status(&db, user, &desk, &selection, keys.as_ref()).await?;
            let mut response = json(body)?;
            apply_cookie(&mut response, req, &origin, &selection, &action)?;
            Ok(response)
        }
        _ => Err(NOT_FOUND),
    }
}
