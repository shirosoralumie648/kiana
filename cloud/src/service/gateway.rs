//! Account-scoped inference. An operator names the upstream and its secret
//! binding. User input never supplies a destination or upstream credentials.
use super::{
    db::{ms, stmt},
    http::*,
    quota,
};
use crate::{
    catalog::{Meter, Model, Reject, estimate_tokens},
    domain::{digest, loopback, nonce},
};
mod logging;
use kiana_json::js_object::stringify;
use kiana_protocol::hosted::{GEMINI, MESSAGES, Route};
use serde_json::{Value, json};
use url::Url;
use worker::{
    Context, D1Database, Env, Fetch, Method, Request, RequestInit, RequestRedirect, Response,
};

const DAY: u64 = 86_400_000;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const UNAVAILABLE: Fault = Fault(503, "models_not_configured");
const PROVIDER: Fault = Fault(502, "model_upstream_error");

// Accept only HTTP delay-seconds or one of the three HTTP-date forms.
// Reconstruct numeric values so no unrelated upstream header content can escape.
fn validated_retry_after(value: &str) -> Option<String> {
    validated_retry_after_at(
        value,
        chrono::DateTime::from_timestamp_millis(now() as i64)?,
    )
}

fn validated_retry_after_at(value: &str, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    use chrono::Datelike;

    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = value.trim_start_matches('0');
        return Some(if seconds.is_empty() { "0" } else { seconds }.to_owned());
    }
    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
        let utc = date.with_timezone(&chrono::Utc);
        if utc.format("%a, %d %b %Y %H:%M:%S GMT").to_string() == value {
            return Some(value.to_owned());
        }
    }
    if let Ok(date) = chrono::NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y")
        && date.format("%a %b %e %H:%M:%S %Y").to_string() == value
    {
        return Some(value.to_owned());
    }
    // RFC 850 has a two-digit year. Resolve its century relative to the
    // current date before checking the weekday; chrono's fixed 1970 pivot
    // would reject valid future dates after 2069.
    let (weekday, rest) = value.split_once(", ")?;
    if rest.len() != 22 || !rest.is_ascii() || &rest[6..7] != "-" {
        return None;
    }
    let year = rest[7..9].parse::<i32>().ok()?;
    let mut full_year = now.year().div_euclid(100) * 100 + year;
    let parse_year = |year: i32| {
        chrono::NaiveDateTime::parse_from_str(
            &format!("{}{:04}{}", &rest[..7], year, &rest[9..]),
            "%d-%b-%Y %H:%M:%S GMT",
        )
        .ok()
    };
    let mut date = parse_year(full_year)?;
    let lower = now
        .checked_sub_months(chrono::Months::new(600))?
        .naive_utc();
    let upper = now
        .checked_add_months(chrono::Months::new(600))?
        .naive_utc();
    if date < lower {
        full_year += 100;
        date = parse_year(full_year)?;
    }
    if date > upper {
        date = parse_year(full_year - 100)?;
    }
    (date.format("%A").to_string() == weekday
        && date.format("%d-%b-%y %H:%M:%S GMT").to_string() == rest)
        .then(|| value.to_owned())
}

fn local(origin: &str) -> bool {
    Url::parse(origin).is_ok_and(|u| loopback(&u))
}

pub(super) async fn planner_protocol(env: &Env, origin: &str, id: &str) -> Api<(String, u32)> {
    super::admin::active_models(&env.d1("DB")?, env, origin)
        .await?
        .into_iter()
        .find(|model| model.id == id && model.can_plan())
        .map(|model| (model.api, model.max_tokens))
        .ok_or(Fault(409, "pm_model_not_available"))
}

async fn limit(db: &D1Database, env: &Env, account: &str) -> Api<u32> {
    if let Some(limit) = super::admin::daily_limit(db, account).await? {
        return Ok(limit);
    }
    value(env, "MODEL_REQUESTS_PER_DAY").map_or(Ok(100), |s| s.parse().map_err(|_| UNAVAILABLE))
}

