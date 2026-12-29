//! The public router authenticates before selecting the account's Durable
//! Object. Browser sessions cannot open a raw executor socket.
mod account;
pub(crate) mod admin;
mod api_keys;
mod auth;
mod backups;
mod capabilities;
mod catalog_feed;
mod console_data;
mod console_preferences;
mod console_wire;
mod db;
mod devices;
mod gateway;
mod http;
mod notices;
mod ops;
mod pairing;
mod push;
mod quota;
mod relay;
mod telemetry;

use self::http::*;
use serde_json::json;
use worker::{Context, Env, Method, Request, Response, event};

#[event(fetch)]
pub async fn fetch(mut request: Request, env: Env, ctx: Context) -> worker::Result<Response> {
    let started = now();
    let category = ops::endpoint(&request.path());
    let public_catalog =
        request.method() == Method::Get && request.path().starts_with(catalog_feed::PREFIX);
    let result = router(&mut request, &env, &ctx).await;
    let mut response = http::finish_response(result, public_catalog)?;
    if category == "health" {
        ops::release_header(&env, &mut response)?;
    }
    ops::observe(category, started, &mut response)?;
    Ok(response)
}

#[event(scheduled)]
pub async fn scheduled(_event: worker::ScheduledEvent, env: Env, _ctx: worker::ScheduleContext) {
    if let Ok(db) = env.d1("DB")
        && telemetry::expire(&db).await.is_err()
    {
        worker::console_error!("Product telemetry retention failed");
    }
    if account::sweep(&env).await.is_err() {
        worker::console_error!("Account reconciliation failed");
    }
    if notices::sweep(&env).await.is_err() {
        worker::console_error!("Notice reconciliation failed");
    }
    if backups::sweep(env).await.is_err() {
        worker::console_error!("Backup reconciliation failed");
    }
}

fn shared(text: &str, mime: &str) -> Api {
    let mut res = Response::ok(text.to_owned())?;
    res.headers_mut()
        .set("Content-Type", &format!("{mime}; charset=utf-8"))?;
    Ok(res)
}

