//! Public, deployment-local compatibility contract. No account data.
use super::http::*;
use serde_json::json;
use worker::{Env, Method, Request, Response};

fn release(env: &Env) -> Option<String> {
    value(env, "PUBLIC_LATEST_VERSION").filter(|version| {
        version.len() <= 64
            && version.split('.').count() >= 3
            && version.starts_with(|ch: char| ch.is_ascii_digit())
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
    })
}

fn metadata_port(env: &Env) -> Option<u16> {
    value(env, "MCP_CIMD_LOOPBACK_PORT")?
        .parse::<u16>()
        .ok()
        .filter(|port| *port >= 1024)
}

fn metadata(path: &str, origin: &str, port: u16) -> Api {
    let callback = if path == "/oauth/client.json" {
        "/callback".to_owned()
    } else {
        let id = path
            .strip_prefix("/oauth/")
            .and_then(|path| path.strip_suffix("/client.json"))
            .filter(|id| {
                id.len() == 12
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
            })
            .ok_or(NOT_FOUND)?;
        format!("/callback/{id}")
    };
    json(json!({
        "client_id":format!("{origin}{path}"),
        "client_name":"Kiana",
        "redirect_uris":[format!("http://127.0.0.1:{port}{callback}")],
        "token_endpoint_auth_method":"none",
        "response_types":["code"],"grant_types":["authorization_code","refresh_token"]
    }))
}

pub(super) fn public(req: &Request, env: &Env) -> Option<Api> {
    let path = req.path();
    if req.method() == Method::Get && path == "/api/capabilities" {
        return Some(json(json!({
            "schema":1,"installTelemetry":"product","legacyInstall":false,
            "versionCheck":release(env).is_some(),"managedUpdates":false,
            "mcpClientMetadata":metadata_port(env).is_some(),"sessionViewer":false,"accountSecurity":true,
            "noticeCenter":true,
        })));
    }
    if req.method() == Method::Get && path == "/api/report-install" {
        // Legacy binaries can stamp successful delivery. Only product
        // telemetry contributes install counts; this endpoint retains nothing.
        return Some(
            Response::empty()
                .map(|r| r.with_status(204))
                .map_err(Into::into),
        );
    }
    if req.method() == Method::Get && path == "/api/latest-version" {
        return Some(
            release(env)
                .ok_or(NOT_FOUND)
                .and_then(|version| json(json!({"version": version}))),
        );
    }
    if req.method() == Method::Get && (path == "/oauth/client.json" || path.starts_with("/oauth/"))
    {
        return Some(
            metadata_port(env)
                .ok_or(NOT_FOUND)
                .and_then(|port| metadata(&path, &public_origin(req, env)?, port)),
        );
    }
    None
}

pub(super) fn authorized_path(path: &str) -> bool {
    matches!(
        path,
        "/api/account/preferences"
            | "/api/account/keys"
            | "/api/account/security"
            | "/api/account/security/renew"
            | "/api/account/security/revoke"
            | "/api/account/export"
            | "/api/account/delete"
            | "/api/notices"
            | "/api/notices/settings"
            | "/api/notices/read"
            | "/api/notices/emails"
            | "/api/notices/emails/verify"
            | "/api/notices/emails/resend"
            | "/api/notices/wake"
            | "/api/usage"
            | "/api/usage/history"
            | "/api/usage/export"
            | "/api/usage/quota"
            | "/api/usage/quota/soft"
            | "/api/usage/quota/push"
            | "/api/usage/quota/alert"
            | "/api/auth/status"
            | "/api/auth/logout"
            | "/api/auth/device/inspect"
            | "/api/auth/device/decision"
            | "/api/devices"
            | "/api/mesh/relay"
            | "/api/pm"
            | "/api/pm/handoff"
            | "/api/pm/watch"
            | "/api/pm/reminders"
            | "/api/pm/push"
            | "/api/pm/history"
            | "/api/pm/history/export"
            | "/api/pm/history/clear"
            | "/api/pm/plan/stop"
            | "/api/pm/grant"
            | "/api/pm/redeem"
            | "/api/phone/pair/start"
            | "/api/phone/pair/claim"
            | "/api/phone/pair/revoke"
            | "/api/phone/send"
            | "/api/backups"
            | "/api/backups/manage"
            | "/api/requests"
    ) || [
        "/api/pm/tickets/",
        "/api/phone/relay/",
        "/api/phone/watch/",
        "/api/backups/",
        "/api/devices/",
        "/api/requests/",
        "/api/admin/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}
