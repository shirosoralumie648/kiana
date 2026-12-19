//! Uncached, read-only discovery for setting up a provider. Only descriptive
//! fields may enter a draft. A response cannot replace an endpoint or a key.
use super::{
    CatalogMetadata, DiscoveryError, GatewayCatalog, ModelAuth, Value, contains_credential,
    metadata,
};
use kiana_ai::types::ModelCost;
use std::{collections::HashSet, time::Duration};

/// Only models present in the response are offered for selection.
pub struct UpstreamListing {
    /// Inference base after normalization, excluding the models endpoint.
    pub base_url: String,
    pub models: Vec<OfferedModel>,
}

pub struct OfferedModel {
    pub id: String,
    pub chat: bool,
    pub declared: CatalogMetadata,
    pub cost: Option<ModelCost>,
}

/// Probe the address the user just entered. Never consult or update the store.
pub async fn inspect_upstream(
    provider: &str,
    api: &str,
    base_url: &str,
    key: Option<&str>,
    timeout_ms: Option<u64>,
) -> Result<UpstreamListing, DiscoveryError> {
    GatewayCatalog::new(provider, api, true, base_url, timeout_ms)?
        .inspect(key)
        .await
}

impl GatewayCatalog {
    pub(in crate::models) async fn inspect(
        &self,
        key: Option<&str>,
    ) -> Result<UpstreamListing, DiscoveryError> {
        if kiana_core::config::is_offline_mode_enabled() {
            return Err(DiscoveryError::Offline);
        }
        let local = match self.base_url.host() {
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if key.is_some() && self.base_url.scheme() != "https" && !local {
            return Err(DiscoveryError::Endpoint);
        }
        let auth = ModelAuth {
            api_key: key.map(str::to_owned),
            ..Default::default()
        };
        let (rows, _) = tokio::time::timeout(
            Duration::from_millis(self.timeout_ms),
            self.list_rows(&auth, None),
        )
        .await
        .map_err(|_| DiscoveryError::Timeout)??
        .ok_or(DiscoveryError::InvalidCatalog)?;
        let mut seen = HashSet::new();
        let models: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                let id = row
                    .get("id")
                    .or_else(|| row.get("model"))
                    .or_else(|| row.get("name"))?
                    .as_str()?;
                let id = id
                    .strip_prefix("models/")
                    .filter(|_| self.api == "google-generative-ai")
                    .unwrap_or(id);
                if id.trim().is_empty()
                    || id.len() > 512
                    || id.chars().any(char::is_control)
                    || contains_credential(id, &auth)
                    || !seen.insert(id)
                    || row.get("lifecycle").and_then(Value::as_str) == Some("retired")
                {
                    return None;
                }
                let methods = row
                    .get("supportedGenerationMethods")
                    .and_then(Value::as_array);
                let chat = !metadata::explicitly_non_chat(row)
                    && methods.is_none_or(|m| {
                        m.iter()
                            .any(|v| v == "generateContent" || v == "streamGenerateContent")
                    })
                    && !id
                        .to_ascii_lowercase()
                        .split(['.', '-', '/', '_'])
                        .any(|word| {
                            matches!(
                                word,
                                "embedding"
                                    | "embeddings"
                                    | "embed"
                                    | "rerank"
                                    | "whisper"
                                    | "tts"
                                    | "moderation"
                            )
                        });
                Some(OfferedModel {
                    id: id.to_owned(),
                    chat,
                    declared: CatalogMetadata::parse(row),
                    cost: price(row),
                })
            })
            .collect();
        if models.is_empty() && !rows.is_empty() {
            return Err(DiscoveryError::InvalidCatalog);
        }
        Ok(UpstreamListing {
            base_url: self.inference_base_url(&self.api),
            models,
        })
    }
}

fn price(row: &Value) -> Option<ModelCost> {
    let amount = |v: &Value| {
        v.as_f64()
            .or_else(|| v.as_str()?.parse().ok())
            .filter(|n| n.is_finite() && (0.0..=1e9).contains(n))
    };
    let (value, input, output, unit) = if let Some(cost) = row.get("cost") {
        (cost, "input", "output", 1.0)
    } else {
        (row.get("pricing")?, "prompt", "completion", 1_000_000.0)
    };
    Some(ModelCost {
        input: amount(&value[input])? * unit,
        output: amount(&value[output])? * unit,
        cache_read: amount(&value["cacheRead"])
            .or_else(|| amount(&value["input_cache_read"]))
            .unwrap_or_default()
            * unit,
        cache_write: amount(&value["cacheWrite"])
            .or_else(|| amount(&value["input_cache_write"]))
            .unwrap_or_default()
            * unit,
        tiers: None,
    })
}
