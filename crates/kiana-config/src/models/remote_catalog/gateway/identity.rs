//! Cache identity is derived from the same authenticated request as discovery.
use super::{DiscoveryError, GatewayCatalog, ModelAuth};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sha2::{Digest, Sha256};
use std::fmt::Write;

impl GatewayCatalog {
    // Different tenants at the same gateway can see different model IDs.
    // Scope both fallback data and conditional requests to the actual request
    // identity. Legacy unscoped keys cannot establish ownership.
    pub(super) fn store_key(&self, auth: &ModelAuth) -> Result<String, DiscoveryError> {
        let endpoint = self.endpoint(auth)?;
        let headers = discovery_headers(&self.api, auth)?;
        let mut sorted: Vec<_> = headers.iter().collect();
        sorted.sort_unstable_by_key(|(name, _)| name.as_str());
        let mut hash = Sha256::new();
        let mut add = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        };
        add(self.provider.as_bytes());
        add(self.api.as_bytes());
        add(endpoint.as_str().as_bytes());
        // The key-specific listing must never fall back to the public catalog.
        if self.provider == "openrouter" {
            add(b"models/user");
        }
        for (name, value) in sorted {
            add(name.as_str().as_bytes());
            add(value.as_bytes());
        }
        let mut key = String::from("gateway:v2:");
        for byte in hash.finalize() {
            let _ = write!(key, "{byte:02x}");
        }
        Ok(key)
    }
}

pub(super) fn discovery_headers(api: &str, auth: &ModelAuth) -> Result<HeaderMap, DiscoveryError> {
    use kiana_ai::auth::login::unsupported_subscription;
    if auth
        .api_key
        .as_deref()
        .is_some_and(unsupported_subscription)
        || auth
            .headers
            .iter()
            .flatten()
            .any(|(_, header)| header.as_deref().is_some_and(unsupported_subscription))
    {
        return Err(DiscoveryError::Auth);
    }
    let (key_header, prefix) = match api {
        "anthropic-messages" => ("x-api-key", ""),
        "google-generative-ai" => ("x-goog-api-key", ""),
        _ => ("authorization", "Bearer "),
    };
    let mut headers = HeaderMap::new();
    if api == "anthropic-messages" {
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
    }
    if let Some(key) = auth.api_key.as_ref().filter(|key| !key.is_empty()) {
        let value =
            HeaderValue::from_str(&format!("{prefix}{key}")).map_err(|_| DiscoveryError::Auth)?;
        headers.insert(key_header, value);
    }
    for (name, value) in auth.headers.iter().flatten() {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| DiscoveryError::Auth)?;
        match value {
            Some(value) => {
                let value = HeaderValue::from_str(value).map_err(|_| DiscoveryError::Auth)?;
                headers.insert(name, value);
            }
            None => {
                headers.remove(name);
            }
        }
    }
    Ok(headers)
}
