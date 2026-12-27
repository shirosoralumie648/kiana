use std::time::Duration;

use futures::{StreamExt, channel::oneshot, future::Either};
use serde_json::json;
use worker::{ByteStream, Context, D1Database, Delay, Response};

use super::{DAY, Meter, Model};
use crate::catalog::{SearchOutcome, TokenCharge, round_micros};
use crate::domain::digest;
use crate::service::db::{ms, run};
use crate::service::http::{Api, now};

pub(super) const TIMEOUT_MS: u64 = 120_000;
pub(super) const SEARCH_TIMEOUT_MS: u64 = 600_000;
pub(super) const HEADER: &str = "X-Kiana-Request-Id";
const MAX_BUFFERED_BYTES: usize = 8 * 1024 * 1024;

struct End {
    meter: Meter,
    first: Option<u64>,
    elapsed: u64,
    status: u16,
    finish: &'static str,
    error: Option<&'static str>,
    search_requested: bool,
    input_estimate: u32,
}

struct BodyMeter {
    meter: Meter,
    started: u64,
    stream: bool,
    first: Option<u64>,
    complete: Option<oneshot::Sender<End>>,
    timeout_ms: u64,
    search_requested: bool,
    input_estimate: u32,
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
            input_estimate: self.input_estimate,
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

pub(super) async fn outgoing(
    request: RequestLog<'_>,
    model: Model,
    body: ByteStream,
    sse: bool,
    mime: &str,
    timeout_ms: u64,
    input_estimate: u32,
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
        input_estimate,
    };
    if sse {
        streamed(ctx, db, id, model, body_stream(body, state), mime, result)
    } else {
        buffered(ctx, db, id, model, body, mime, state, result).await
    }
}

fn body_stream(
    body: ByteStream,
    state: BodyMeter,
) -> impl futures::Stream<Item = worker::Result<Vec<u8>>> + 'static {
    futures::stream::unfold(Some((body, state)), |value| async move {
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
    })
}

fn streamed(
    ctx: &Context,
    db: D1Database,
    id: String,
    model: Model,
    stream: impl futures::Stream<Item = worker::Result<Vec<u8>>> + 'static,
    mime: &str,
    result: oneshot::Receiver<End>,
) -> Api {
    let mut response = Response::from_stream(stream)?;
    response.headers_mut().set("Content-Type", mime)?;
    response.headers_mut().set(HEADER, &id)?;
    after(ctx, db, id, model, result);
    Ok(response)
}

fn after(ctx: &Context, db: D1Database, id: String, model: Model, result: oneshot::Receiver<End>) {
    ctx.wait_until(async move {
        if let Ok(end) = result.await {
            let _ = settle(&db, &id, &model, end).await;
        }
        if id.starts_with('a') {
            let _ = prune(&db).await;
        }
    });
}

async fn buffered(
    ctx: &Context,
    db: D1Database,
    id: String,
    model: Model,
    mut body: ByteStream,
    mime: &str,
    mut state: BodyMeter,
    result: oneshot::Receiver<End>,
) -> Api {
    let mut prefix: Vec<u8> = Vec::new();
    loop {
        match deadline(body.next(), state.started, state.timeout_ms).await {
            Some(Some(Ok(bytes))) => {
                state.meter.feed(&bytes, state.stream);
                if state.first.is_none()
                    && (state.meter.output_started || !state.stream)
                    && !bytes.is_empty()
                {
                    state.first = Some(now().saturating_sub(state.started));
                }
                prefix.extend_from_slice(&bytes);
                if prefix.len() > MAX_BUFFERED_BYTES {
                    let stream =
                        futures::stream::once(async move { Ok::<Vec<u8>, worker::Error>(prefix) })
                            .chain(body_stream(body, state));
                    return streamed(ctx, db, id, model, stream, mime, result);
                }
            }
            Some(Some(Err(_))) => {
                state.finish(502, "upstream_error", Some("upstream_interrupted"));
                return buffered_failure(ctx, db, id, model, result);
            }
            Some(None) => {
                state.meter.finish();
                if state.meter.stream_error {
                    state.finish(502, "upstream_error", Some("upstream_stream_error"));
                    return buffered_failure(ctx, db, id, model, result);
                }
                let charge = state.meter.token_charge(&model, state.input_estimate);
                let uses = state.meter.search_uses(
                    &model,
                    state.search_requested,
                    SearchOutcome::Completed,
                );
                let search_exact =
                    uses.and_then(|uses| state.meter.search_cost_exact_micros(uses, &model));
                let total = match (charge, search_exact) {
                    (Some(charge), Some(search)) => round_micros(charge.micros + search),
                    _ => None,
                };
                let estimated = charge.is_some_and(|charge| charge.estimated);
                state.finish(200, "completed", None);
                let mut response = Response::from_bytes(prefix)?;
                response.headers_mut().set("Content-Type", mime)?;
                response.headers_mut().set(HEADER, &id)?;
                if let Some(total) = total {
                    response
                        .headers_mut()
                        .set("X-Kiana-Cost-Micros", &total.to_string())?;
                }
                response
                    .headers_mut()
                    .set("X-Kiana-Price-Version", &digest(&price_snapshot(&model)))?;
                if estimated {
                    response.headers_mut().set("X-Kiana-Cost-Estimated", "1")?;
                }
                after(ctx, db, id, model, result);
                return Ok(response);
            }
            None => {
                state.finish(504, "timeout", Some("upstream_timeout"));
                let mut response =
                    crate::service::http::finish(Err(super::Fault(504, "model_upstream_timeout")))?;
                response.headers_mut().set(HEADER, &id)?;
                after(ctx, db, id, model, result);
                return Ok(response);
            }
        }
    }
}

