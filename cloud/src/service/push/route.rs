//! The push settings endpoint. It serves both a signed-in browser and a
//! trusted device whose login has expired, but only a browser may change
//! trust, filters or subscriptions.
use super::device::{self, Selection, TRUST_TTL, Table};
use super::digest as coalesce;
use super::filter;
use super::*;
use worker::Response;

const RESOLVED_KEEP_MS: u64 = 24 * 60 * 60 * 1000;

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
        "UPDATE {} SET test_pending=1 WHERE session_digest=? AND desk=? AND expires_at>?",
        selection.table.name()
    );
    let changed = run(
        db,
        &sql,
        &[
            selection.sid.as_str().into(),
            selection.desk.as_str().into(),
            ms(now()),
        ],
    )
    .await?;
    if changed == 0 {
        return Err(NOT_FOUND);
    }
    deliver::send_ref(
        db,
        keys,
        vec![Target {
            session_digest: selection.sid.clone(),
            endpoint: row.endpoint,
            trusted: selection.table.trusted(),
        }],
    )
    .await;
    Ok(())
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
                    run(
                        db,
                        "DELETE FROM pm_push_device WHERE endpoint=? AND session_digest<>?",
                        &[url.as_str().into(), selection.sid.as_str().into()],
                    )
                    .await?;
                    run(
                        db,
                        "DELETE FROM pm_push WHERE endpoint=? AND session_digest<>?",
                        &[url.as_str().into(), selection.sid.as_str().into()],
                    )
                    .await?;
                    let changed = run(
                        db,
                        "UPDATE pm_push_device SET endpoint=?,last_used_at=?,expires_at=max(expires_at,?)
                        WHERE session_digest=? AND desk=? AND expires_at>?",
                        &[
                            url.into(),
                            ms(at),
                            ms(at + TRUST_TTL * 1000),
                            selection.sid.as_str().into(),
                            selection.desk.as_str().into(),
                            ms(at),
                        ],
                    )
                    .await?;
                    if changed == 0 {
                        return Err(NOT_FOUND);
                    }
                }
                Table::Legacy => {
                    let sid = selection.sid.as_str();
                    // Repeated registration of the same subscription is harmless.
                    // A device cannot read another device's endpoint.
                    let changed = run(
                        db,
                        "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at)
                   SELECT ?,?,?,? WHERE (SELECT count(*) FROM pm_push WHERE desk=? AND expires_at>? AND session_digest!=?)<8
                   ON CONFLICT(session_digest) DO UPDATE SET endpoint=excluded.endpoint
                   ON CONFLICT(endpoint) DO UPDATE SET session_digest=excluded.session_digest,
                        desk=excluded.desk,expires_at=excluded.expires_at,event=NULL,revision=0,
                        combine=0,hold_until=0,pending='{}',due_at=NULL,delivered_count=0,urgent=NULL,urgent_until=0,ticket_hint=NULL,
                        items='[]',resolved='{}',resolved_at=0,deferred='[]',deferred_until=NULL,
                        last_delivered_at=NULL,last_failure_at=NULL,failure_count=0,test_pending=0",
                        &[
                            sid.into(),
                            desk.into(),
                            url.into(),
                            ms(user.expires_at),
                            desk.into(),
                            ms(at),
                            sid.into(),
                        ],
                    )
                    .await?;
                    if changed == 0 {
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
    let session = cookie(req, COOKIE)?.ok_or(UNAUTHORIZED)?;
    let legacy_sid = crate::domain::digest(&session);
    let old_push = device::push_sid(req)?;
    let trusted = device::trust(
        device::TrustContext {
            db,
            env,
            user,
            desk,
            legacy_sid: &legacy_sid,
            old_push_sid: old_push.as_deref(),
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
    rate(db, &format!("push/{desk}"), 32).await?;
    match change {
        Change::Subscription { endpoint } => subscribe(ctx, selection, endpoint).await,
        Change::Trust {
            endpoint,
            trust,
            name,
            platform,
        } => {
            if trust {
                trust_change(ctx, endpoint, name, platform).await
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
            trust_change(ctx, trust.endpoint, trust.name, trust.platform).await
        }
        Change::DeviceNested { device } => {
            trust_change(ctx, device.endpoint, device.name, device.platform).await
        }
        Change::Preference { preference } => {
            coalesce::preference(db, env, selection.table, &selection.sid, desk, preference)
                .await?;
            Ok((selection, CookieAction::Refresh))
        }
        Change::Filters { filters } => {
            user.browser()?;
            filter::save(db, desk, &user.account_id, filters).await?;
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

async fn status(
    db: &D1Database,
    user: &Principal,
    desk: &str,
    selection: &Selection,
    keys: Option<&Keys>,
    wake: bool,
) -> Api<Value> {
    let at = now();
    let sql = format!(
        "SELECT event,revision,combine,hold_until,delivered_count,urgent,urgent_until,
        ticket_hint,items,resolved,resolved_at,last_delivered_at,last_failure_at,
        failure_count,test_pending FROM {}
        WHERE session_digest=? AND desk=? AND expires_at>?",
        selection.table.name()
    );
    // Claim exactly the snapshot returned to this wake. If a producer or another
    // wake wins the compare-and-swap, reread instead of returning stale items.
    let mut claimed = false;
    let mut item: Option<StatusRow>;
    loop {
        item = one(
            db,
            &sql,
            &[selection.sid.as_str().into(), desk.into(), ms(at)],
        )
        .await?;
        let Some(row) = &item else { break };
        if !wake || (row.items == "[]" && row.event.is_none()) {
            break;
        }
        let claim = format!(
            "UPDATE {} SET items='[]',event=NULL WHERE session_digest=? AND desk=? AND expires_at>? AND revision=? AND items=? AND event IS ?",
            selection.table.name()
        );
        let changed = run(
            db,
            &claim,
            &[
                selection.sid.as_str().into(),
                desk.into(),
                ms(at),
                JsValue::from_f64(row.revision as f64),
                row.items.as_str().into(),
                row.event
                    .as_deref()
                    .map_or(JsValue::NULL, JsValue::from_str),
            ],
        )
        .await?;
        if changed == 1 {
            claimed = true;
            break;
        }
    }
    let mut test = false;
    if wake && item.as_ref().is_some_and(|row| row.test_pending != 0) {
        let sql = format!(
            "UPDATE {} SET test_pending=0 WHERE session_digest=? AND desk=? AND test_pending=1",
            selection.table.name()
        );
        let changed = run(db, &sql, &[selection.sid.as_str().into(), desk.into()]).await?;
        test = changed == 1;
    }
    let alerts = if wake {
        device::take_alerts(db, selection).await?
    } else {
        device::Alerts::default()
    };
    let items = item
        .as_ref()
        .map_or_else(Vec::new, |row| notify::clean_items(&row.items));
    let resolved = item.as_ref().map_or_else(Vec::new, |row| {
        if row.resolved_at.saturating_add(RESOLVED_KEEP_MS) > at {
            notify::clean_items(&row.resolved)
        } else {
            Vec::new()
        }
    });
    let mut body = json!({
        "publicKey": keys.map(|k| k.public.clone()),
        "enabled": item.is_some(),
        "event": item.as_ref().and_then(|s| s.event.as_deref()),
        "combine": item.as_ref().is_some_and(|s| s.combine != 0),
        "holdUntil": item.as_ref().map(|s| s.hold_until),
        "deliveryCount": item.as_ref().map(|s| s.delivered_count),
        "urgent": item.as_ref().filter(|s| s.urgent_until > at).and_then(|s| s.urgent.as_deref()),
        "ticketId": item.as_ref().and_then(|s| s.ticket_hint.as_deref()),
        "revision": item.as_ref().map(|s| s.revision),
        "items": items,
        "resolved": resolved,
        "lastDeliveredAt": item.as_ref().and_then(|s| s.last_delivered_at),
        "lastFailureAt": item.as_ref().and_then(|s| s.last_failure_at),
        "failureCount": item.as_ref().map_or(0, |s| s.failure_count),
        "trusted": selection.table == Table::Device,
        "test": test,
        "wakeClaimed": claimed,
        "quota": alerts.quota,
        "notice": alerts.notice,
    });
    if !wake && let Some(map) = body.as_object_mut() {
        let prefs = filter::load(db, desk).await?;
        let devices = device::list(db, &user.account_id, selection.device_id.as_deref()).await?;
        map.insert("filters".into(), filter::status_json(&prefs));
        map.insert("devices".into(), json!(devices));
    }
    Ok(body)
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
    if push && req.method() != Method::Get {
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
            let wake = query(&url, "wake").as_deref() == Some("1");
            let body = status(&db, user, &desk, &selection, keys.as_ref(), wake).await?;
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
            let body = status(&db, user, &desk, &selection, keys.as_ref(), false).await?;
            let mut response = json(body)?;
            apply_cookie(&mut response, req, &origin, &selection, &action)?;
            Ok(response)
        }
        _ => Err(NOT_FOUND),
    }
}
