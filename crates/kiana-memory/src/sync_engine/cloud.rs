use serde::Serialize;

use super::{MemorySyncEngine, SyncError};
use crate::entry::{MemoryReference, MemoryReferenceLocator};
use crate::store::decode_sync_entry;
use crate::sync_layers::{
    MemoryLayer, MemorySyncEnvelope, has_sensitive_text, is_portable_device_id,
};

#[derive(Serialize)]
struct CloudMemoryEntry<'a> {
    id: &'a str,
    text: &'a str,
    layer: &'static str,
    user_id: &'a str,
    #[serde(rename = "projectId", skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo_fingerprint: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    code_references: Vec<CloudCodeReference<'a>>,
}

#[derive(Serialize)]
struct CloudCodeReference<'a> {
    file_path: &'a str,
    git_head: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<&'a str>,
    line_hash: &'a str,
}

pub(super) fn has_portable_reference_text(reference: &MemoryReference) -> bool {
    let path = reference.file_path.to_ascii_lowercase();
    !["%2e", "%2f", "%5c"]
        .iter()
        .any(|encoding| path.contains(encoding))
        && !has_sensitive_text(&reference.file_path)
        && match &reference.symbol_or_line_hash {
            MemoryReferenceLocator::Symbol { name, .. } => !has_sensitive_text(name),
            MemoryReferenceLocator::LineHash(_) => true,
        }
}

impl MemorySyncEngine {
    /// Encodes a live entry for the cloud worker's scoped-memory endpoint. Hosts supply
    /// the authorized routing project ID independently from its opaque repository fingerprint.
    pub fn cloud_entry_json(
        &self,
        entry: &MemorySyncEnvelope,
        routing_project_id: Option<&str>,
    ) -> Result<String, SyncError> {
        let user_id = self.user_id.as_deref().ok_or(SyncError::AccessDenied)?;
        let planned = self.plan_outbound(std::slice::from_ref(entry));
        let entry = planned.first().ok_or(SyncError::InvalidEnvelope)?;
        let text = entry
            .payload
            .as_deref()
            .filter(|text| text.encode_utf16().count() <= 4_000)
            .ok_or(SyncError::InvalidEnvelope)?;
        if !is_portable_device_id(&entry.entry_id) {
            return Err(SyncError::InvalidEnvelope);
        }
        let memory = decode_sync_entry(entry)?;
        let layer = match (entry.layer, routing_project_id) {
            (MemoryLayer::UserGlobal, None) => "UserGlobal",
            (MemoryLayer::ProjectShared, Some(id)) if is_portable_device_id(id) => "ProjectShared",
            _ => return Err(SyncError::InvalidEnvelope),
        };
        let code_references = memory
            .references
            .iter()
            .map(|reference| {
                let (symbol, line_hash) = match &reference.symbol_or_line_hash {
                    MemoryReferenceLocator::Symbol { name, line_hash } => {
                        (Some(name.as_str()), line_hash)
                    }
                    MemoryReferenceLocator::LineHash(hash) => (None, hash),
                };
                CloudCodeReference {
                    file_path: &reference.file_path,
                    git_head: &reference.commit_sha,
                    symbol,
                    line_hash,
                }
            })
            .collect();
        let cloud_entry = CloudMemoryEntry {
            id: &entry.entry_id,
            text,
            layer,
            user_id,
            project_id: routing_project_id,
            repo_fingerprint: entry.project_id.as_deref(),
            code_references,
        };
        let fields =
            serde_json::to_value(cloud_entry).expect("cloud memory fields are JSON values");
        Ok(kiana_json::js_object::stringify(&fields))
    }
}
