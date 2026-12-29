//! Recheck a stored source only within an explicitly selected history branch.
use super::*;
use crate::memory_wiring::{RawMemoryJson, admission};

pub(super) fn verified(
    memory: &SessionMemory,
    id: &str,
    session_id: &str,
    branch: &str,
    rows: &[FileEntry],
) -> Result<String, String> {
    let project = memory.project.as_ref().ok_or(UNAVAILABLE)?;
    let store = project.service.store();
    let entry = store.read_entry(id).map_err(|_| UNAVAILABLE)?;
    if store.entry_status_at(&entry, now_millis(), None) != kiana_memory::MemoryStatus::Fresh {
        return Err(UNAVAILABLE.into());
    }
    let key = entry.source_key.as_deref().ok_or(UNAVAILABLE)?;
    let parts: Vec<_> = key.split(':').collect();
    if parts.len() != 4 || parts[0] != "user" {
        return Err(UNAVAILABLE.into());
    }
    let index: usize = parts[2].parse().map_err(|_| UNAVAILABLE)?;
    let active = ancestry(rows, branch)?;
    let active_ids: HashSet<_> = active.iter().map(|row| row.id()).collect();
    let mut messages = Vec::new();
    let mut ids = Vec::new();
    for row in rows.iter().filter_map(FileEntry::as_entry) {
        let Some(message) = row.message() else {
            continue;
        };
        if !matches!(message.role(), "user" | "assistant") {
            continue;
        }
        let Some(text) = message_text(message) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        messages.push(if active_ids.contains(row.id()) {
            TranscriptMessage {
                role: message.role().into(),
                text,
            }
        } else {
            // Keep the original filtered index without admitting sibling-branch text.
            TranscriptMessage {
                role: String::new(),
                text: String::new(),
            }
        });
        ids.push(row.id());
    }
    let row_id = *ids.get(index).ok_or(UNAVAILABLE)?;
    if !active.iter().any(|row| row.id() == row_id) {
        return Err(UNAVAILABLE.into());
    }
    let transcript = SessionTranscript {
        session_id: session_id.into(),
        messages,
        is_subagent: false,
    };
    let evidence = if parts[1] == "literal" {
        None
    } else {
        Some(admission::Evidence {
            message: index,
            kind: parts[1].into(),
            quote: entry.body.clone(),
        })
    };
    let raw = RawMemoryJson {
        name: entry.name.clone(),
        mtype: Some(entry.mtype.as_str().into()),
        body: entry.body.clone(),
        evidence,
    };
    let checked = admission::admitted(&transcript, raw).map_err(|_| UNAVAILABLE)?;
    if checked.source_key.as_deref() != Some(key)
        || store.read_entry(id).map_err(|_| UNAVAILABLE)? != entry
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(row_id.to_owned())
}
