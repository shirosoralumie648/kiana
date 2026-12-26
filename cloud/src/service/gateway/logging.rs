use std::time::Duration;

use futures::{StreamExt, channel::oneshot, future::Either};
use serde_json::json;
use worker::{ByteStream, Context, D1Database, Delay, Response};

use super::{DAY, Meter, Model};
use crate::catalog::SearchOutcome;
use crate::service::db::{ms, run};
use crate::service::http::{Api, now};

pub(super) const TIMEOUT_MS: u64 = 120_000;
pub(super) const SEARCH_TIMEOUT_MS: u64 = 600_000;
pub(super) const HEADER: &str = "X-Kiana-Request-Id";

struct End {
    meter: Meter,
    first: Option<u64>,
    elapsed: u64,
    status: u16,
    finish: &'static str,
    error: Option<&'static str>,
    search_requested: bool,
}

struct BodyMeter {
    meter: Meter,
    started: u64,
    stream: bool,
    first: Option<u64>,
    complete: Option<oneshot::Sender<End>>,
    timeout_ms: u64,
    search_requested: bool,
}

impl BodyMeter {
    fn finish(&mut self, status: u16, finish: &'static str, error: Option<&'static str>) {
        let Some(complete) = self.complete.take() else {
            return;
        };
        self.meter.finish();
        let _ = complete.send(End {
            meter: std::mem::take(&mut self.meter),
            first: self.first,
            elapsed: now().saturating_sub(self.started),
            status,
            finish,
            error,
            search_requested: self.search_requested,
        });
    }
}

impl Drop for BodyMeter {
    fn drop(&mut self) {
        self.finish(499, "client_disconnected", Some("client_disconnected"));
    }
}

pub(super) async fn deadline<T>(
    future: impl Future<Output = T>,
    started: u64,
    timeout_ms: u64,
) -> Option<T> {
    let remaining = timeout_ms.saturating_sub(now().saturating_sub(started));
    if remaining == 0 {
        return None;
    }
    match futures::future::select(
        std::pin::pin!(future),
        std::pin::pin!(Delay::from(Duration::from_millis(remaining))),
    )
    .await
    {
        Either::Left((output, _)) => Some(output),
        Either::Right(_) => None,
    }
}

pub(super) struct RequestLog<'a> {
    pub ctx: &'a Context,
    pub db: D1Database,
    pub id: String,
    pub started: u64,
    pub search_requested: bool,
}

pub(super) fn outgoing(
    request: RequestLog<'_>,
    model: Model,
    body: ByteStream,
    sse: bool,
    mime: &str,
    timeout_ms: u64,
) -> Api {
    let RequestLog {
        ctx,
        db,
        id,
        started,
        search_requested,
    } = request;
    let (complete, result) = oneshot::channel();
    let state = BodyMeter {
        meter: Meter::default(),
        started,
        stream: sse,
        first: None,
        complete: Some(complete),
        timeout_ms,
        search_requested,
    };
    let stream = futures::stream::unfold(Some((body, state)), |value| async move {
        let (mut body, mut state) = value?;
        match deadline(body.next(), state.started, state.timeout_ms).await {
            Some(Some(Ok(bytes))) => {
                state.meter.feed(&bytes, state.stream);
                if state.first.is_none()
                    && (state.meter.output_started || !state.stream)
                    && !bytes.is_empty()
                {
                    state.first = Some(now().saturating_sub(state.started));
                }
                Some((Ok(bytes), Some((body, state))))
            }
            Some(Some(Err(error))) => {
                state.finish(502, "upstream_error", Some("upstream_interrupted"));
                Some((Err(error), None))
            }
            Some(None) => {
                state.meter.finish();
                if state.meter.stream_error {
                    state.finish(502, "upstream_error", Some("upstream_stream_error"));
                } else if state.stream && !state.meter.stream_terminal {
                    state.finish(502, "upstream_error", Some("upstream_interrupted"));
                } else {
                    state.finish(200, "completed", None);
                }
                None
            }
            None => {
                state.finish(504, "timeout", Some("upstream_timeout"));
                Some((
                    Err(worker::Error::RustError("Hosted response timed out".into())),
                    None,
                ))
            }
        }
    });
    let mut response = Response::from_stream(stream)?;
    response.headers_mut().set("Content-Type", mime)?;
    response.headers_mut().set(HEADER, &id)?;
    ctx.wait_until(async move {
        if let Ok(end) = result.await {
            let _ = settle(&db, &id, &model, end).await;
        }
        if id.starts_with('a') {
            let _ = prune(&db).await;
        }
    });
    Ok(response)
}

