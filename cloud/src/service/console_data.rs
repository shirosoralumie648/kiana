//! Read-only, account-bound dashboard projections of request metadata.
use std::collections::BTreeMap;

use serde_json::{Value, json};
use wasm_bindgen::JsValue;
use worker::{D1Database, Request, Response};

use super::auth::Principal;
use super::db::{ms, one, stmt};
use super::http::*;

const DAY: u64 = 86_400_000;
const LOG_DAYS: u64 = 31;
const MAX_DAYS: u64 = 400;
const PAGE: usize = 50;

fn query(req: &Request) -> Api<BTreeMap<String, String>> {
    Ok(req.url()?.query_pairs().into_owned().collect())
}

fn range(query: &BTreeMap<String, String>, default_days: u64, max_days: u64) -> Api<(u64, u64)> {
    let at = now();
    let parse = |name: &str| {
        query
            .get(name)
            .map(|value| value.parse::<u64>().map_err(|_| INVALID))
            .transpose()
    };
    let end = parse("to")?.unwrap_or(at);
    let start = parse("from")?.unwrap_or(end.saturating_sub(default_days * DAY));
    if end <= start || end > at.saturating_add(DAY) || end - start > max_days * DAY {
        return Err(INVALID);
    }
    Ok((start, end))
}

pub(super) fn authorize(req: &Request, account: &Principal, origin: &str) -> Api<()> {
    account.browser()?;
    if req
        .headers()
        .get("Origin")?
        .is_some_and(|value| value != origin)
        || req
            .headers()
            .get("Sec-Fetch-Site")?
            .is_some_and(|value| value == "cross-site")
    {
        return Err(DENIED);
    }
    Ok(())
}

const METRICS: &[&str] = &[
    "requests",
    "succeeded",
    "inputTokens",
    "outputTokens",
    "cacheReadTokens",
    "cacheWriteTokens",
    "reasoningTokens",
    "costMicros",
    "unknownCost",
    "searchUses",
    "searchCostMicros",
    "unknownSearch",
];

/// Historical full UTC days use the rollup. Partial days use the same
/// dimensions from the surviving raw receipts to avoid reading the full month.
const USAGE_ROWS: &str = "
WITH metered AS (
    SELECT day,model,api,device,source,api_key,requests,succeeded,input_tokens,output_tokens,
           cache_read_tokens,cache_write_tokens,reasoning_tokens,cost_micros,unknown_cost,
           search_uses,search_cost_micros,unknown_search,unknown_search_cost,unverified_search_cost
    FROM model_usage_daily WHERE account_id=?1 AND day>=?4 AND day<?5
    UNION ALL
    SELECT started_ms/86400000*86400000,model,api,coalesce(device_id,''),source,coalesce(api_key_id,''),count(*),sum(status=200),
           sum(coalesce(input_tokens,0)),sum(coalesce(output_tokens,0)),sum(coalesce(cache_read_tokens,0)),
           sum(coalesce(cache_write_tokens,0)),sum(coalesce(reasoning_tokens,0)),sum(coalesce(cost_micros,0)),sum(cost_micros IS NULL),
           sum(coalesce(search_uses,0)),sum(coalesce(search_cost_micros,0)),
           sum(search_requested=1 AND search_uses IS NULL),
           sum(search_requested=1 AND search_cost_micros IS NULL),0
    FROM (
        SELECT started_ms,model,api,device_id,source,api_key_id,status,input_tokens,output_tokens,
               cache_read_tokens,cache_write_tokens,reasoning_tokens,cost_micros,search_uses,search_cost_micros,
               search_requested
        FROM model_requests WHERE account_id=?1 AND admitted=1
            AND started_ms>=?2 AND started_ms<min(?3,?4)
        UNION ALL
        SELECT started_ms,model,api,device_id,source,api_key_id,status,input_tokens,output_tokens,
               cache_read_tokens,cache_write_tokens,reasoning_tokens,cost_micros,search_uses,search_cost_micros,
               search_requested
        FROM model_requests WHERE account_id=?1 AND admitted=1
            AND started_ms>=max(?2,?4,?5) AND started_ms<?3
    ) GROUP BY 1,2,3,4,5,6
)
SELECT day,model,api,device,source,sum(requests) AS requests,sum(succeeded) AS succeeded,
    sum(input_tokens) AS inputTokens,sum(output_tokens) AS outputTokens,sum(cache_read_tokens) AS cacheReadTokens,
    sum(cache_write_tokens) AS cacheWriteTokens,sum(reasoning_tokens) AS reasoningTokens,
    sum(cost_micros) AS costMicros,sum(unknown_cost) AS unknownCost,
    sum(search_uses) AS searchUses,sum(search_cost_micros) AS searchCostMicros,
    sum(unknown_search) AS unknownSearch,api_key AS apiKey,
    sum(coalesce(unknown_search_cost,0)) AS unknownSearchCost,
    sum(unverified_search_cost) AS unverifiedSearchCost
