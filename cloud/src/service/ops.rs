//! Operational signals contain fixed categories and numeric observations.
use std::cell::RefCell;
use std::future::Future;
use std::time::Duration;

use futures::future::{Either, select};
use serde_json::json;
use worker::{Delay, Env, Fetch, Method, Request, Response};

use super::http::{self, Api, Fault, json, now, value};

pub(super) const READY_PATH: &str = "/api/ready";
pub(super) const RELAY_PROBE: &str = "/internal/readiness";
pub(super) const REQUEST_ID: &str = "X-Kiana-Request-Id";

#[derive(Clone, Copy)]
pub(super) enum Dependency {
    Database,
    Upstream,
    Push,
}

pub(super) fn dependency(dep: Dependency, ok: bool) {
    let name = match dep {
        Dependency::Database => "d1",
        Dependency::Upstream => "upstream",
        Dependency::Push => "push",
    };
    worker::console_log!(
        "{}",
        json!({"kind":"ops_dependency","dependency":name,"ok":ok})
    );
}

pub(super) fn relay_connected() {
    worker::console_log!("{}", json!({"kind":"ops_relay_connected"}));
}

pub(super) fn endpoint(path: &str) -> &'static str {
    match path {
        "/api/health" | READY_PATH => "health",
        "/api/mesh/relay" => "relay",
        "/v1/telemetry/product" => "product_telemetry",
        "/v1/chat/completions" | "/v1/responses" | "/v1/messages" => "gateway",
        p if p.starts_with("/v1beta/models/") => "gateway",
        p if p.starts_with("/api/backups") => "backups",
        p if p == "/api/pm" || p.starts_with("/api/pm/") => "pm",
        p if p.starts_with("/api/preferences/") => "preferences",
        p if p.starts_with("/api/auth/") || p.starts_with("/api/devices") => "auth",
        p if p.starts_with("/api/account") || p.starts_with("/api/keys") => "account",
        p if p.starts_with("/api/models/") => "models",
        p if p.starts_with("/api/admin/") => "admin",
        p if p.starts_with("/api/") || p.starts_with("/v1/") => "other_api",
        _ => "asset",
    }
}

pub(super) fn observe(
    category: &'static str,
    started: u64,
    response: &mut Response,
) -> worker::Result<()> {
    let status = response.status_code();
    let request_id = if status >= 400 {
        let id = response
            .headers()
            .get(REQUEST_ID)?
            .filter(|s| valid_id(s))
            .unwrap_or_else(crate::domain::nonce);
        response.headers_mut().set(REQUEST_ID, &id)?;
        Some(id)
    } else {
        None
    };
    if category != "asset" || status >= 500 {
        worker::console_log!(
            "{}",
            json!({"kind":"ops_http","endpoint":category,"status":status,
                  "durationMs":now().saturating_sub(started),"requestId":request_id})
        );
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.len() == 43
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, Copy)]
struct Ready {
    database: bool,
    backups: bool,
    catalog: bool,
    relay: bool,
    upstream: Option<bool>,
}

thread_local! {
    static READY_CACHE: RefCell<(u64, Option<Ready>)> = const { RefCell::new((0, None)) };
}

