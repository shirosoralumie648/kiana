//! Signed public metadata is separate from the credential-scoped allowlist.
//! Cache and HTTP share one verifier. Offline sessions never contact the
//! account service, and selecting a mirror cannot change the verification key.
mod cache;
mod download;
mod overlay;
mod wire;

use cache::Record;
use ed25519_dalek::VerifyingKey;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub(in crate::models) use overlay::Overlay;
pub use wire::FieldStamp;

const MAX_MANIFEST: usize = 16 * 1024;
const MAX_SNAPSHOT: usize = 4 * 1024 * 1024;
const BAD_FORMAT: &str = "模型目录格式或大小不合法";
const TTL: i64 = 4 * 60 * 60 * 1000;
type CatalogResult<T> = Result<T, &'static str>;

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Public, content-free provenance for /model info and structured status.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogInfo {
    pub version: Option<i64>,
    pub cached: bool,
    pub warning: Option<&'static str>,
    pub sources: HashMap<String, FieldStamp>,
}

struct Endpoint {
    origin: String,
    key: VerifyingKey,
    path: Option<PathBuf>,
    builtin: i64,
}

#[derive(Default)]
struct State {
    record: Option<Record>,
    warning: Option<&'static str>,
    checked_at: i64,
    cached: bool,
}

#[derive(Default)]
pub(in crate::models) struct PublicCatalog {
    endpoint: Option<Endpoint>,
    state: Mutex<State>,
    refresh: tokio::sync::Mutex<()>,
}

impl PublicCatalog {
    pub(in crate::models) fn installed(
        path: Option<&str>,
        builtin: Option<i64>,
        private: bool,
    ) -> Self {
        if private {
            return Self::default();
        }
        let origin = match crate::cloud::cloud_origin() {
            Ok(Some(origin)) => origin,
            Ok(None) => return Self::default(),
            Err(_) => return Self::unavailable("模型目录服务地址无效"),
        };
        let Some(key) = option_env!("KIANA_CATALOG_PUBLIC_KEY").filter(|s| !s.is_empty()) else {
            return Self::unavailable("此构建未配置模型目录公钥");
        };
        Self::new(origin, key, path, builtin.unwrap_or_default())
    }

    fn unavailable(reason: &'static str) -> Self {
        Self {
            state: Mutex::new(State {
                warning: Some(reason),
                ..State::default()
            }),
            ..Self::default()
        }
    }

    fn new(origin: String, public_key: &str, path: Option<&str>, builtin: i64) -> Self {
        let mut key = [0; 32];
        let Some(key) = hex::decode_to_slice(public_key, &mut key)
            .ok()
            .and_then(|_| VerifyingKey::from_bytes(&key).ok())
            .filter(|key| !key.is_weak())
        else {
            return Self::unavailable("此构建的模型目录公钥无效");
        };
        let path = path.filter(|p| !p.is_empty()).map(|p| {
            let key_id = sha(key.as_bytes());
            PathBuf::from(p).with_file_name(format!("model-catalog-{}.cache", &key_id[..16]))
        });
        let mut state = State::default();
        if let Some(file) = path.as_deref() {
            match Record::load(file, &key, builtin) {
                Ok(Some(record)) => {
                    state.cached = true;
                    state.checked_at = record.header.checked_at;
                    state.record = Some(record);
                }
                Ok(None) => {}
                Err(reason) => state.warning = Some(reason),
            }
        }
        Self {
            endpoint: Some(Endpoint {
                origin,
                key,
                path,
                builtin,
            }),
            state: Mutex::new(state),
            ..Self::default()
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(in crate::models) fn info(&self, provider: &str, model: &str) -> Option<CatalogInfo> {
        let state = self.state();
        if self.endpoint.is_none() && state.warning.is_none() {
            return None;
        }
        let snapshot = state.record.as_ref().map(|r| &r.snapshot);
        Some(CatalogInfo {
            version: snapshot.map(|data| data.version),
            cached: state.cached,
            warning: state.warning,
            sources: snapshot
                .and_then(|catalog| catalog.lookup(provider, model))
                .map(|row| row.sources.clone())
                .unwrap_or_default(),
        })
    }

    /// A fresh cache, a missing pin and an offline runtime all suppress HTTP.
    /// A failed refresh leaves the previous record and its validator intact.
    pub(in crate::models) async fn refresh(&self, force: bool) -> bool {
        let Some(ep) = &self.endpoint else {
            return false;
        };
        if kiana_core::config::is_offline_mode_enabled() {
            return false;
        }
        let _guard = self.refresh.lock().await;
        let now = chrono::Utc::now().timestamp_millis();
        let previous = {
            let state = self.state();
            let age = now.saturating_sub(state.checked_at);
            if !force && (0..TTL).contains(&age) {
                return false;
            }
            state.record.clone()
        };
        let before = previous.as_ref().map(|r| r.snapshot.version);
        let response =
            tokio::time::timeout(Duration::from_secs(6), download::fetch(ep, previous, now))
                .await
                .unwrap_or(Err("云端目录请求超时"));
        let result = match response {
            Ok(Some(record)) => Self::persist(ep, record).await.map(Some),
            other => other,
        };
        let mut state = self.state();
        match result {
            Ok(record) => {
                let after = record.as_ref().map(|r| r.snapshot.version);
                state.cached = after.is_some() && before == after;
                state.record = record;
                state.checked_at = now;
                state.warning = None;
                before != after
            }
            Err(reason) => {
                state.warning = Some(reason);
                state.cached = state.record.is_some();
                // Back off briefly without making an error look like a successful check.
                state.checked_at = now - TTL + 30_000;
                false
            }
        }
    }

    async fn persist(ep: &Endpoint, record: Record) -> CatalogResult<Record> {
        let Some(path) = ep.path.clone() else {
            return Ok(record);
        };
        let key = ep.key;
        let builtin = ep.builtin;
        tokio::task::spawn_blocking(move || {
            record.save(&path, &key, builtin)?;
            Ok(record)
        })
        .await
        .map_err(|_| "目录缓存写入中断")?
    }
}

#[cfg(test)]
mod tests;
