//! Account-scoped inference. An operator names the upstream and its secret
//! binding. User input never supplies a destination or upstream credentials.
use super::{
    db::{ms, one, run},
    http::*,
};
use crate::{
    catalog::{self, MESSAGES, Meter, Model, OPENAI},
    domain::{digest, loopback, nonce},
};
use futures::StreamExt;
use kiana_json::js_object::stringify;
use serde_json::{Value, json};
use url::Url;
use worker::{
    Context, D1Database, Env, Fetch, Method, Request, RequestInit, RequestRedirect, Response,
};

const DAY: u64 = 86_400_000;
const UNAVAILABLE: Fault = Fault(503, "models_not_configured");
const PROVIDER: Fault = Fault(502, "model_upstream_error");

fn local(origin: &str) -> bool {
    Url::parse(origin).is_ok_and(|u| loopback(&u))
}

fn models(env: &Env, origin: &str) -> Api<Vec<Model>> {
    let raw = value(env, "MODEL_CATALOG").unwrap_or_else(|| "[]".into());
    catalog::parse(&raw, local(origin)).ok_or(UNAVAILABLE)
}

fn limit(env: &Env) -> Api<u32> {
    value(env, "MODEL_REQUESTS_PER_DAY").map_or(Ok(100), |s| s.parse().map_err(|_| UNAVAILABLE))
}

/// The client reuses its ordinary public catalog ETag cache. No token or
/// account-specific data participates in this cache key.
pub(super) fn list(req: &Request, env: &Env, origin: &str, provider: &str) -> Api {
    let types = req
        .url()?
        .query_pairs()
        .find(|(key, _)| key == "types")
        .map(|(_, v)| v.into_owned());
    let all = types
        .as_deref()
        .is_none_or(|v| v == "chat,image,classifier");
    let mut rows = if provider == "kiana" {
        let rows: Vec<_> = models(env, origin)?
            .iter()
            .map(|m| m.catalog_entry(origin))
            .collect();
        stringify(&Value::Array(rows))
    } else {
        // Serve the checked-in public snapshot to older clients. A reference
        // catalog never grants access to the account inference endpoints.
        let reference: Option<&str> = include!(concat!(env!("OUT_DIR"), "/references.rs"));
        reference.ok_or(NOT_FOUND)?.to_owned()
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
            .set("Last-Modified", env!("REFERENCE_DATE"))?;
    } else if let Some(timestamp) = value(env, "MODEL_CATALOG_LAST_MODIFIED") {
        response.headers_mut().set("Last-Modified", &timestamp)?;
    }
    Ok(response)
}

pub(super) async fn usage(db: &D1Database, env: &Env, account: &str) -> Api {
    let start = now() / DAY * DAY;
    let totals:Value=one(db,
        "SELECT count(*) AS requests,coalesce(sum(status=200),0) AS succeeded,
         coalesce(sum(input_tokens),0) AS inputTokens,coalesce(sum(output_tokens),0) AS outputTokens,
         coalesce(sum(status=200 AND input_tokens IS NULL),0) AS unmetered
         FROM model_requests WHERE account_id=? AND started_ms>=?",
        &[account.into(),ms(start)]).await?.ok_or(UNAVAILABLE)?;
    json(json!({"limit":limit(env)?,"resetAt":start+DAY,"today":totals}))
}

async fn reserve(db: &D1Database, env: &Env, account: &str, model: &Model) -> Api<String> {
    let ts = now();
    let id = nonce();
    // An atomic conditional insert serializes concurrent requests in D1.
    // A disconnected client still consumes a request once it is admitted.
    let changed=run(db,
        "INSERT INTO model_requests(id,account_id,model,started_ms)
        SELECT ?,?,?,? WHERE (SELECT count(*) FROM model_requests WHERE account_id=? AND started_ms>=?) < ?",
        &[id.clone().into(),account.into(),model.id.as_str().into(),ms(ts),
          account.into(),ms(ts/DAY*DAY),limit(env)?.into()]).await?;
    if changed == 1 {
        Ok(id)
    } else {
        Err(Fault(429, "kiana_daily_limit"))
    }
}