/// The client reuses its ordinary public catalog ETag cache. No token or
/// account-specific data participates in this cache key.
pub(super) async fn list(req: &Request, env: &Env, origin: &str, provider: &str) -> Api {
    let types = req
        .url()?
        .query_pairs()
        .find(|(key, _)| key == "types")
        .map(|(_, v)| v.into_owned());
    let all = types
        .as_deref()
        .is_none_or(|v| v == "chat,image,classifier");
    let mut reference_date = env!("REFERENCE_DATE").to_owned();
    let mut rows = if provider == "kiana" {
        let rows: Vec<_> = super::admin::active_models(&env.d1("DB")?, env, origin)
            .await?
            .iter()
            .map(|m| m.catalog_entry(origin))
            .collect();
        stringify(&Value::Array(rows))
    } else {
        // Serve the checked-in public snapshot to older clients. A reference
        // catalog never grants access to the account inference endpoints.
        let reference: Option<&str> = include!(concat!(env!("OUT_DIR"), "/references.rs"));
        let reference = reference.ok_or(NOT_FOUND)?;
        if let Some((rows, date)) = super::catalog_feed::legacy(env, provider, reference).await {
            reference_date = date;
            rows
        } else {
            reference.to_owned()
        }
    };
    if !all && let Some(types) = types {
        let mut items: Vec<Value> = serde_json::from_str(&rows)?;
        items.retain(|row| types.split(',').any(|kind| row["type"] == kind));
        rows = stringify(&Value::Array(items));
    }
    let etag = format!("\"{}\"", digest(&rows));
    let same = req
        .headers()
        .get("If-None-Match")?
        .is_some_and(|h| h.split(',').any(|tag| tag.trim() == etag));
    let mut response = if same {
        Response::empty()?.with_status(304)
    } else {
        let mut body = Response::ok(format!(r#"{{"models":{rows}}}"#))?;
        body.headers_mut()
            .set("Content-Type", "application/json; charset=utf-8")?;
        body
    };
    response.headers_mut().set("ETag", &etag)?;
    if provider != "kiana" {
        response
            .headers_mut()
            .set("Last-Modified", &reference_date)?;
    } else if let Some(timestamp) = value(env, "MODEL_CATALOG_LAST_MODIFIED") {
        response.headers_mut().set("Last-Modified", &timestamp)?;
    }
    Ok(response)
}

pub(super) async fn usage(db: &D1Database, env: &Env, account: &str) -> Api {
    let start = now() / DAY * DAY;
    // Derive totals and per-protocol rows from the same snapshot while
    // streaming requests may still be settling in another isolate.
    let rows=stmt(db,
        "SELECT api,count(*) AS requests,coalesce(sum(status=200),0) AS succeeded,
         coalesce(sum(input_tokens),0) AS inputTokens,coalesce(sum(output_tokens),0) AS outputTokens,
         coalesce(sum(status=200 AND input_tokens IS NULL),0) AS unmetered
         FROM model_requests WHERE account_id=? AND admitted=1 AND started_ms>=? GROUP BY api ORDER BY api",
        &[account.into(),ms(start)])?.all().await?.results::<Value>()?;
    let mut today = json!({});
    for field in [
        "requests",
        "succeeded",
        "inputTokens",
        "outputTokens",
        "unmetered",
    ] {
        today[field] = json!(
            rows.iter()
                .filter_map(|row| row[field].as_u64())
                .sum::<u64>()
        );
    }
    json(
        json!({"limit":limit(db,env,account).await?,"resetAt":start+DAY,"today":today,"byProtocol":rows}),
    )
}

pub(super) struct Caller<'a> {
    pub account: &'a str,
    pub device: Option<&'a str>,
    pub api_key_id: Option<&'a str>,
    pub source: &'static str,
    pub web_search_allowed: bool,
}

struct Reservation<'a> {
    model: &'a Model,
    stream: bool,
    id: &'a str,
    at: u64,
    search_requested: bool,
    max_searches: u32,
}

