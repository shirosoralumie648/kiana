use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::{
    MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryError, MemoryResult, content_digest,
    now_millis, redact, slugify,
};

use super::MemoryLayer;

/// Owns the temporary memory for a single session. Dropping or closing the session
/// drops all entries. This type has no disk paths or sync representation.
pub struct EphemeralMemory {
    expires_at: Instant,
    config: MemoryConfig,
    entries: BTreeMap<String, MemoryEntry>,
}

/// A borrowed search hit with no persistent entry or sync encoding.
pub struct EphemeralMemoryHit<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub body: &'a str,
}

impl EphemeralMemory {
    pub fn new(ttl: Duration, config: MemoryConfig) -> MemoryResult<Self> {
        let expires_at = Instant::now().checked_add(ttl).ok_or_else(|| {
            MemoryError::InvalidArgument("invalid session memory lifetime".into())
        })?;
        Ok(Self {
            expires_at,
            config,
            entries: BTreeMap::new(),
        })
    }

    pub const fn layer(&self) -> MemoryLayer {
        MemoryLayer::EphemeralSession
    }

    /// Stores a short-lived entry after applying the same text validation and redaction.
    pub fn remember(&mut self, mut draft: MemoryEntryDraft) -> MemoryResult<String> {
        if self.expire() || !self.config.writes_enabled() {
            return Err(MemoryError::InvalidArgument(
                "session memory is closed for writes".into(),
            ));
        }
        draft.name = redact(&draft.name);
        draft.description = redact(&draft.description);
        draft.body = redact(&draft.body);
        draft.source_key = draft.source_key.as_deref().map(redact);
        draft.validate()?;
        let slug = slugify(&draft.name);
        let digest = content_digest(draft.name.as_bytes());
        let stem: String = slug.chars().take(64).collect();
        let id = format!("{}-{}", stem.trim_end_matches('-'), &digest[..12]);
        if self.entries.contains_key(&id) {
            return Err(MemoryError::EntryExists(draft.name));
        }
        let mut entry = MemoryEntry::from_draft(draft, id.clone(), 1);
        let now = now_millis();
        entry.created_at_ms = Some(now);
        entry.updated_at_ms = Some(now);
        let previous: u64 = self
            .entries
            .values()
            .map(|entry| entry.to_file_bytes().len() as u64)
            .sum();
        let used = previous.saturating_add(entry.to_file_bytes().len() as u64);
        let limit = self.config.limits.max_total_bytes;
        if used > limit {
            return Err(MemoryError::BudgetExceeded {
                used,
                limit,
                extra: used - limit,
            });
        }
        self.entries.insert(id.clone(), entry);
        Ok(id)
    }

    pub fn search(&mut self, query: &str) -> Vec<EphemeralMemoryHit<'_>> {
        if self.expire() || !self.config.reads_enabled() {
            return Vec::new();
        }
        let query = query.trim().to_lowercase();
        self.entries
            .values()
            .filter(|entry| {
                [&entry.id, &entry.name, &entry.description, &entry.body]
                    .iter()
                    .any(|field| field.to_lowercase().contains(&query))
            })
            .map(|entry| EphemeralMemoryHit {
                id: &entry.id,
                title: &entry.name,
                description: &entry.description,
                body: &entry.body,
            })
            .collect()
    }

    pub fn forget(&mut self, id: &str) -> bool {
        !self.expire() && self.config.writes_enabled() && self.entries.remove(id).is_some()
    }

    /// Clears the temporary contents without closing the session.
    pub fn clear(&mut self) -> usize {
        if self.expire() || !self.config.writes_enabled() {
            return 0;
        }
        std::mem::take(&mut self.entries).len()
    }

    /// Permanently closes this transient memory session and drops all entries.
    pub fn close(&mut self) {
        self.entries.clear();
        self.expires_at = Instant::now();
    }

    fn expire(&mut self) -> bool {
        let expired = Instant::now() >= self.expires_at;
        if expired {
            self.entries.clear();
        }
        expired
    }
}