async fn router(req: &mut Request, env: &Env, ctx: &Context) -> Api {
    let origin = public_origin(req, env)?;
    let method = req.method();
    let path = req.path();
    match (&method, path.as_str()) {
        (Method::Get, "/api/health") => return ops::liveness(req, env),
        (Method::Get, ops::READY_PATH) => return ops::readiness(env).await,
        _ => {}
    }
    let db = env.d1("DB")?;
    let url = req.url()?;
    let inference = if method == Method::Post {
        kiana_protocol::hosted::route(&url[url::Position::BeforePath..])
    } else {
        None
    };
    if let Some(grant) = api_keys::lookup(req, &db).await? {
        if let Some(route) = inference {
            return gateway::infer(
                req,
                env,
                ctx,
                gateway::Caller {
                    account: &grant.account,
                    device: None,
                    source: "api_key",
                    api_key_id: Some(&grant.id),
                    web_search_allowed: grant.allow_web_search != 0,
                },
                &origin,
                route,
            )
            .await;
        }
        return match (method, path.as_str(), grant.usage_read) {
            (Method::Get, "/api/usage", 1) => gateway::usage(&db, env, &grant.account).await,
            (Method::Get, "/api/usage/quota", 1) => quota::status(&db, env, &grant.account).await,
            _ => Err(DENIED),
        };
    }
    if let Some(response) = capabilities::public(req, env) {
        return response;
    }
    match (&method, path.as_str()) {
        (Method::Post, "/api/notices/event") => return notices::ingest(req, env, &db).await,
        (Method::Post, "/api/notices/mail-callback") => {
            return notices::callback(req, env, &db).await;
        }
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
    if (path == "/api" || path.starts_with("/api/")) && !capabilities::authorized_path(&path) {
        return Err(NOT_FOUND);
    }
    if method == Method::Post
        && path == "/api/admin/models/probe"
        && admin::doctor_authorized(req, env)?
    {
        return admin::probe(req, &db, env, &origin).await;
    }
    if method == Method::Get
        && inference.is_none()
        && !path.starts_with("/api/")
        && !path.starts_with("/v1/")
        && req
            .headers()
            .get("Accept")?
            .is_some_and(|value| value.contains("text/html"))
    {
        return Ok(shared(include_str!("../web/404.html"), "text/html")?.with_status(404));
    }
    let user = auth::identify(req, &db, &origin, inference.map(|r| r.api))
        .await
        .map_err(|fault| {
            if path.starts_with("/api/admin/") {
                NOT_FOUND
            } else {
                fault
            }
        })?;
    if path == "/api/account/keys" {
        return api_keys::manage(req, &db, env, &user, &origin).await;
    }
    if method == Method::Get && path == "/api/admin/telemetry" {
        return telemetry::read(req, env, &db, &user, &origin).await;
    }
    if path == "/api/notices" || path.starts_with("/api/notices/") {
        return notices::route(req, env, &db, &user, &origin).await;
    }
    if matches!(path.as_str(), "/api/account/export" | "/api/account/delete")
        || path == "/api/account/security"
        || path.starts_with("/api/account/security/")
    {
        return account::route(req, env, &db, &user, &origin).await;
    }
    if path.starts_with("/api/admin/") {
        return admin::route(req, env, &db, &user, &origin).await;
    }
    if user.persistent != 1 && path != "/api/auth/status" {
        return Err(DENIED);
    }
    if let Some(route) = inference {
        return gateway::infer(
            req,
            env,
            ctx,
            gateway::Caller {
                account: &user.account_id,
                device: user.device_id.as_deref(),
                api_key_id: None,
                source: if user.device_id.is_some() {
                    "terminal"
                } else {
                    "browser"
                },
                web_search_allowed: true,
            },
            &origin,
            route,
        )
        .await;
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
    if path == "/api/phone" || path.starts_with("/api/phone/") {
        return relay::phone::public(req, env, &user, &origin).await;
    }
    if path == "/api/backups" || path.starts_with("/api/backups/") {
        return backups::route(req, env, &db, &user).await;
    }
    if method == Method::Get
        && (matches!(
            path.as_str(),
            "/api/usage/history" | "/api/usage/export" | "/api/requests"
        ) || path.starts_with("/api/requests/"))
    {
        console_data::authorize(req, &user, &origin)?;
        return match path.as_str() {
            "/api/usage/history" => console_data::usage(req, &db, &user.account_id).await,
            "/api/usage/export" => console_data::export(req, &db, &user.account_id).await,
            "/api/requests" => console_data::logs(req, &db, &user.account_id).await,
            path => {
                console_data::detail(&db, &user.account_id, &path["/api/requests/".len()..]).await
            }
        };
    }
    match (method, path.as_str()) {
        (Method::Get | Method::Put, "/api/account/preferences") => {
            console_preferences::route(req, &db, &user, &origin).await
        }

        (Method::Get, "/api/usage/quota") => quota::status(&db, env, &user.account_id).await,
        (Method::Put, "/api/usage/quota/soft") => {
            console_data::authorize(req, &user, &origin)?;
            quota::update_soft(req, &db, env, &user.account_id).await
        }
        (Method::Patch, "/api/usage/quota/soft") => {
            console_data::authorize(req, &user, &origin)?;
            quota::patch_soft(req, &db, env, &user.account_id).await
        }
        (Method::Get | Method::Put, "/api/usage/quota/push") => {
            console_data::authorize(req, &user, &origin)?;
            push::quota_push_settings(req, env, &user).await
        }
        (Method::Post, "/api/usage/quota/alert") => {
            console_data::authorize(req, &user, &origin)?;
            push::quota_alert(&db, req, &user).await
        }
        (Method::Get, "/api/usage") => gateway::usage(&db, env, &user.account_id).await,
        (Method::Get, "/api/auth/status") => json(json!(console_wire::AccountStatus {
            account_id: user.account_id,
            device_id: user.device_id,
            expires_at: user.expires_at,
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
        (Method::Get, "/api/devices") => {
            if url
                .query_pairs()
                .any(|(key, value)| key == "history" && value == "1")
            {
                console_data::authorize(req, &user, &origin)?;
                devices::history(env, &db, &user).await
            } else {
                devices::list(env, &db, &user).await
            }
        }
        (Method::Get, path) if path.starts_with("/api/devices/") => {
            console_data::authorize(req, &user, &origin)?;
            devices::detail(env, &db, &user, &path["/api/devices/".len()..]).await
        }
        (Method::Patch, path) if path.starts_with("/api/devices/") => {
            devices::rename(req, env, &db, &user, &path["/api/devices/".len()..]).await
        }
        (Method::Put, "/api/devices/self/executor") => {
            let response = devices::update(req, &db, &user).await?;
            let _ = relay::internal(env, &user, "/pm/devices", None).await;
            Ok(response)
        }
        (Method::Delete, path) if path.starts_with("/api/devices/") => {
            let target = &path["/api/devices/".len()..];
            auth::authorize_revoke(req, &db, &user, target).await?;
            devices::revoke(env, &db, &user, target).await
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