const RESERVE_WITH_WINDOWS: &str = "
WITH used AS (
    SELECT coalesce(sum(started_ms>=?12),0) AS day,
        coalesce(sum(CASE WHEN started_ms>=?14 THEN CASE WHEN ?20 THEN coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS five,
        coalesce(sum(CASE WHEN started_ms>=?16 THEN CASE WHEN ?20 THEN coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS week,
        coalesce(sum(CASE WHEN started_ms>=?18 THEN CASE WHEN ?20 THEN coalesce(cost_micros,quota_reserved_micros,0) ELSE 1 END ELSE 0 END),0) AS month
    FROM model_requests WHERE account_id=?2 AND admitted=1 AND started_ms>=min(?12,?14,?16,?18)
), gate AS (
    SELECT CASE
        WHEN ?22 IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM account_api_keys k
            WHERE k.id=?22 AND k.account_id=?2 AND k.expires_at>?5 AND k.disabled_at IS NULL
              AND (json_array_length(k.models)=0 OR EXISTS(SELECT 1 FROM json_each(k.models) WHERE value=?3))
              AND NOT EXISTS(SELECT 1 FROM admin_account_controls WHERE account_id=?2 AND disabled=1)
              AND NOT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=?2 AND started_at IS NOT NULL)
        ) THEN 'api_key_denied'
        WHEN ?22 IS NOT NULL AND (SELECT count(*) FROM model_requests
            WHERE account_id=?2 AND api_key_id=?22 AND admitted=1 AND started_ms>=?12)
            >= (SELECT daily_limit FROM account_api_keys WHERE id=?22 AND account_id=?2)
            THEN 'api_key_limit'
        WHEN day>=?13 THEN 'daily_limit'
        WHEN ?15 IS NOT NULL AND five+?21>?15 THEN 'five_hour'
        WHEN ?17 IS NOT NULL AND week+?21>?17 THEN 'weekly'
        WHEN ?19 IS NOT NULL AND month+?21>?19 THEN 'monthly'
    END AS blocked FROM used
)
INSERT INTO model_requests(id,account_id,model,api,started_ms,device_id,source,streamed,
    price_version,price_snapshot,quota_reserved_micros,admitted,error_class,api_key_id,
    search_requested,search_uses,search_cost_micros)
SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,blocked IS NULL,blocked,?22,
    ?23,CASE WHEN ?23=0 THEN 0 ELSE NULL END,CASE WHEN ?23=0 THEN 0 ELSE NULL END FROM gate
RETURNING admitted,error_class";

const RESERVE_DAILY: &str = "
INSERT INTO model_requests(id,account_id,model,api,started_ms,device_id,source,streamed,
    price_version,price_snapshot,quota_reserved_micros,admitted,
    search_requested,search_uses,search_cost_micros)
SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,
    (SELECT count(*) FROM model_requests WHERE account_id=?2 AND started_ms>=?12 AND admitted=1) < ?13,
    ?14,CASE WHEN ?14=0 THEN 0 ELSE NULL END,CASE WHEN ?14=0 THEN 0 ELSE NULL END
RETURNING admitted,error_class";

async fn reserve(
    db: &D1Database,
    env: &Env,
    caller: &Caller<'_>,
    request: Reservation<'_>,
    policy: Option<&quota::Admission>,
) -> Api<Option<String>> {
    let Reservation {
        model,
        stream,
        id,
        at,
        search_requested,
        max_searches,
    } = request;
    let snapshot = model.price_snapshot();
    let price = digest(&snapshot);
    let reserved = model.reserve_cost_micros(max_searches);
    let null = |amount: Option<u64>| amount.map_or(wasm_bindgen::JsValue::NULL, ms);
    let mut binds = vec![
        id.into(),
        caller.account.into(),
        model.id.as_str().into(),
        model.api.as_str().into(),
        ms(at),
        caller
            .device
            .map_or(wasm_bindgen::JsValue::NULL, Into::into),
        caller.source.into(),
        u32::from(stream).into(),
        price.into(),
        snapshot.into(),
        null(reserved),
        ms(at / DAY * DAY),
        limit(db, env, caller.account).await?.into(),
    ];
    let sql = if let Some(policy) = policy {
        for window in policy.windows {
            binds.extend([
                ms(window.limit.map_or(at, |_| window.start)),
                null(window.limit),
            ]);
        }
        let charge = if policy.cost_based() {
            reserved.ok_or(UNAVAILABLE)?
        } else {
            1
        };
        binds.extend([u32::from(policy.cost_based()).into(), ms(charge)]);
        binds.push(
            caller
                .api_key_id
                .map_or(wasm_bindgen::JsValue::NULL, Into::into),
        );
        binds.push(u32::from(search_requested).into());
        RESERVE_WITH_WINDOWS
    } else if let Some(key) = caller.api_key_id {
        // Even without account windows, key policy must share the same atomic
        // insert as the account quota. A NULL window bound disables that gate.
        for _ in 0..3 {
            binds.extend([ms(at), wasm_bindgen::JsValue::NULL]);
        }
        binds.extend([
            0_u32.into(),
            1_u32.into(),
            key.into(),
            u32::from(search_requested).into(),
        ]);
        RESERVE_WITH_WINDOWS
    } else {
        binds.push(u32::from(search_requested).into());
        RESERVE_DAILY
    };
    let row: Value = super::db::one(db, sql, &binds).await?.ok_or(UNAVAILABLE)?;
    Ok((row["admitted"] != 1).then(|| {
        row["error_class"]
            .as_str()
            .unwrap_or("daily_limit")
            .to_owned()
    }))
}

fn prepare(
    env: &Env,
    origin: &str,
    model: &Model,
    route: Route<'_>,
    payload: Value,
    search_limit: Option<u32>,
) -> Api<(Request, bool, Option<u32>, u32)> {
    let prepared = model
        .prepare(route, payload, search_limit)
        .map_err(|reject| match reject {
            Reject::Invalid => INVALID,
            Reject::SearchUnavailable => Fault(400, "web_search_unavailable"),
            Reject::SearchDisabled => Fault(403, "web_search_disabled"),
            Reject::ToolDenied => Fault(400, "web_search_tool_denied"),
        })?;
    let stream = prepared.stream;
    let search = prepared.search.map(|plan| plan.max_uses);
    let body = stringify(&prepared.payload);
    let input_estimate = estimate_tokens(body.len());
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_redirect(RequestRedirect::Manual)
        .with_body(Some(body.into()));
    let mut upstream = Request::new_with_init(&prepared.endpoint, &init)?;
    let secret = env
        .secret(&model.secret)
        .ok()
        .map(|s| s.to_string())
        .or_else(|| {
            if local(origin) {
                value(env, &model.secret)
            } else {
                None
            }
        })
        .filter(|s| !s.trim().is_empty())
        .ok_or(UNAVAILABLE)?;
    let headers = upstream.headers_mut()?;
    headers.set(
        "Accept",
        if stream {
            "text/event-stream"
        } else {
            "application/json"
        },
    )?;
    headers.set("Content-Type", "application/json")?;
    if model.api == MESSAGES {
        headers.set("x-api-key", &secret)?;
        headers.set("anthropic-version", "2023-06-01")?;
    } else if model.api == GEMINI {
        headers.set("x-goog-api-key", &secret)?;
    } else {
        headers.set("Authorization", &format!("Bearer {secret}"))?;
    }
    Ok((upstream, stream, search, input_estimate))
}

pub(super) async fn infer(
    req: &mut Request,
    env: &Env,
    ctx: &Context,
    caller: Caller<'_>,
    origin: &str,
    route: Route<'_>,
) -> Api {
    let payload: Value = body(req, MAX_REQUEST_BYTES).await?;
    let requested = route
        .model
        .or_else(|| payload["model"].as_str())
        .ok_or(INVALID)?;
    let db = env.d1("DB")?;
    let model = super::admin::active_models(&db, env, origin)
        .await?
        .into_iter()
        .find(|m| m.id == requested && m.api == route.api)
        .ok_or(Fault(400, "model_unavailable"))?;
    let search_limit = if model.search_available() {
        super::admin::web_search_limit(&db, &model).await?
    } else {
        None
    };
    let (upstream, stream, search, input_estimate) =
        prepare(env, origin, &model, route, payload, search_limit)?;
    if search.is_some() {
        if super::console_preferences::web_search_disabled(&db, caller.account).await? {
            return Err(Fault(403, "web_search_user_disabled"));
        }
        if !caller.web_search_allowed {
            return Err(Fault(403, "web_search_not_allowed"));
        }
    }
    let search_requested = search.is_some();
    let id = nonce();
    let started = now();
    let policy = quota::windows(&db, env, caller.account, started, true).await?;
    let blocked = reserve(
        &db,
        env,
        &caller,
        Reservation {
            model: &model,
            stream,
            id: &id,
            at: started,
            search_requested,
            max_searches: search.unwrap_or(0),
        },
        policy.as_ref(),
    )
    .await?;
    let log = logging::RequestLog {
        ctx,
        db,
        id,
        started,
        search_requested,
    };
    if let Some(blocked) = blocked {
        if blocked == "api_key_denied" {
            return logging::failure(
                log,
                403,
                "rejected",
                "api_key_denied",
                Fault(403, "api_key_denied"),
            );
        }
        if blocked == "api_key_limit" {
            return logging::failure(
                log,
                429,
                "rejected",
                "api_key_limit",
                Fault(429, "api_key_limit"),
            );
        }
        if let Some(window) = policy
            .as_ref()
            .and_then(|p| p.windows.iter().find(|window| window.name == blocked))
        {
            return logging::quota_failure(log, *window);
        }
        return logging::failure(
            log,
            429,
            "rejected",
            "daily_limit",
            Fault(429, "kiana_daily_limit"),
        );
    }
    let notice = if let Some(policy) = &policy {
        quota::notice(&log.db, caller.account, policy)
            .await
            .unwrap_or(None)
    } else {
        None
    };
    if notice.is_some() {
        let env = env.clone();
        let account = caller.account.to_owned();
        ctx.wait_until(async move {
            let _ = super::push::quota_wake(&env, &account, started).await;
        });
    }
    let timeout = if search_requested {
        value(env, "MODEL_SEARCH_TIMEOUT_MS")
            .and_then(|raw| raw.parse::<u64>().ok())
            .map_or(logging::SEARCH_TIMEOUT_MS, |ms| ms.clamp(100, 3_600_000))
    } else {
        logging::TIMEOUT_MS
    };
    let result = logging::deadline(Fetch::Request(upstream).send(), started, timeout).await;
    let mime = if stream {
        "text/event-stream"
    } else {
        "application/json"
    };
    if !matches!(&result, Some(Ok(response)) if response.status_code()==200) {
        super::ops::dependency(super::ops::Dependency::Upstream, false);
    }
    let mut response = match result {
        Some(Ok(mut response))
            if response.status_code() == 200
                && response
                    .headers()
                    .get("Content-Type")?
                    .is_some_and(|value| {
                        value
                            .split(';')
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .eq_ignore_ascii_case(mime)
                    }) =>
        {
            logging::outgoing(
                log,
                model,
                response.stream()?,
                stream,
                mime,
                timeout,
                input_estimate,
            )
            .await
        }
        Some(Ok(response)) => {
            let upstream = response.status_code();
            let (finish, reason) = match upstream {
                401 | 403 => ("upstream_error", "upstream_auth"),
                429 => ("upstream_error", "upstream_rate_limit"),
                400 | 404 | 422 => ("upstream_error", "upstream_request"),
                408 | 504 => ("timeout", "upstream_timeout"),
                500..=599 => ("upstream_error", "upstream_server"),
                _ => ("upstream_error", "upstream_response"),
            };
            let fault = if upstream == 429 { LIMIT } else { PROVIDER };
            let retry_after = if upstream == 429 {
                response
                    .headers()
                    .get("Retry-After")?
                    .and_then(|value| validated_retry_after(&value))
            } else {
                None
            };
            let mut failure = logging::failure_unknown(log, upstream, finish, reason, fault)?;
            if let Some(retry_after) = retry_after {
                failure.headers_mut().set("Retry-After", &retry_after)?;
            }
            Ok(failure)
        }
        Some(Err(_)) => {
            logging::failure_unknown(log, 502, "upstream_error", "upstream_connection", PROVIDER)
        }
        None => logging::failure_unknown(
            log,
            504,
            "timeout",
            "upstream_timeout",
            Fault(504, "model_upstream_timeout"),
        ),
    }?;
    if let Some(notice) = notice {
        response
            .headers_mut()
            .set("X-Kiana-Quota-Notice", &notice)?;
    }
    Ok(response)
}

#[cfg(test)]
mod retry_after_tests {
    use super::validated_retry_after_at;

    #[test]
    fn rfc850_year_uses_rolling_fifty_year_boundary() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        for value in [
            "Wednesday, 01-Jan-70 00:00:00 GMT",
            "Wednesday, 01-Jan-76 00:00:00 GMT",
            "Thursday, 01-Jan-76 00:00:01 GMT",
        ] {
            assert_eq!(validated_retry_after_at(value, now).as_deref(), Some(value));
        }
        assert_eq!(
            validated_retry_after_at("Thursday, 01-Jan-70 00:00:00 GMT", now),
            None
        );
    }
}