pub(super) async fn readiness(env: &Env) -> Api {
    let at = now();
    let cached = READY_CACHE.with_borrow_mut(|cache| {
        if at < cache.0 {
            cache
                .1
                .map(Ok)
                .unwrap_or(Err(Fault(429, "readiness_in_progress")))
                .map(Some)
        } else {
            *cache = (at + 60_000, None);
            Ok(None)
        }
    })?;
    let (report, timestamp) = if let Some(report) = cached {
        (
            report,
            READY_CACHE.with_borrow(|cache| cache.0.saturating_sub(60_000)),
        )
    } else {
        let (database, backups, catalog, relay, upstream) = futures::join!(
            bounded(database(env)),
            bounded(bucket(env, "BACKUPS")),
            bounded(bucket(env, "CATALOG")),
            bounded(relay(env)),
            bounded(upstream(env)),
        );
        let report = Ready {
            database: database.unwrap_or(false),
            backups: backups.unwrap_or(false),
            catalog: catalog.unwrap_or(false),
            relay: relay.unwrap_or(false),
            upstream: upstream.unwrap_or(Some(false)),
        };
        dependency(Dependency::Database, report.database);
        READY_CACHE.with_borrow_mut(|cache| cache.1 = Some(report));
        (report, at)
    };
    let ok = report.database
        && report.backups
        && report.catalog
        && report.relay
        && report.upstream != Some(false);
    Ok(json(json!({
        "ok":ok,
        "checkedAt":timestamp,
        "dependencies":{"d1":report.database,"backups":report.backups,"catalog":report.catalog,
                        "relay":report.relay,"upstream":report.upstream}
    }))?
    .with_status(if ok { 200 } else { 503 }))
}

async fn bounded<T>(future: impl Future<Output = T>) -> Option<T> {
    match select(
        std::pin::pin!(future),
        std::pin::pin!(Delay::from(Duration::from_secs(3))),
    )
    .await
    {
        Either::Left((result, _)) => Some(result),
        Either::Right(_) => None,
    }
}

async fn database(env: &Env) -> bool {
    let Ok(db) = env.d1("DB") else {
        return false;
    };
    db.prepare("SELECT EXISTS(SELECT 1 FROM accounts) AS ready")
        .first::<u32>(Some("ready"))
        .await
        .is_ok()
}

async fn bucket(env: &Env, name: &str) -> bool {
    let Ok(bucket) = env.bucket(name) else {
        return false;
    };
    bucket.list().limit(1).execute().await.is_ok()
}

async fn relay(env: &Env) -> bool {
    let Ok(namespace) = env.durable_object("ACCOUNTS") else {
        return false;
    };
    let Ok(stub) = namespace.get_by_name("kiana-readiness-probe") else {
        return false;
    };
    let Ok(req) = Request::new(
        &format!("https://account.internal{RELAY_PROBE}"),
        Method::Get,
    ) else {
        return false;
    };
    stub.fetch_with_request(req)
        .await
        .is_ok_and(|r| r.status_code() == 204)
}

async fn upstream(env: &Env) -> Option<bool> {
    let raw = value(env, "KIANA_UPSTREAM_READINESS_URL")?;
    let Ok(url) = url::Url::parse(&raw) else {
        return Some(false);
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Some(false);
    }
    let mut init = worker::RequestInit::new();
    init.with_method(Method::Get)
        .with_redirect(worker::RequestRedirect::Manual);
    let Ok(req) = Request::new_with_init(&raw, &init) else {
        return Some(false);
    };
    Some(
        Fetch::Request(req)
            .send()
            .await
            .is_ok_and(|r| (200..300).contains(&r.status_code())),
    )
}

pub(super) fn liveness(req: &Request, env: &Env) -> Api {
    let mut report = json!({"ok":true});
    if req.url()?.query() == Some("details=1") {
        report["push"] = json!(super::push::configuration(env));
    }
    http::json(report)
}

pub(super) fn release_header(env: &Env, response: &mut Response) -> worker::Result<()> {
    if let Some(release) = value(env, "KIANA_RELEASE_REVISION")
        .filter(|release| release.len() == 40 && release.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        response.headers_mut().set("X-Kiana-Release", &release)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_dimensions_do_not_include_path_parameters() {
        for path in [
            "/api/backups/secret",
            "/api/pm/tickets/secret",
            "/api/unknown/secret",
            "/secret",
        ] {
            assert!(!endpoint(path).contains("secret"));
        }
        assert_eq!(endpoint("/api/pm/tickets/secret"), "pm");
        assert!(valid_id(&"a".repeat(43)));
        assert!(!valid_id(&"AccountId=/".repeat(4)));
    }
}