fn prepare(env: &Env, origin: &str, model: &Model, mut payload: Value) -> Api<Request> {
    if payload
        .get("messages")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
        || (payload.get("max_completion_tokens").is_some()
            && (model.api == MESSAGES || payload.get("max_tokens").is_some()))
        || payload.get("n").is_some_and(|n| n.as_u64() != Some(1))
        || payload.get("stream").is_some_and(|s| !s.is_boolean())
    {
        return Err(INVALID);
    }
    // Bound completion length independently of whether the upstream happens
    // to enforce its advertised limit. Never forward extension routing options.
    for key in ["max_tokens", "max_completion_tokens"] {
        if payload.get(key).is_some_and(|n| {
            n.as_u64()
                .is_none_or(|n| n == 0 || n > u64::from(model.max_tokens))
        }) {
            return Err(INVALID);
        }
    }
    if payload.get("max_tokens").is_none() && payload.get("max_completion_tokens").is_none() {
        payload["max_tokens"] = json!(model.max_tokens);
    }
    let data = payload.as_object_mut().ok_or(INVALID)?;
    for key in [
        "api_key",
        "api_base",
        "base_url",
        "headers",
        "extra_headers",
        "provider",
        "webhook",
        "fallbacks",
        "store",
        "metadata",
        "user",
    ] {
        data.remove(key);
    }
    let stream = payload["stream"] == true;
    if stream && model.api == OPENAI {
        payload["stream_options"] = json!({"include_usage":true})
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_redirect(RequestRedirect::Manual)
        .with_body(Some(stringify(&payload).into()));
    let mut upstream = Request::new_with_init(&model.endpoint, &init)?;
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
    } else {
        headers.set("Authorization", &format!("Bearer {secret}"))?;
    }
    Ok(upstream)
}

async fn account_response(
    db: D1Database,
    id: String,
    mut upstream: Response,
    sse: bool,
) -> Api<()> {
    let mut meter = Meter::default();
    let mut stream = upstream.stream()?;
    while let Some(chunk) = stream.next().await {
        meter.feed(&chunk?, sse);
    }
    meter.finish();
    if meter.observed {
        run(
            &db,
            "UPDATE model_requests SET status=200,input_tokens=?,output_tokens=? WHERE id=?",
            &[meter.input.into(), meter.output.into(), id.into()],
        )
        .await?;
    } else {
        run(
            &db,
            "UPDATE model_requests SET status=200 WHERE id=?",
            &[id.into()],
        )
        .await?;
    }
    run(
        &db,
        "DELETE FROM model_requests WHERE started_ms<?",
        &[ms(now().saturating_sub(31 * DAY))],
    )
    .await?;
    Ok(())
}

pub(super) async fn infer(
    req: &mut Request,
    env: &Env,
    ctx: &Context,
    account: &str,
    origin: &str,
    api: &str,
) -> Api {
    let payload: Value = body(req, 4 * 1024 * 1024).await?;
    let requested = payload["model"].as_str().ok_or(INVALID)?;
    let model = models(env, origin)?
        .into_iter()
        .find(|m| m.id == requested && m.api == api)
        .ok_or(Fault(400, "model_unavailable"))?;
    let stream = payload["stream"] == true;
    let upstream = prepare(env, origin, &model, payload)?;
    let db = env.d1("DB")?;
    let id = reserve(&db, env, account, &model).await?;
    let result = Fetch::Request(upstream).send().await;
    let mime = if stream {
        "text/event-stream"
    } else {
        "application/json"
    };
    let mut response = match result {
        Ok(r)
            if r.status_code() == 200
                && r.headers().get("Content-Type")?.is_some_and(|s| {
                    s.split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .eq_ignore_ascii_case(mime)
                }) =>
        {
            r
        }
        result => {
            let status = result.map_or(502, |r| match r.status_code() {
                400..=599 => r.status_code(),
                _ => 502,
            });
            run(
                &db,
                "UPDATE model_requests SET status=? WHERE id=?",
                &[u32::from(status).into(), id.into()],
            )
            .await?;
            return Err(if status == 429 { LIMIT } else { PROVIDER });
        }
    };
    // Tee before delivering any bytes. Never delay first text until the
    // final usage chunk, and do not copy upstream cookies or diagnostic headers.
    let tee = response.cloned()?;
    ctx.wait_until(async move {
        let _ = account_response(db, id, tee, stream).await;
    });
    let mut outgoing = Response::from_body(response.into_parts().1)?;
    outgoing.headers_mut().set("Content-Type", mime)?;
    Ok(outgoing)
}
