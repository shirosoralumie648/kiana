use std::sync::Arc;

use kiana_ext_api::ExtensionCapabilities;
use reqwest::redirect::Policy;
use url::Url;

use super::MAX_HOST_BYTES;
use crate::loader::js_host::network::client_builder;

pub(super) fn client(capabilities: Arc<ExtensionCapabilities>) -> reqwest::Result<reqwest::Client> {
    client_builder(capabilities, false)
        .redirect(Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .build()
}

pub(super) fn parse_target(target: &str) -> wasmtime::Result<Url> {
    let url =
        Url::parse(target).map_err(|_| wasmtime::format_err!("invalid WASM plugin HTTP URL"))?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        wasmtime::bail!("WASM plugin HTTP expects an HTTP(S) URL without credentials");
    }
    Ok(url)
}

pub(super) async fn get(client: &reqwest::Client, url: Url) -> wasmtime::Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| wasmtime::format_err!("WASM plugin HTTP request failed"))?;
    if !response.status().is_success() {
        wasmtime::bail!("WASM plugin HTTP returned status {}", response.status());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| wasmtime::format_err!("WASM plugin HTTP body failed"))?
    {
        if chunk.len() > MAX_HOST_BYTES - bytes.len() {
            wasmtime::bail!("WASM plugin HTTP response exceeds 1 MiB");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
