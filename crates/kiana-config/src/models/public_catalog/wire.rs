//! Only metadata crosses this boundary. No URLs, auth, routing, headers,
//! permission settings or arbitrary compatibility objects are accepted.
use super::{BAD_FORMAT, CatalogResult, MAX_SNAPSHOT, sha};
use ed25519_dalek::{Signature, VerifyingKey};
use kiana_ai::types::{ModelCost, ModelInputModality, ModelThinkingLevel};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
    pub payload: String,
    pub signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    kind: String,
    schema: u8,
    pub version: i64,
    pub sha256: String,
    pub bytes: usize,
    legacy: HashMap<String, String>,
}

fn provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Manifest {
    /// Equal versions are never updates. The signed projection can still
    /// supply provenance for an exact, build-pinned copy of our own data.
    pub(super) fn matches_builtin(&self, builtin: i64) -> bool {
        self.version == builtin
            && self.sha256 == kiana_ai::providers::catalog::BUILTIN_SNAPSHOT_HASH
    }
}

impl Envelope {
    pub(super) fn verify(&self, key: &VerifyingKey) -> CatalogResult<Manifest> {
        let bad = "模型目录签名无效";
        let mut signature = [0u8; 64];
        hex::decode_to_slice(&self.signature, &mut signature).map_err(|_| bad)?;
        key.verify_strict(self.payload.as_bytes(), &Signature::from_bytes(&signature))
            .map_err(|_| bad)?;
        let stamp: Manifest = serde_json::from_str(&self.payload).map_err(|_| BAD_FORMAT)?;
        if stamp.schema != 1
            || stamp.kind != "kiana.model-catalog.v1"
            || !digest(&stamp.sha256)
            || !(1..=MAX_SNAPSHOT).contains(&stamp.bytes)
            || stamp.version <= 0
            || stamp.legacy.len() > 128
            || !stamp
                .legacy
                .iter()
                .all(|(id, hash)| provider_id(id) && digest(hash))
        {
            return Err(BAD_FORMAT);
        }
        Ok(stamp)
    }
}

/// Last modification of one field, including the source chosen at review time.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldStamp {
    pub source: String,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Row {
    pub context_window: u64,
    pub max_tokens: u64,
    pub input: Vec<ModelInputModality>,
    pub reasoning: bool,
    pub tools: Option<bool>,
    pub thinking_levels: Option<Vec<ModelThinkingLevel>>,
    pub cost: ModelCost,
    pub sources: HashMap<String, FieldStamp>,
}

impl Row {
    fn valid(&self, version: i64) -> bool {
        let required = [
            "contextWindow",
            "maxTokens",
            "reasoning",
            "input",
            "cost.input",
            "cost.output",
            "cost.cacheRead",
            "cost.cacheWrite",
        ];
        let rate = &self.cost;
        (1..=100_000_000).contains(&self.context_window)
            && (1..=100_000_000).contains(&self.max_tokens)
            && (1..=2).contains(&self.input.len())
            && self.input.contains(&ModelInputModality::Text)
            && self
                .thinking_levels
                .as_ref()
                .is_none_or(|v| (1..=7).contains(&v.len()))
            && rate.tiers.is_none()
            && [rate.input, rate.output, rate.cache_read, rate.cache_write]
                .iter()
                .all(|p| p.is_finite() && (0.0..=1_000_000.0).contains(p))
            && required.iter().all(|k| self.sources.contains_key(*k))
            && self.sources.contains_key("tools") == self.tools.is_some()
            && self.sources.contains_key("thinkingLevels") == self.thinking_levels.is_some()
            && self.sources.values().all(|stamp| {
                matches!(
                    stamp.source.as_str(),
                    "models.dev" | "OpenRouter" | "official" | "builtin"
                ) && (1..=version).contains(&stamp.updated_at)
            })
            && self.sources.len()
                == required.len()
                    + usize::from(self.tools.is_some())
                    + usize::from(self.thinking_levels.is_some())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    schema: u8,
    pub version: i64,
    providers: HashMap<String, HashMap<String, Row>>,
    // None denotes a collision. A private gateway may reuse a name, but
    // ambiguity must never select a random provider's pricing or limits.
    #[serde(skip)]
    aliases: HashMap<String, Option<String>>,
}

impl Snapshot {
    pub(super) fn parse(stamp: &Manifest, bytes: &[u8]) -> CatalogResult<Self> {
        if stamp.bytes != bytes.len() || stamp.sha256 != sha(bytes) {
            return Err("模型目录摘要或大小不符");
        }
        let mut data: Self = serde_json::from_slice(bytes).map_err(|_| BAD_FORMAT)?;
        if data.schema != 1
            || data.version != stamp.version
            || !(1..=128).contains(&data.providers.len())
        {
            return Err(BAD_FORMAT);
        }
        for (provider, rows) in &data.providers {
            if !provider_id(provider) || rows.len() > 10_000 {
                return Err(BAD_FORMAT);
            }
            for (id, row) in rows {
                if id.is_empty()
                    || id.len() > 256
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._:/~@+-".contains(&b))
                    || id.contains("..")
                    || id.contains("//")
                    || !row.valid(stamp.version)
                {
                    return Err(BAD_FORMAT);
                }
                data.aliases
                    .entry(id.clone())
                    .and_modify(|existing| *existing = None)
                    .or_insert_with(|| Some(provider.clone()));
            }
        }
        if data.aliases.is_empty() {
            return Err(BAD_FORMAT);
        }
        Ok(data)
    }

    pub(super) fn lookup(&self, provider: &str, id: &str) -> Option<&Row> {
        if let Some(exact) = self.providers.get(provider) {
            return exact.get(id);
        }
        if let Some((prefix, key)) = id.split_once('/')
            && let Some(row) = self
                .providers
                .get(prefix)
                .and_then(|entries| entries.get(key))
        {
            return Some(row);
        }
        let owner = self.aliases.get(id)?.as_ref()?;
        self.providers.get(owner)?.get(id)
    }
}
