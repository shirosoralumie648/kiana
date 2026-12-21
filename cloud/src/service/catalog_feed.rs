//! Serve public, immutable metadata separately from accounts, backup objects
//! and the operator's hosted inference allowlist. Clients verify the signature.
use super::http::{Api, Fault, NOT_FOUND};
use crate::domain::digest;
use kiana_json::js_object::stringify;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use worker::{Env, Request, Response};

const UNAVAILABLE: Fault = Fault(503, "catalog_unavailable");
pub(super) const PREFIX: &str = "/api/models/catalog/";
const MANIFEST: &str = "manifest.json";

fn is_digest(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

async fn read(env: &Env, name: &str) -> Api<String> {
    let limit = if name == MANIFEST {
        16 * 1024
    } else if name.strip_suffix(".json").is_some_and(is_digest) {
        4 * 1024 * 1024
    } else {
        return Err(NOT_FOUND);
    };
    let object = env
        .bucket("CATALOG")?
        .get(format!("catalog/v1/{name}"))
        .execute()
        .await?
        .ok_or(NOT_FOUND)?;
    if object.size() == 0 || object.size() > limit {
        return Err(UNAVAILABLE);
    }
    let bytes = object.body().ok_or(UNAVAILABLE)?.bytes().await?;
    if name != MANIFEST {
        let mut expected = String::with_capacity(69);
        for byte in Sha256::digest(&bytes) {
            write!(expected, "{byte:02x}").map_err(|_| UNAVAILABLE)?;
        }
        expected.push_str(".json");
        if name != expected {
            return Err(UNAVAILABLE);
        }
    }
    String::from_utf8(bytes).map_err(|_| UNAVAILABLE)
}

pub(super) async fn serve(req: &Request, env: &Env, name: &str) -> Api {
    let body = read(env, name).await?;
    let tag = format!("\"{}\"", digest(&body));
    let same = req
        .headers()
        .get("If-None-Match")?
        .is_some_and(|h| h.split(',').any(|part| part.trim() == tag));
    let mut response = if same {
        Response::empty()?.with_status(304)
    } else {
        Response::ok(body)?
    };
    let headers = response.headers_mut();
    headers.set("Content-Type", "application/json; charset=utf-8")?;
    headers.set("ETag", &tag)?;
    headers.set(
        "Cache-Control",
        if name == MANIFEST {
            "no-cache"
        } else {
            "public, max-age=31536000, immutable"
        },
    )?;
    Ok(response)
}

/// Compatibility for old, unsigned consumers. Resolve only providers and
/// transports known at build time. Never forward remote headers, changed
/// endpoints or account-specific availability to this listing.
pub(super) async fn legacy(env: &Env, provider: &str, baseline: &str) -> Option<(String, String)> {
    let envelope: Value = serde_json::from_str(&read(env, MANIFEST).await.ok()?).ok()?;
    let payload: Value = serde_json::from_str(envelope["payload"].as_str()?).ok()?;
    if payload["kind"] != "kiana.model-catalog.v1" || payload["schema"] != 1 {
        return None;
    }
    let version = payload["version"].as_i64()?;
    if version <= env!("REFERENCE_MS").parse::<i64>().ok()? {
        return None;
    }
    let date = chrono::DateTime::from_timestamp_millis(version)?
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let id = payload["legacy"][provider]
        .as_str()
        .filter(|s| is_digest(s))?;
    let body = read(env, &format!("{id}.json")).await.ok()?;
    let mut rows: Vec<Value> = serde_json::from_str(&body).ok()?;
    let known: Vec<Value> = serde_json::from_str(baseline).ok()?;
    for row in &mut rows {
        if row["provider"] != provider
            || !known.iter().any(|item| {
                item["api"] == row["api"]
                    && item["baseUrl"] == row["baseUrl"]
                    && item["type"] == row["type"]
            })
        {
            return None;
        }
        row.as_object_mut()?.remove("headers");
    }
    Some((stringify(&Value::Array(rows)), date))
}