async fn settle(db: &D1Database, id: &str, model: &Model, end: End) -> Api<()> {
    if end.status != 499 {
        crate::service::ops::dependency(
            crate::service::ops::Dependency::Upstream,
            end.status == 200,
        );
    }
    let nullable = |value: Option<u64>| value.map_or(wasm_bindgen::JsValue::NULL, ms);
    let input = end
        .meter
        .has_input
        .then(|| u64::from(end.meter.billable_input(&model.api)));
    let output = end.meter.has_output.then_some(u64::from(end.meter.output));
    let outcome = if end.status == 200 {
        SearchOutcome::Completed
    } else {
        SearchOutcome::Aborted
    };
    let uses = end
        .meter
        .search_uses(model, end.search_requested, outcome);
    let search_cost = uses.and_then(|uses| end.meter.search_cost_micros(uses, model));
    let tokens = (end.status == 200)
        .then(|| end.meter.cost_micros(model))
        .flatten();
    let total = match (tokens, search_cost) {
        (Some(tokens), Some(search)) => tokens.checked_add(search),
        _ => None,
    };
    run(db, "UPDATE model_requests SET status=?, input_tokens=?, output_tokens=?, cache_read_tokens=?,
        cache_write_tokens=?, reasoning_tokens=?, cost_micros=?, search_uses=?, search_cost_micros=?,
        first_output_ms=?, elapsed_ms=?, finish=?, error_class=?
        WHERE id=? AND finish IS NULL", &[
            u32::from(end.status).into(), nullable(input), nullable(output),
            nullable(input.map(|_| u64::from(end.meter.cache_read))),
            nullable(input.map(|_| u64::from(end.meter.cache_write))),
            nullable(output.map(|_| u64::from(end.meter.reasoning))),
            nullable(total), nullable(uses.map(u64::from)), nullable(search_cost),
            nullable(end.first), ms(end.elapsed),
            end.finish.into(), end.error.map_or(wasm_bindgen::JsValue::NULL, Into::into), id.into(),
        ]).await?;
    Ok(())
}

pub(super) fn failure(
    request: RequestLog<'_>,
    status: u16,
    finish: &'static str,
    kind: &'static str,
    fault: super::Fault,
) -> Api {
    failure_search(request, status, finish, kind, fault, false)
}

pub(super) fn failure_unknown(
    request: RequestLog<'_>,
    status: u16,
    finish: &'static str,
    kind: &'static str,
    fault: super::Fault,
) -> Api {
    failure_search(request, status, finish, kind, fault, true)
}

fn failure_search(
    request: RequestLog<'_>,
    status: u16,
    finish: &'static str,
    kind: &'static str,
    fault: super::Fault,
    search_unknown: bool,
) -> Api {
    let response = crate::service::http::finish(Err(fault))?;
    finish_failure(request, status, finish, kind, response, search_unknown)
}

pub(super) fn quota_failure(request: RequestLog<'_>, window: crate::service::quota::Window) -> Api {
    let mut response = crate::service::http::json(json!({"error": {
        "type":"insufficient_quota","code":"kiana_window_limit","window":window.name,
        "resetAt":window.end,
        "message":"Kiana 托管模型额度已用完。请在该窗口恢复后再试，或用 /model 改用自己的渠道。"
    }}))?
    .with_status(429);
    response
        .headers_mut()
        .set("X-Kiana-Quota-Notice", window.name)?;
    response
        .headers_mut()
        .set("X-Kiana-Quota-Reset-At", &window.end.to_string())?;
    response.headers_mut().set(
        "Retry-After",
        &window.end.saturating_sub(now()).div_ceil(1000).to_string(),
    )?;
    finish_failure(request, 429, "rejected", window.name, response, false)
}

fn finish_failure(
    request: RequestLog<'_>,
    status: u16,
    finish: &'static str,
    kind: &'static str,
    mut response: Response,
    search_unknown: bool,
) -> Api {
    let RequestLog {
        ctx,
        db,
        id,
        started,
        ..
    } = request;
    let elapsed = now().saturating_sub(started);
    response.headers_mut().set(HEADER, &id)?;
    ctx.wait_until(async move {
        let _ = run(
            &db,
            "UPDATE model_requests SET status=?, elapsed_ms=?, finish=?, error_class=?,
             search_uses=CASE WHEN search_requested=1 AND ?5=1 THEN NULL ELSE 0 END,
             search_cost_micros=CASE WHEN search_requested=1 AND ?5=1 THEN NULL ELSE 0 END
             WHERE id=?6 AND finish IS NULL",
            &[
                u32::from(status).into(),
                ms(elapsed),
                finish.into(),
                kind.into(),
                u32::from(search_unknown).into(),
                id.as_str().into(),
            ],
        )
        .await;
        if id.starts_with('a') {
            let _ = prune(&db).await;
        }
    });
    Ok(response)
}

async fn prune(db: &D1Database) -> Api<()> {
    let now = now();
    run(
        db,
        "DELETE FROM model_quota_notices WHERE started_ms<?",
        &[ms(now.saturating_sub(62 * DAY))],
    )
    .await?;
    run(
        db,
        "UPDATE model_requests SET finish='unfinished',error_class='unfinished'
        WHERE status=0 AND finish IS NULL AND started_ms<?",
        &[ms(now.saturating_sub(15 * 60_000))],
    )
    .await?;
    run(
        db,
        "DELETE FROM model_requests WHERE started_ms<?",
        &[ms(now.saturating_sub(31 * DAY))],
    )
    .await?;
    let date = chrono::DateTime::from_timestamp_millis(now as i64)
        .and_then(|time| time.checked_sub_months(chrono::Months::new(13)))
        .map_or(now.saturating_sub(400 * DAY), |time| {
            time.timestamp_millis() as u64
        });
    run(
        db,
        "DELETE FROM model_usage_daily WHERE day<?",
        &[ms(date / DAY * DAY)],
    )
    .await?;
    Ok(())
}

pub(super) fn price_snapshot(model: &Model) -> String {
    let mut snapshot = json!(model.cost);
    if let Some(price) = model.search_price()
        && let Some(object) = snapshot.as_object_mut()
    {
        object.insert("searchCostPer1000".into(), json!(price));
    }
    kiana_json::stringify_native(&snapshot)
}
