//! The public router authenticates before selecting the account's Durable
//! Object. Browser sessions cannot open a raw executor socket.
mod auth;
mod backups;
mod db;
mod devices;
mod gateway;
mod http;
mod pairing;
mod relay;
mod telemetry;

use self::http::*;
use serde_json::json;
use worker::{Context, Env, Method, Request, Response, event};

#[event(fetch)]
pub async fn fetch(mut request: Request, env: Env, ctx: Context) -> worker::Result<Response> {
    finish(router(&mut request, &env, &ctx).await)
}

async fn router(req: &mut Request, env: &Env, ctx: &Context) -> Api {
    let origin = public_origin(req, env)?;
    let db = env.d1("DB")?;
    let method = req.method();
    let path = req.path();
    match (&method, path.as_str()) {
        (Method::Get, "/api/health") => return json(json!({"ok":true})),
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
        && let Some(provider) = path.strip_prefix("/api/models/providers/")
    {
        return gateway::list(req, env, &origin, provider);
    }
    let user = auth::identify(req, &db, &origin).await?;
    if user.persistent != 1 && path != "/api/auth/status" {
        return Err(DENIED);
    }
    if path == "/api/pm" || path.starts_with("/api/pm/") {
        return relay::pm::public(req, env, &user, ctx, &origin).await;
    }
    if path == "/api/backups" || path.starts_with("/api/backups/") {
        return backups::route(req, env, &db, &user).await;
    }
    match (method, path.as_str()) {
        (Method::Get, "/api/usage") => gateway::usage(&db, env, &user.account_id).await,
        (Method::Post, "/v1/chat/completions") => {
            gateway::infer(
                req,
                env,
                ctx,
                &user.account_id,
                &origin,
                crate::catalog::OPENAI,
            )
            .await
        }
        (Method::Post, "/v1/messages") => {
            gateway::infer(
                req,
                env,
                ctx,
                &user.account_id,
                &origin,
                crate::catalog::MESSAGES,
            )
            .await
        }
        (Method::Get, "/api/auth/status") => json(json!({
            "accountId":user.account_id,"deviceId":user.device_id,"expiresAt":user.expires_at
        })),
        (Method::Post, "/api/auth/logout") => auth::logout(req, &db, &origin, &user).await,
        (Method::Post, "/api/auth/device/inspect") => pairing::review(req, &db, &user, false).await,
        (Method::Post, "/api/auth/device/decision") => pairing::review(req, &db, &user, true).await,
        (Method::Get, "/api/devices") => devices::list(env, &db, &user).await,
        (Method::Put, "/api/devices/self/executor") => devices::update(req, &db, &user).await,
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
