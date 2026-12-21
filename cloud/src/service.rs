//! The public router authenticates before selecting the account's Durable
//! Object. Browser sessions cannot open a raw executor socket.
mod auth;
mod backups;
mod catalog_feed;
mod db;
mod devices;
mod gateway;
mod http;
mod pairing;
mod push;
mod relay;
mod telemetry;

use self::http::*;
use serde_json::json;
use worker::{Context, Env, Method, Request, Response, event};

#[event(fetch)]
pub async fn fetch(mut request: Request, env: Env, ctx: Context) -> worker::Result<Response> {
    let public_catalog =
        request.method() == Method::Get && request.path().starts_with(catalog_feed::PREFIX);
    let result = router(&mut request, &env, &ctx).await;
    http::finish_response(result, public_catalog)
}

fn shared(text: &str, mime: &str) -> Api {
    let mut res = Response::ok(text.to_owned())?;
    res.headers_mut()
        .set("Content-Type", &format!("{mime}; charset=utf-8"))?;
    Ok(res)
}

async fn router(req: &mut Request, env: &Env, ctx: &Context) -> Api {
    let origin = public_origin(req, env)?;
    let db = env.d1("DB")?;
    let method = req.method();
    let path = req.path();
    match (&method, path.as_str()) {
        (Method::Get, "/pm-kit.js") => {
            return shared(
                include_str!("../../crates/kiana-server/src/daemon/desk/desk-kit.js"),
                "text/javascript",
            );
        }
        (Method::Get, "/desk.css") => {
            return shared(
                include_str!("../../crates/kiana-server/src/daemon/desk/desk.css"),
                "text/css",
            );
        }
        (Method::Get, "/api/health") => {
            // No database writes, secret values or provider identifiers.
            let mut report = json!({"ok":true});
            if req.url()?.query() == Some("details=1") {
                report["push"] = json!(push::configuration(env));
            }
            return json(report);
        }
        (Method::Get, "/api/auth/github") => return auth::start(req, env, &db, &origin).await,
        (Method::Get, "/api/auth/github/callback") => {
            return auth::callback(req, env, &db, &origin).await;
        }
        (Method::Post, "/api/auth/device/start") => return pairing::start(req, &db, &origin).await,
        (Method::Post, "/api/auth/device/poll") => return pairing::poll(req, &db).await,
        (Method::Post, "/v1/telemetry/product") => return telemetry::collect(req, &db).await,
        _ => {}
    }
    if method == Method::Get
        && let Some(name) = path.strip_prefix(catalog_feed::PREFIX)
    {
        return catalog_feed::serve(req, env, name).await;
    }
    if method == Method::Get
        && let Some(provider) = path.strip_prefix("/api/models/providers/")
    {
        return gateway::list(req, env, &origin, provider).await;
    }
    let url = req.url()?;
    let inference = if method == Method::Post {
        kiana_protocol::hosted::route(&url[url::Position::BeforePath..])
    } else {
        None
    };
    let user = auth::identify(req, &db, &origin, inference.map(|r| r.api)).await?;
    if user.persistent != 1 && path != "/api/auth/status" {
        return Err(DENIED);
    }
    if let Some(route) = inference {
        return gateway::infer(req, env, ctx, &user.account_id, &origin, route).await;
    }
    if path == "/api/pm" || path.starts_with("/api/pm/") {
        if req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|s| s != user.account_id)
        {
            return Err(DENIED);
        }
        if method == Method::Get && path == "/api/pm/watch" {
            user.browser()?;
            if !is_same_origin(req, &origin)?
                || req.url()?.query().is_some()
                || !req
                    .headers()
                    .get("Upgrade")?
                    .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
            {
                return Err(DENIED);
            }
            let sid = crate::domain::digest(&cookie(req, auth::COOKIE)?.ok_or(UNAUTHORIZED)?);
            return relay::internal(env, &user, "/pm/watch", Some(sid)).await;
        }
        if path == "/api/pm/push" {
            return push::route(req, env, &user).await;
        }
        return relay::pm::public(req, env, &user, ctx, &origin).await;
    }
    if path == "/api/backups" || path.starts_with("/api/backups/") {
        return backups::route(req, env, &db, &user).await;
    }
    match (method, path.as_str()) {
        (Method::Get, "/api/usage") => gateway::usage(&db, env, &user.account_id).await,
        (Method::Get, "/api/auth/status") => json(json!({
            "accountId":user.account_id,"deviceId":user.device_id,"expiresAt":user.expires_at
        })),
        (Method::Post, "/api/auth/logout") => {
            if req
                .headers()
                .get("X-Kiana-Account")?
                .is_some_and(|s| s != user.account_id)
            {
                return Err(DENIED);
            }
            let response = auth::logout(req, &db, &origin, &user).await?;
            if let Some(raw) = cookie(req, auth::COOKIE)? {
                let _ =
                    relay::internal(env, &user, "/pm/logout", Some(crate::domain::digest(&raw)))
                        .await;
            }
            Ok(response)
        }
        (Method::Post, "/api/auth/device/inspect") => pairing::review(req, &db, &user, false).await,
        (Method::Post, "/api/auth/device/decision") => pairing::review(req, &db, &user, true).await,
        (Method::Get, "/api/devices") => devices::list(env, &db, &user).await,
        (Method::Put, "/api/devices/self/executor") => {
            let response = devices::update(req, &db, &user).await?;
            let _ = relay::internal(env, &user, "/pm/devices", None).await;
            Ok(response)
        }
        (Method::Delete, path) if path.starts_with("/api/devices/") => {
            devices::revoke(env, &db, &user, path.trim_start_matches("/api/devices/")).await
        }
        (Method::Get, "/api/mesh/relay") => {
            if user.device_id.is_none()
                || req.headers().has("Origin")?
                || req.url()?.query().is_some()
            {
                return Err(DENIED);
            }
            if !req
                .headers()
                .get("Upgrade")?
                .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
            {
                return Err(Fault(426, "websocket_required"));
            }
            relay::internal(env, &user, "/relay", None).await
        }
        _ => Err(NOT_FOUND),
    }
}
