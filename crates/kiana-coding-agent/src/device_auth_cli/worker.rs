//! HTTP and CLI entry point for the Worker device pairing exchange.

use std::time::Duration;

use kiana_core::config::get_api_base_url;
use reqwest::{Client, header};
use tokio_util::bytes::Bytes;
use url::{Host, Url};

use super::{BODY_LIMIT, DeviceAuthResponse, INVALID, with_device_session};
use crate::cli::setup::Output;

async fn request(
    client: &Client,
    base: &str,
    path: &str,
    body: Bytes,
) -> Result<DeviceAuthResponse, &'static str> {
    let failed = "Device authorization HTTP request failed";
    let mut reply = client
        .post(format!("{base}{path}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|_| failed)?;
    let status = reply.status().as_u16();
    let retry_after = reply
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok());
    let mut response = DeviceAuthResponse::new(status, retry_after, Vec::with_capacity(BODY_LIMIT));
    while let Some(chunk) = reply.chunk().await.map_err(|_| failed)? {
        if response.body.0.len().saturating_add(chunk.len()) > BODY_LIMIT {
            return Err(INVALID);
        }
        response.body.0.extend_from_slice(&chunk);
    }
    Ok(response)
}

fn endpoint() -> Result<String, &'static str> {
    let base =
        get_api_base_url().ok_or("Set KIANA_API_BASE_URL to the device authorization Worker")?;
    let uri = Url::parse(&base).map_err(|_| "Invalid KIANA_API_BASE_URL")?;
    let loopback = match uri.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(uri.scheme() == "https" || (uri.scheme() == "http" && loopback))
        || !uri.has_host()
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(
            "Device authorization requires an HTTPS Worker URL or a literal HTTP loopback URL",
        );
    }
    Ok(base)
}

async fn run_online(output: &Output) -> Result<(), &'static str> {
    let base = endpoint()?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "Could not initialize device authorization HTTP client")?;
    with_device_session(
        output,
        async |path, body| request(&client, &base, path, body).await,
        async |_| {
            output.write_line_stderr(
                "Device-code preview: authorization succeeded. This command ends the temporary session and discards its credential.",
            );
        },
    )
    .await
}

pub(crate) async fn run(args: &[String], ephemeral: bool, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout("Usage: kiana auth device-code [--ephemeral] [--offline]\n       kiana login --ephemeral --device-code\n\nPreview temporary device pairing through KIANA_API_BASE_URL. The credential stays in memory for this command and is discarded when it ends.");
        return 0;
    }
    let offline = kiana_core::config::offline_override_enabled()
        || std::env::var("KIANA_OFFLINE").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
    let result = if args
        .iter()
        .any(|arg| !matches!(arg.as_str(), "--ephemeral" | "--offline"))
    {
        Err("Unknown device authorization option")
    } else if !ephemeral {
        Err("Device code login requires --ephemeral")
    } else if offline || args.iter().any(|arg| arg == "--offline") {
        Err("Device authorization is unavailable in offline mode")
    } else {
        tokio::select! {
            result = run_online(output) => result,
            Ok(()) = tokio::signal::ctrl_c() => Err("Device authorization cancelled"),
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}
