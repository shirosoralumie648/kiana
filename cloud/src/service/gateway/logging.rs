use std::time::Duration;

use futures::{StreamExt, channel::oneshot, future::Either};
use serde_json::json;
use worker::{ByteStream, Context, D1Database, Delay, Response};

use super::{DAY, Meter, Model};
use crate::service::db::{ms, run};
use crate::service::http::{Api, now};

pub(super) const TIMEOUT_MS: u64 = 120_000;
pub(super) const HEADER: &str = "X-Kiana-Request-Id";

struct End {
    meter: Meter,
    first: Option<u64>,
    elapsed: u64,
    status: u16,
    finish: &'static str,
    error: Option<&'static str>,
}

struct BodyMeter {
    meter: Meter,
    started: u64,
    stream: bool,
    first: Option<u64>,
    complete: Option<oneshot::Sender<End>>,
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
        });
    }
}

impl Drop for BodyMeter {
    fn drop(&mut self) {
        self.finish(499, "client_disconnected", Some("client_disconnected"));
    }
}

pub(super) async fn deadline<T>(future: impl Future<Output = T>, started: u64) -> Option<T> {
    let remaining = TIMEOUT_MS.saturating_sub(now().saturating_sub(started));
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
}

pub(super) fn outgoing(
    request: RequestLog<'_>,
    model: Model,
    body: ByteStream,
    sse: bool,
    mime: &str,
) -> Api {
    let RequestLog {
        ctx,
        db,
        id,
        started,
    } = request;
    let (complete, result) = oneshot::channel();
    let state = BodyMeter {
        meter: Meter::default(),
        started,
        stream: sse,
        first: None,
        complete: Some(complete),
    };
    let stream = futures::stream::unfold(Some((body, state)), |value| async move {
        let (mut body, mut state) = value?;
        match deadline(body.next(), state.started).await {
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
    run(db, "UPDATE model_requests SET status=?, input_tokens=?, output_tokens=?, cache_read_tokens=?,
        cache_write_tokens=?, reasoning_tokens=?, cost_micros=?, first_output_ms=?, elapsed_ms=?, finish=?, error_class=?
        WHERE id=? AND finish IS NULL", &[
            u32::from(end.status).into(), nullable(input), nullable(output),
            nullable(input.map(|_| u64::from(end.meter.cache_read))),
            nullable(input.map(|_| u64::from(end.meter.cache_write))),
            nullable(output.map(|_| u64::from(end.meter.reasoning))),
            nullable((end.status == 200).then(|| end.meter.cost_micros(model)).flatten()), nullable(end.first), ms(end.elapsed),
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
    let response = crate::service::http::finish(Err(fault))?;
    finish_failure(request, status, finish, kind, response)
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
    finish_failure(request, 429, "rejected", window.name, response)
}

fn finish_failure(
    request: RequestLog<'_>,
    status: u16,
    finish: &'static str,
    kind: &'static str,
    mut response: Response,
) -> Api {
    let RequestLog {
        ctx,
        db,
        id,
        started,
    } = request;
    let elapsed = now().saturating_sub(started);
    response.headers_mut().set(HEADER, &id)?;
    ctx.wait_until(async move {
        let _ = run(
            &db,
            "UPDATE model_requests SET status=?, elapsed_ms=?, finish=?, error_class=?
            WHERE id=? AND finish IS NULL",
            &[
                u32::from(status).into(),
                ms(elapsed),
                finish.into(),
                kind.into(),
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
    kiana_json::stringify_native(&json!(model.cost))
}