FROM metered GROUP BY day,model,api,device,source,api_key ORDER BY day,model,api,device,source,api_key";

async fn usage_rows(db: &D1Database, account: &str, start: u64, end: u64) -> Api<Vec<Value>> {
    let day_start = start.div_ceil(DAY) * DAY;
    let day_end = end / DAY * DAY;
    Ok(stmt(
        db,
        USAGE_ROWS,
        &[
            account.into(),
            ms(start),
            ms(end),
            ms(day_start),
            ms(day_end),
        ],
    )?
    .all()
    .await?
    .results()?)
}

fn totals(rows: &[Value]) -> Value {
    Value::Object(
        METRICS
            .iter()
            .chain(["unknownSearchCost", "unverifiedSearchCost"].iter())
            .map(|field| {
                (
                    (*field).to_owned(),
                    json!(
                        rows.iter()
                            .filter_map(|row| row[*field].as_u64())
                            .sum::<u64>()
                    ),
                )
            })
            .collect(),
    )
}

pub(super) async fn usage(req: &Request, db: &D1Database, account: &str) -> Api {
    let params = query(req)?;
    let (start, end) = range(&params, 30, MAX_DAYS)?;
    let previous = start.saturating_sub(end - start);
    let rows = usage_rows(db, account, start, end).await?;
    let compare = usage_rows(db, account, previous, start).await?;
    json(json!({
        "from":start,"to":end,"timezone":"UTC","resetAt":now() / DAY * DAY + DAY,
        "totals":totals(&rows),"previous":totals(&compare),"rows":rows,
        "partialDaysAvailableFrom":now().saturating_sub(LOG_DAYS*DAY)
    }))
}

