//! Admin-managed hosted models: merge them into the deployment catalog and
//! probe upstream reachability without exposing credentials or upstream text.
use super::*;
use crate::catalog::{self, Model};
use futures::StreamExt;
use kiana_json::js_object::stringify as js_stringify;
use kiana_protocol::hosted::{GEMINI, MESSAGES, RESPONSES};
use std::time::Duration;
use worker::{Delay, Fetch, RequestInit, RequestRedirect, Response};

const PROBE_TIMEOUT_MS: u64 = 15_000;
const PROBE_BODY_BYTES: usize = 64 * 1024;

fn local(origin: &str) -> bool {
    url::Url::parse(origin).is_ok_and(|url| crate::domain::loopback(&url))
}

pub(super) fn configured(env: &Env, origin: &str, hosted: &[Model]) -> Api<Vec<Model>> {
    let local = local(origin);
    let mut models = catalog::parse(
        &value(env, "MODEL_CATALOG").unwrap_or_else(|| "[]".into()),
        local,
    )
    .ok_or(Fault(503, "models_not_configured"))?;
    if hosted.is_empty() {
        return Ok(models);
    }
    models.extend(hosted.iter().cloned());
    catalog::parse(&kiana_json::stringify_native(&json!(models)), local).ok_or(INVALID)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    model: String,
}

pub(in crate::service) async fn probe(
    req: &mut Request,
    db: &D1Database,
    env: &Env,
    origin: &str,
) -> Api {
    let probe: Probe = body(req, 4096).await?;
    let model = super::settings::active_models(db, env, origin)
        .await?
        .into_iter()
        .find(|model| model.id == probe.model)
        .ok_or(Fault(409, "pm_model_not_available"))?;
    if !model.can_plan() {
        return json(verdict(&model.id, false, "not_planning", None));
    }
    let Some(secret) = secret_value(env, origin, &model) else {
        return json(verdict(&model.id, false, "secret_missing", None));
    };
    json(probe_upstream(&model, &secret).await)
}

fn secret_value(env: &Env, origin: &str, model: &Model) -> Option<String> {
    env.secret(&model.secret)
        .ok()
        .map(|secret| secret.to_string())
        .or_else(|| {
            if local(origin) {
                value(env, &model.secret)
            } else {
                None
            }
        })
        .filter(|secret| !secret.trim().is_empty())
}

fn probe_body(api: &str, id: &str) -> Value {
    match api {
        MESSAGES => {
            json!({"model":id,"max_tokens":1,"messages":[{"role":"user","content":"ping"}]})
        }
        RESPONSES => json!({"model":id,"input":"ping","max_output_tokens":1}),
        GEMINI => {
            json!({"contents":[{"parts":[{"text":"ping"}]}],"generationConfig":{"maxOutputTokens":1}})
        }
        _ => json!({"model":id,"messages":[{"role":"user","content":"ping"}],"max_tokens":1}),
    }
}

fn probe_field(api: &str) -> &'static str {
    match api {
        MESSAGES => "content",
        RESPONSES => "output",
        GEMINI => "candidates",
        _ => "choices",
    }
}

fn verdict(model: &str, ok: bool, reason: &str, status: Option<u16>) -> Value {
    let mut out = json!({"ok":ok,"model":model,"reason":reason});
    if let Some(status) = status {
        out["status"] = json!(status);
    }
    out
}

fn set_headers(upstream: &mut Request, api: &str, secret: &str) -> bool {
    let Ok(headers) = upstream.headers_mut() else {
        return false;
    };
    if headers.set("Accept", "application/json").is_err()
        || headers.set("Content-Type", "application/json").is_err()
    {
        return false;
    }
    if api == MESSAGES {
        headers.set("x-api-key", secret).is_ok()
            && headers.set("anthropic-version", "2023-06-01").is_ok()
    } else if api == GEMINI {
        headers.set("x-goog-api-key", secret).is_ok()
    } else {
        headers
            .set("Authorization", &format!("Bearer {secret}"))
            .is_ok()
    }
}

async fn deadline<T>(future: impl Future<Output = T>, timeout_ms: u64) -> Option<T> {
    match futures::future::select(
        std::pin::pin!(future),
        std::pin::pin!(Delay::from(Duration::from_millis(timeout_ms))),
    )
    .await
    {
        futures::future::Either::Left((output, _)) => Some(output),
        futures::future::Either::Right(_) => None,
    }
}

async fn read_body(response: &mut Response) -> Vec<u8> {
    let mut out = Vec::new();
    let Ok(mut stream) = response.stream() else {
        return out;
    };
    while let Some(part) = stream.next().await {
        let Ok(part) = part else { break };
        if out.len() + part.len() > PROBE_BODY_BYTES {
            break;
        }
        out.extend_from_slice(&part);
    }
    out
}

async fn probe_roundtrip(upstream: Request) -> Option<(u16, Vec<u8>)> {
    let mut response = Fetch::Request(upstream).send().await.ok()?;
    let status = response.status_code();
    let body = if status == 200 {
        read_body(&mut response).await
    } else {
        Vec::new()
    };
    Some((status, body))
}

async fn probe_upstream(model: &Model, secret: &str) -> Value {
    let payload = probe_body(&model.api, &model.id);
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_redirect(RequestRedirect::Manual)
        .with_body(Some(js_stringify(&payload).into()));
    let Ok(mut upstream) = Request::new_with_init(&model.endpoint, &init) else {
        return verdict(&model.id, false, "connection", None);
    };
    if !set_headers(&mut upstream, &model.api, secret) {
        return verdict(&model.id, false, "connection", None);
    }
    // 发送请求与读取响应体共用一个 deadline：响应头回来得早、响应体慢也一样按时超时。
    let Some(roundtrip) = deadline(probe_roundtrip(upstream), PROBE_TIMEOUT_MS).await else {
        return verdict(&model.id, false, "timeout", None);
    };
    let Some((status, body)) = roundtrip else {
        return verdict(&model.id, false, "connection", None);
    };
    if status != 200 {
        let reason = match status {
            401 | 403 => "secret_rejected",
            429 => "rate_limited",
            400 | 404 | 422 => "protocol_rejected",
            408 | 504 => "timeout",
            500..=599 => "upstream_server",
            _ => "upstream_response",
        };
        return verdict(&model.id, false, reason, Some(status));
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return verdict(&model.id, false, "protocol_response", None),
    };
    if parsed[probe_field(&model.api)].is_array() {
        verdict(&model.id, true, "ok", None)
    } else {
        verdict(&model.id, false, "protocol_response", None)
    }
}
