//! Stable handles for projected history. A dry run computes exactly the
//! same URI as a real write. Collisions never overwrite the previous copy.
use super::{ARTIFACT_SCHEME, ArtifactStore, redact_secrets};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ProjectionArchive {
    store: Arc<ArtifactStore>,
    scope: String,
}
impl PartialEq for ProjectionArchive {
    fn eq(&self, other: &Self) -> bool {
        self.scope == other.scope && self.store.root() == other.store.root()
    }
}
impl Eq for ProjectionArchive {}

impl ProjectionArchive {
    pub fn new(store: Arc<ArtifactStore>, scope: String) -> Self {
        Self { store, scope }
    }

    pub fn snapshot(&self, source: &str, body: &str, persist: bool) -> Result<String, String> {
        let (safe, _) = redact_secrets(body);
        let mut hash = Sha256::new();
        hash.update(source.as_bytes());
        hash.update([0]);
        hash.update(safe.as_bytes());
        let id = format!("{}-{}", self.scope, hex::encode(&hash.finalize()[..16]));
        if persist
            && self.store.save_with_id(&id, "context", body).is_err()
            && self.store.read(&id).ok().as_deref() != Some(&safe)
        {
            return Err("无法写入会话归档，原文已保留。".to_owned());
        }
        Ok(format!("{ARTIFACT_SCHEME}{id}"))
    }

    pub fn notice(&self, source: &str, body: &str) -> Option<String> {
        self.snapshot(source, body, true)
            .ok()
            .map(|uri| archive_notice(&uri, source))
    }
}

/// Production IDs are bounded ASCII. The remaining space is a compact,
/// untrusted source label, never a path or an executable instruction.
pub fn archive_notice(uri: &str, source: &str) -> String {
    let budget = 200usize.saturating_sub(uri.len() + 19).min(80);
    let name: String = source
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.' | '/'))
        .take(budget)
        .collect();
    let name = if name.is_empty() { "history" } else { &name };
    format!("[archive {uri} source={name}]")
}