fn csv_cell(field: &str) -> String {
    let prefix = if field.starts_with(['=', '+', '-', '@', '\t', '\r', '\n']) {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", field.replace('"', "\"\""))
}

pub(super) async fn export(req: &Request, db: &D1Database, account: &str) -> Api {
    let params = query(req)?;
    let (start, end) = range(&params, 30, MAX_DAYS)?;
    let rows = usage_rows(db, account, start, end).await?;
    let fields: Vec<_> = ["day", "model", "api", "device", "source"]
        .into_iter()
        .chain(METRICS.iter().copied())
        .chain(["key"])
        .collect();
    let mut grouped: BTreeMap<(u64, String, String, String), Value> = BTreeMap::new();
    for row in rows {
        let key = (
            row["day"].as_u64().unwrap_or_default(),
            row["model"].as_str().unwrap_or("").to_owned(),
            row["device"].as_str().unwrap_or("").to_owned(),
            row["apiKey"].as_str().unwrap_or("").to_owned(),
        );
        let item = grouped
            .entry(key.clone())
            .or_insert_with(|| json!({"day":key.0,"model":key.1,"device":key.2,"key":key.3}));
        for field in METRICS {
            item[*field] = json!(
                item[*field].as_u64().unwrap_or_default()
                    + row[*field].as_u64().unwrap_or_default()
            );
        }
    }
    let fields: Vec<_> = fields
        .into_iter()
        .filter(|field| !matches!(*field, "api" | "source"))
        .collect();
    let mut csv = fields.join(",");
    csv.push_str("\r\n");
    for item in grouped.into_values() {
        csv.push_str(
            &fields
                .iter()
                .map(|field| {
                    let value = &item[*field];
                    if let Some(value) = value.as_str() {
                        csv_cell(value)
                    } else {
                        value.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
        );
        csv.push_str("\r\n");
    }
    let mut response = Response::ok(csv)?;
    response
        .headers_mut()
        .set("Content-Type", "text/csv; charset=utf-8")?;
    response.headers_mut().set(
        "Content-Disposition",
        "attachment; filename=kiana-usage.csv",
    )?;
    Ok(response)
}

const LOG_FIELDS: &str = "
    id,model,api,device_id AS deviceId,api_key_id AS apiKeyId,source,started_ms AS startedAt,status,
    CASE WHEN finish IS NOT NULL THEN finish WHEN started_ms<?2 THEN 'unfinished' ELSE 'pending' END AS finish,
    CASE WHEN finish IS NULL AND started_ms<?2 THEN 'unfinished' ELSE error_class END AS errorClass,
    elapsed_ms AS elapsedMs,first_output_ms AS firstOutputMs,streamed,admitted,
    input_tokens AS inputTokens,output_tokens AS outputTokens,cache_read_tokens AS cacheReadTokens,
    cache_write_tokens AS cacheWriteTokens,cache_write_5m_tokens AS cacheWrite5mTokens,
    cache_write_1h_tokens AS cacheWrite1hTokens,reasoning_tokens AS reasoningTokens,
    cost_micros AS costMicros,cost_estimated AS costEstimated,
    search_requested AS searchRequested,search_uses AS searchUses,search_cost_micros AS searchCostMicros,
    price_version AS priceVersion";

fn valid_nonce(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(super) async fn detail(db: &D1Database, account: &str, id: &str) -> Api {
    if !valid_nonce(id) {
        return Err(NOT_FOUND);
    }
    let sql = format!(
        "SELECT {LOG_FIELDS},price_snapshot AS priceSnapshot FROM model_requests
        WHERE account_id=?1 AND id=?3 AND started_ms>=?4"
    );
    let at = now();
    let item: Value = one(
        db,
        &sql,
        &[
            account.into(),
            ms(at.saturating_sub(15 * 60_000)),
            id.into(),
            ms(at.saturating_sub(LOG_DAYS * DAY)),
        ],
    )
    .await?
    .ok_or(NOT_FOUND)?;
    json(item)
}

pub(super) async fn logs(req: &Request, db: &D1Database, account: &str) -> Api {
    let params = query(req)?;
    let (start, end) = range(&params, 7, LOG_DAYS)?;
    let at = now();
    let stale = at.saturating_sub(15 * 60_000);
    let mut binds = vec![
        account.into(),
        ms(stale),
        ms(start.max(at.saturating_sub(LOG_DAYS * DAY))),
        ms(end),
    ];
    let mut where_sql = String::from("account_id=?1 AND started_ms>=?3 AND started_ms<?4");
    for (param, column) in [
        ("model", "model"),
        ("api", "api"),
        ("device", "device_id"),
        ("key", "api_key_id"),
        ("status", "status"),
        (
            "finish",
            "coalesce(finish,CASE WHEN started_ms<?2 THEN 'unfinished' ELSE 'pending' END)",
        ),
    ] {
        if let Some(value) = params.get(param).filter(|value| !value.is_empty()) {
            if value.len() > 180 {
                return Err(INVALID);
            }
            if param == "finish" && value == "failed" {
                where_sql.push_str(&format!(" AND {column} IN ('upstream_error','timeout','client_disconnected','rejected','unfinished')"));
            } else {
                binds.push(JsValue::from(value.as_str()));
                where_sql.push_str(&format!(" AND {column}=?{}", binds.len()));
            }
        }
    }
    let latency_sql = format!(
        "SELECT model,first_output_ms AS firstOutputMs,elapsed_ms AS elapsedMs,
        output_tokens AS outputTokens FROM model_requests WHERE {where_sql}
        AND first_output_ms IS NOT NULL AND status=200 ORDER BY started_ms DESC,id DESC LIMIT 2001"
    );
    let latency: Vec<Value> = stmt(db, &latency_sql, &binds)?.all().await?.results()?;
    if let Some(cursor) = params.get("cursor") {
        let (time, id) = cursor.split_once(':').ok_or(INVALID)?;
        let time = time.parse::<u64>().map_err(|_| INVALID)?;
        if !valid_nonce(id) {
            return Err(INVALID);
        }
        binds.push(ms(time));
        let pos = binds.len();
        binds.push(id.into());
        where_sql.push_str(&format!(
            " AND (started_ms<?{pos} OR (started_ms=?{pos} AND id<?{}))",
            pos + 1
        ));
    }
    let sql = format!(
        "SELECT {LOG_FIELDS} FROM model_requests WHERE {where_sql}
        ORDER BY started_ms DESC,id DESC LIMIT {}",
        PAGE + 1
    );
    let mut rows: Vec<Value> = stmt(db, &sql, &binds)?.all().await?.results()?;
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    let cursor = rows
        .last()
        .filter(|_| more)
        .map(|row| format!("{}:{}", row["startedAt"], row["id"].as_str().unwrap_or("")));
    json(
        json!({"rows":rows,"nextCursor":cursor,"latency":summarize_latency(&latency[..latency.len().min(2000)]),"latencySampled":latency.len()>2000}),
    )
}

fn summarize_latency(rows: &[Value]) -> Vec<Value> {
    let mut by_model: BTreeMap<&str, (Vec<u64>, Vec<f64>)> = BTreeMap::new();
    for row in rows {
        let model = row["model"].as_str().unwrap_or("");
        let Some(first) = row["firstOutputMs"].as_u64() else {
            continue;
        };
        let group = by_model.entry(model).or_default();
        group.0.push(first);
        if let Some((elapsed, tokens)) = row["elapsedMs"].as_u64().zip(row["outputTokens"].as_u64())
            && elapsed > first
        {
            group
                .1
                .push(tokens as f64 * 1000.0 / (elapsed - first) as f64);
        }
    }
    by_model.into_iter().map(|(model,(mut first,speeds))| {
        first.sort_unstable();
        let percentile = |p: usize| (first.len()>=5).then(|| first[(first.len()*p).div_ceil(100)-1]);
        json!({"model":model,"samples":first.len(),"p50":percentile(50),"p95":percentile(95),
            "outputPerSecond":(!speeds.is_empty()).then(|| speeds.iter().sum::<f64>()/speeds.len() as f64)})
    }).collect()
}