fn buffered_failure(
    ctx: &Context,
    db: D1Database,
    id: String,
    model: Model,
    result: oneshot::Receiver<End>,
) -> Api {
    let mut response = crate::service::http::finish(Err(super::PROVIDER))?;
    response.headers_mut().set(HEADER, &id)?;
    after(ctx, db, id, model, result);
    Ok(response)
}

async fn settle(db: &D1Database, id: &str, model: &Model, end: End) -> Api<()> {
    if end.status != 499 {
        crate::service::ops::dependency(
            crate::service::ops::Dependency::Upstream,
            end.status == 200,
        );
    }
    let charge = if end.status == 502
        && !end.meter.has_input
        && !end.meter.has_output
        && end.meter.visible_bytes == 0
        && end.meter.thinking_bytes == 0
    {
        Some(TokenCharge {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            cache_write_5m: 0,
            cache_write_1h: 0,
            reasoning: 0,
            estimated: false,
            micros: 0.,
        })
    } else {
        end.meter.token_charge(model, end.input_estimate)
    };
    let outcome = if end.status == 200 {
        SearchOutcome::Completed
    } else {
        SearchOutcome::Aborted
    };
    let uses = end.meter.search_uses(model, end.search_requested, outcome);
    let search_exact = uses.and_then(|uses| end.meter.search_cost_exact_micros(uses, model));
    let search_cost = search_exact.and_then(round_micros);
    let total = match (charge, search_exact) {
        (Some(charge), Some(search)) => round_micros(charge.micros + search),
        _ => None,
    };
    let estimated = u32::from(charge.is_some_and(|charge| charge.estimated));
    let (
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        write_5m_tokens,
        write_1h_tokens,
        reasoning_tokens,
    ) = match charge {
        Some(charge) => (
            Some(u64::from(charge.input)),
            Some(u64::from(charge.output)),
            Some(u64::from(charge.cache_read)),
            Some(u64::from(charge.cache_write)),
            (charge.cache_write_5m > 0).then_some(u64::from(charge.cache_write_5m)),
            (charge.cache_write_1h > 0).then_some(u64::from(charge.cache_write_1h)),
            Some(u64::from(charge.reasoning)),
        ),
        None => {
            let input = end
                .meter
                .has_input
                .then(|| u64::from(end.meter.billable_input(&model.api)));
            let output = end.meter.has_output.then_some(u64::from(end.meter.output));
            (
                input,
                output,
                input.map(|_| u64::from(end.meter.cache_read)),
                input.map(|_| u64::from(end.meter.cache_write)),
                input.and_then(|_| (end.meter.cache_write_5m > 0).then_some(u64::from(end.meter.cache_write_5m))),
                input.and_then(|_| (end.meter.cache_write_1h > 0).then_some(u64::from(end.meter.cache_write_1h))),
                output.map(|_| u64::from(end.meter.reasoning)),
            )
        }
    };
    let nullable = |value: Option<u64>| value.map_or(wasm_bindgen::JsValue::NULL, ms);
    run(
        db,
        "UPDATE model_requests SET status=?, input_tokens=?, output_tokens=?, cache_read_tokens=?,
        cache_write_tokens=?, cache_write_5m_tokens=?, cache_write_1h_tokens=?, reasoning_tokens=?,
        cost_micros=?, cost_estimated=?, search_uses=?, search_cost_micros=?, first_output_ms=?,
        elapsed_ms=?, finish=?, error_class=?
        WHERE id=? AND finish IS NULL",
        &[
            u32::from(end.status).into(),
            nullable(input_tokens),
            nullable(output_tokens),
            nullable(cache_read_tokens),
            nullable(cache_write_tokens),
            nullable(write_5m_tokens),
            nullable(write_1h_tokens),
            nullable(reasoning_tokens),
            nullable(total),
            estimated.into(),
            nullable(uses.map(u64::from)),
            nullable(search_cost),
            nullable(end.first),
            ms(end.elapsed),
            end.finish.into(),
            end.error.map_or(wasm_bindgen::JsValue::NULL, Into::into),
            id.into(),
        ],
    )
    .await?;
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
             cost_micros=CASE WHEN search_requested=1 AND ?5=1 THEN NULL ELSE 0 END,
             cost_estimated=0,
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
