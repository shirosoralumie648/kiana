//! Bounded input and fail-closed errors for the public HTTP surface.
//! A D1, upstream or object-store error can contain account data. It never
//! becomes a public error body or an event log.
use futures::StreamExt;
use kiana_json::js_object::stringify;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use url::Url;
use worker::{Env, Request, Response};

use crate::domain::loopback;

pub type Api<T = Response> = Result<T, Fault>;
#[derive(Debug, Clone, Copy)]
pub struct Fault(pub u16, pub &'static str);

impl From<worker::Error> for Fault {
    fn from(_: worker::Error) -> Self {
        Fault(503, "service_unavailable")
    }
}

impl From<serde_json::Error> for Fault {
    fn from(_: serde_json::Error) -> Self {
        INVALID
    }
}

pub const INVALID: Fault = Fault(400, "invalid_request");
pub const UNAUTHORIZED: Fault = Fault(401, "login_required");
pub const DENIED: Fault = Fault(403, "forbidden");
pub const NOT_FOUND: Fault = Fault(404, "not_found");
pub const EXPIRED: Fault = Fault(410, "expired_or_already_used");
pub const LIMIT: Fault = Fault(429, "rate_limited");

pub fn now() -> u64 {
    js_sys::Date::now() as u64
}

pub fn value(env: &Env, key: &str) -> Option<String> {
    env.var(key)
        .ok()
        .map(|v| v.to_string())
        .filter(|v| !v.is_empty())
}

pub(super) fn valid_local_github_origin(origin: &str) -> bool {
    Url::parse(origin).is_ok_and(|url| {
        loopback(&url) && url.scheme() == "http" && url.origin().ascii_serialization() == origin
    })
}

pub(super) fn localhost_fixture_request(url: &Url, configured: Option<&str>) -> bool {
    configured.is_none() && url.scheme() == "http" && url.host_str() == Some("localhost")
}

fn allowed_public_origin(url: &Url, configured: Option<&str>, local_github: Option<&str>) -> bool {
    match configured {
        Some(trusted) => {
            trusted.trim_end_matches('/') == url.origin().ascii_serialization()
                && (url.scheme() == "https" || loopback(url))
        }
        None => {
            loopback(url)
                || (localhost_fixture_request(url, configured)
                    && local_github.is_some_and(valid_local_github_origin))
        }
    }
}

pub fn public_origin(req: &Request, env: &Env) -> Api<String> {
    let url = req.url()?;
    if allowed_public_origin(
        &url,
        value(env, "PUBLIC_ORIGIN").as_deref(),
        value(env, "LOCAL_GITHUB_ORIGIN").as_deref(),
    ) {
        Ok(url.origin().ascii_serialization())
    } else {
        Err(Fault(403, "unrecognized_origin"))
    }
}

pub fn is_same_origin(req: &Request, origin: &str) -> Api<bool> {
    Ok(req.headers().get("Origin")?.as_deref() == Some(origin)
        && req
            .headers()
            .get("Sec-Fetch-Site")?
            .is_none_or(|s| s == "same-origin"))
}

pub fn cookie(req: &Request, name: &str) -> Api<Option<String>> {
    let header = req.headers().get("Cookie")?.unwrap_or_default();
    Ok(header
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, v)| v.to_owned()))
}

pub fn set_cookie(
    response: &mut Response,
    origin: &str,
    key: &str,
    value: &str,
    ttl: u64,
) -> Api<()> {
    let secure = if origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    response.headers_mut().append(
        "Set-Cookie",
        &format!("{key}={value}; Path=/; Max-Age={ttl}; HttpOnly; SameSite=Lax{secure}"),
    )?;
    Ok(())
}

pub fn redirect(location: &str) -> Api {
    // Build an owned response so that callers can add their session cookie.
    let mut response = Response::empty()?.with_status(303);
    response.headers_mut().set("Location", location)?;
    Ok(response)
}

pub fn json(body: Value) -> Api {
    let mut response = Response::ok(stringify(&body))?;
    response
        .headers_mut()
        .set("Content-Type", "application/json; charset=utf-8")?;
    Ok(response)
}

pub fn finish(result: Api) -> worker::Result<Response> {
    finish_response(result, false)
}

