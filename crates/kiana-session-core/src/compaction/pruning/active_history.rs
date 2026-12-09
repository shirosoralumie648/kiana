//! Projects the active branch and estimates the cached prefix before planning tool-result trimming.

use std::collections::HashMap;

use crate::session_manager::SessionEntry;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{JsonValue, Message};

use crate::compaction::json_content_chars_f64;

use super::PruneConfig;
use super::messages::plain_text_tokens;

const SHORT_CACHE_TTL_MS: i64 = 5 * 60 * 1_000;
const LONG_CACHE_TTL_MS: i64 = 60 * 60 * 1_000;

pub(super) struct ActiveHistory<'a> {
    pub(super) boundary: usize,
    pub(super) cache_prefix_end: usize,
    pub(super) replacements: HashMap<&'a str, &'a JsonValue>,
}

impl<'a> ActiveHistory<'a> {
    pub(super) fn new(entries: &'a [SessionEntry], config: &PruneConfig) -> Self {
        let latest_compaction = entries
            .iter()
            .rposition(|entry| entry.kind() == "compaction");
        let active_start = latest_compaction.map_or(0, |index| compaction_start(entries, index));
        let explicit_start = config
            .keep_boundary_id
            .as_deref()
            .and_then(|id| entries.iter().rposition(|entry| entry.id() == id))
            .unwrap_or_default();
        let cache_start = latest_compaction.map_or(0, |index| index + 1);
        let replacements = context_replacements(&entries[active_start..]);
        Self {
            boundary: active_start.max(explicit_start),
            cache_prefix_end: cached_prefix_end(entries, cache_start, config),
            replacements,
        }
    }
}

fn compaction_start(entries: &[SessionEntry], compaction_index: usize) -> usize {
    // 与 SessionProjection 一致。没有有效切点时，整个压缩前区段都不可见。
    let first_kept = match &entries[compaction_index] {
        SessionEntry::Compaction(entry) => match &entry.raw_entry {
            Some(raw) => raw.get("firstKeptEntryId").and_then(JsonValue::as_str),
            None => Some(entry.first_kept_entry_id.as_str()),
        },
        SessionEntry::Unknown(raw) => raw.get("firstKeptEntryId").and_then(JsonValue::as_str),
        _ => None,
    };
    first_kept
        .and_then(|id| {
            entries[..compaction_index]
                .iter()
                .position(|entry| entry.id() == id)
        })
        .unwrap_or(compaction_index + 1)
}

fn context_replacements(entries: &[SessionEntry]) -> HashMap<&str, &JsonValue> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            SessionEntry::ContextEdit(edit) => Some((
                edit.target_id.as_str(),
                edit.replacement
                    .as_ref()
                    .map_or(&JsonValue::Null, |replacement| &replacement.content),
            )),
            _ => None,
        })
        .collect()
}

fn cached_prefix_end(entries: &[SessionEntry], start: usize, config: &PruneConfig) -> usize {
    let now_ms = config.cache_now_ms.or_else(system_now_ms);
    entries[start..]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, entry)| {
            let SessionEntry::Message(entry) = entry else {
                return None;
            };
            let AgentMessage::Standard(Message::Assistant(assistant)) = &entry.message else {
                return None;
            };
            let usage = &assistant.usage;
            let long_cache_written = usage.cache_write1h.unwrap_or_default() > 0;
            if assistant.timestamp <= 0
                || (usage.cache_read == 0 && usage.cache_write == 0 && !long_cache_written)
            {
                return None;
            }
            let ttl = if long_cache_written {
                LONG_CACHE_TTL_MS
            } else {
                SHORT_CACHE_TTL_MS
            };
            // The assistant is the response to the cached request. Only its preceding entries
            // may have been sent in that request. Unknown time conservatively protects them.
            now_ms
                .is_none_or(|now| now.saturating_sub(assistant.timestamp) < ttl)
                .then_some(index + start)
        })
        .unwrap_or_default()
}

fn system_now_ms() -> Option<i64> {
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        i64::try_from(elapsed.as_millis()).ok()
    }
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    {
        None
    }
}

/// Cost of the projected content. Single-threshold callers retain their legacy estimate.
pub(super) fn replacement_tokens(content: &JsonValue, estimate_blocks: bool) -> u64 {
    match content {
        JsonValue::Null => 0,
        JsonValue::String(text) => plain_text_tokens(text),
        JsonValue::Array(_) if estimate_blocks => {
            let chars = json_content_chars_f64(Some(content));
            if chars.is_finite() {
                (chars / 4.0).ceil() as u64
            } else {
                0
            }
        }
        other => plain_text_tokens(&other.to_string()),
    }
}
