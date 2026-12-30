use crate::entry::MemoryEntry;
use crate::error::io_error;
use crate::store::ManifestEntry;

use super::derived_scope::{EffectiveScope, ScopeGraph};
use super::{DropReason, RecalledMemory, anchors, ranking};

pub(super) fn load_fresh(
    entry: &ManifestEntry,
    now_ms: u64,
    anchors: &mut anchors::AnchorState,
    relevance: u16,
    query: &str,
    scope_graph: &ScopeGraph,
) -> Result<RecalledMemory, DropReason> {
    let parsed = read_fresh_entry(entry, now_ms)?;
    let alias_names: Vec<String> = entry
        .aliases
        .iter()
        .map(|alias| alias.name.clone())
        .collect();
    let matched_alias = ranking::matched_alias(query, &parsed.name, &parsed.body, &alias_names);
    let applicability = match scope_graph.evaluate(
        &entry.path,
        &parsed.derived_from,
        parsed.preference_scope.as_ref(),
        query,
    ) {
        EffectiveScope::Unscoped => None,
        EffectiveScope::Applicable(use_) => Some(use_),
        EffectiveScope::Blocked => return Err(DropReason::OutsideScope),
    };
    let expired = parsed.is_stale_at(now_ms, entry.mtime_ms);
    let verification_tool = if expired {
        None
    } else {
        anchors.verification_tool(&parsed)
    };
    let requires_reverification =
        expired || parsed.requires_reverification || verification_tool.is_some();
    Ok(RecalledMemory {
        id: parsed.id,
        layer: entry.layer,
        relevance,
        expired,
        name: parsed.name,
        mtype: parsed.mtype.as_str().to_string(),
        description: parsed.description,
        body: if requires_reverification {
            String::new()
        } else {
            parsed.body
        },
        path: entry.path.clone(),
        mtime_ms: entry.mtime_ms,
        age_days: parsed
            .last_verified_at_ms
            .or(parsed.updated_at_ms)
            .or(parsed.created_at_ms)
            .map_or(entry.age_days, |when| {
                now_ms.saturating_sub(when) / 86_400_000
            }),
        requires_reverification,
        verification_tool,
        applicability,
        matched_alias,
    })
}

pub(super) fn read_fresh_entry(
    entry: &ManifestEntry,
    now_ms: u64,
) -> Result<MemoryEntry, DropReason> {
    let metadata = match std::fs::symlink_metadata(&entry.path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(DropReason::Missing);
        }
        Err(error) => {
            return Err(DropReason::Corrupt(
                io_error(&entry.path, error).to_string(),
            ));
        }
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(DropReason::Corrupt("expected a regular topic file".into()));
    }
    let current_mtime = metadata
        .modified()
        .map_err(|error| DropReason::Corrupt(io_error(&entry.path, error).to_string()))?;
    if current_mtime != entry.mtime {
        return Err(DropReason::MtimeChanged);
    }
    let bytes = std::fs::read(&entry.path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            DropReason::Missing
        } else {
            DropReason::Corrupt(io_error(&entry.path, error).to_string())
        }
    })?;
    let memory = MemoryEntry::from_topic_bytes(&bytes, &entry.id).map_err(DropReason::Corrupt)?;
    if memory.revision != entry.revision {
        return Err(DropReason::MtimeChanged);
    }
    if memory.is_withheld_at(now_ms) {
        return Err(DropReason::Withheld);
    }
    if !memory.is_active_at(now_ms) {
        return Err(DropReason::Inactive);
    }
    Ok(memory)
}