pub(super) fn finish_response(result: Api, public_catalog: bool) -> worker::Result<Response> {
    let mut response = match result {
        Ok(r) => r,
        Err(Fault(429, "kiana_daily_limit")) => {
            let mut reply = json(json!({"error":{"type":"insufficient_quota","code":"kiana_daily_limit",
                "message":"Kiana 托管模型今日请求额度已用完，请稍后再试或用 /model 改用自己的上游。"}}))
                .map_err(|_|worker::Error::RustError("response failure".into()))?.with_status(429);
            // The CLI keeps only validated headers for hosted failures.
            reply.headers_mut().set("X-Kiana-Quota-Notice", "daily")?;
            let reset = (now() / 86_400_000 + 1) * 86_400_000;
            reply
                .headers_mut()
                .set("X-Kiana-Quota-Reset-At", &reset.to_string())?;
            reply
        }
        Err(Fault(413, "payload_too_large")) => json(json!({"error":"payload_too_large",
                "message":"请求内容超过大小上限，请压缩对话或减少附带内容后再试。"}))
        .map_err(|_| worker::Error::RustError("response failure".into()))?
        .with_status(413),
        Err(Fault(
            status,
            code @ ("web_search_unavailable"
            | "web_search_disabled"
            | "web_search_user_disabled"
            | "web_search_not_allowed"
            | "web_search_tool_denied"),
        )) => {
            let message = match code {
                "web_search_unavailable" => "这个模型不能联网搜索，或者还没有填写搜索价格。",
                "web_search_disabled" => "管理员没有为这个模型开启联网搜索。",
                "web_search_user_disabled" => "你已在账号设置里关闭了联网搜索。",
                "web_search_not_allowed" => "这个接口密钥没有开启联网搜索。",
                _ => {
                    "请求里包含不支持的联网工具或参数，只允许联网搜索及其次数上限、网站名单和大致地区。"
                }
            };
            let mut r = json(json!({"error":code,"message":message}))
                .map_err(|_| worker::Error::RustError("response failure".into()))?
                .with_status(status);
            if status == 429 {
                r.headers_mut().set("Retry-After", "2")?;
            }
            r
        }
        Err(Fault(status, code)) => {
            let mut r = json(json!({"error":code}))
                .map_err(|_| worker::Error::RustError("response failure".into()))?
                .with_status(status);
            if status == 429 {
                r.headers_mut().set("Retry-After", "2")?;
            }
            r
        }
    };
    if response.status_code() != 101 {
        // Only the public feed can choose a cache policy. Never forward
        // upstream cache directives on private or account-bound responses.
        let cacheable = public_catalog && matches!(response.status_code(), 200 | 304);
        let headers = response.headers_mut();
        if !cacheable {
            headers.set("Cache-Control", "no-store")?;
        }
        headers.set("Referrer-Policy", "no-referrer")?;
        headers.set("X-Content-Type-Options", "nosniff")?;
        headers.set("X-Frame-Options", "DENY")?;
        headers.set(
            "Content-Security-Policy",
            "default-src 'none'; frame-ancestors 'none'",
        )?;
    }
    Ok(response)
}

pub async fn bytes(req: &mut Request, max: usize) -> Api<Vec<u8>> {
    if req
        .headers()
        .get("Content-Length")?
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|n| n > max as u64)
    {
        return Err(Fault(413, "payload_too_large"));
    }
    let mut body = Vec::new();
    let mut stream = req.stream().map_err(|_| INVALID)?;
    while let Some(part) = stream.next().await {
        let part = part.map_err(|_| INVALID)?;
        if body.len().saturating_add(part.len()) > max {
            return Err(Fault(413, "payload_too_large"));
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}

pub async fn body<T: DeserializeOwned>(req: &mut Request, max: usize) -> Api<T> {
    if !req.headers().get("Content-Type")?.is_some_and(|s| {
        s.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    }) {
        return Err(Fault(415, "json_required"));
    }
    Ok(serde_json::from_slice(&bytes(req, max).await?)?)
}

pub fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find_map(|(k, v)| (k == key).then(|| v.into_owned()))
}

#[cfg(test)]
mod tests {
    use super::allowed_public_origin;
    use url::Url;

    #[test]
    fn localhost_requires_a_numeric_loopback_github_fixture_and_no_public_origin() {
        let fixture = Some("http://127.0.0.1:3000");
        let allowed = |request, configured, issuer| {
            allowed_public_origin(&Url::parse(request).unwrap(), configured, issuer)
        };
        assert!(allowed(
            "http://localhost:8787/api/auth/github",
            None,
            fixture
        ));
        assert!(allowed(
            "http://localhost:8787/api/auth/github/callback",
            None,
            fixture
        ));
        assert!(allowed("http://127.0.0.1:8787/pm", None, None));
        for request in [
            "https://localhost:8787/pm",
            "http://foo.localhost:8787/pm",
            "http://localhost.:8787/pm",
            "http://localhost.example.com:8787/pm",
        ] {
            assert!(!allowed(request, None, fixture), "{request}");
        }
        for issuer in [
            None,
            Some("broken"),
            Some("http://localhost:3000"),
            Some("http://example.com:3000"),
            Some("https://127.0.0.1:3000"),
            Some("http://127.0.0.1:3000/path"),
        ] {
            assert!(
                !allowed("http://localhost:8787/pm", None, issuer),
                "{issuer:?}"
            );
        }
        for configured in [
            Some("https://service.example.com"),
            Some("http://localhost:8787"),
        ] {
            assert!(!allowed("http://localhost:8787/pm", configured, fixture));
        }
        assert!(allowed(
            "https://service.example.com/pm",
            Some("https://service.example.com/"),
            fixture
        ));
    }
}
