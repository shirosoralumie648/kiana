//! Read-only evidence audit and bounded, reference-only overviews. No quote
//! from a deleted, suspended or replaced topic is stored in the link itself.
use super::MemoryStore;
use super::summary::SummaryAttachment;
use crate::entry::{MemoryEntry, MemoryStatus, content_digest};
use crate::error::MemoryResult;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A consolidator can request a local projection of committed, confirmed
/// entries. Free-form model text is never part of this request.
pub const VERIFIED_OVERVIEW: &str = "<!-- kiana-verified-topics -->";
pub(super) const REFERENCES: &str = "<!-- kiana-memory-references: 1 -->";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewSource {
    pub id: String,
    pub revision: u64,
    pub digest: String,
}

impl OverviewSource {
    fn from_entry(entry: &MemoryEntry) -> Self {
        Self {
            id: entry.id.clone(),
            revision: entry.revision,
            digest: content_digest(entry.body.as_bytes()),
        }
    }

    fn matches(&self, entry: &MemoryEntry) -> bool {
        self.id == entry.id
            && self.revision == entry.revision
            && self.digest == content_digest(entry.body.as_bytes())
    }
}

#[derive(Debug, Serialize)]
pub struct OverviewClaim {
    pub sources: Vec<OverviewSource>,
    pub covered: bool,
    pub conflict: bool,
}

#[derive(Debug, Serialize)]
pub struct OverviewAudit {
    pub claims: Vec<OverviewClaim>,
    pub unsupported_lines: usize,
    pub unreadable_sources: usize,
    pub stale_links: usize,
    pub active_sources: usize,
    pub original_chars: usize,
    pub overview_chars: usize,
    /// 当前总览能否附加到本轮请求。
    pub summary_attached: bool,
    /// 不能附加时的原因；可附加时为 `attached`。
    pub summary_attachment: SummaryAttachment,
}

fn statement(body: &str) -> String {
    body.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Only compare explicit assignments with the same literal scope. Free text
/// remains independent and an unmatched paraphrase is marked for review.
fn assignment(body: &str) -> Option<(&str, &str)> {
    let (key, value) = body.split_once(['=', '：', ':'])?;
    let (key, value) = (key.trim(), value.trim());
    (!key.is_empty()
        && !value.is_empty()
        && key.chars().count() <= 80
        && !matches!(
            key,
            "Fact" | "Why" | "How to apply" | "原因" | "事实" | "规则"
        ))
    .then_some((key, value))
}

fn conflicts<'a>(bodies: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut first = BTreeMap::new();
    let mut keys = BTreeSet::new();
    for (k, v) in bodies.filter_map(assignment) {
        if first.insert(k, v).is_some_and(|prev| prev != v) {
            keys.insert(k);
        }
    }
    keys
}

impl MemoryStore {
    fn eligible(&self, entry: &MemoryEntry, now: u64) -> bool {
        self.entry_status_at(entry, now, None) == MemoryStatus::Fresh
    }

    pub(super) fn reference_summary_locked(&self) -> MemoryResult<String> {
        let now = crate::now_millis();
        let mut lines = vec![REFERENCES.to_string()];
        let mut total = 0;
        let entries = self.load_entries_with_backups(false)?.entries;
        let mut confirmed: Vec<_> = entries
            .iter()
            .filter(|e| {
                self.eligible(e, now)
                    && e.source_key
                        .as_deref()
                        .is_some_and(|s| s.starts_with("user:"))
            })
            .collect();
        confirmed.sort_by_key(|e| (std::cmp::Reverse(e.updated_at_ms), &e.id));
        // Store only references. Rendering applies the character budget and
        // groups identical statements, retaining every original for review.
        for entry in confirmed {
            let encoded =
                kiana_json::stringify_native(&serde_json::json!(OverviewSource::from_entry(entry)));
            if total + encoded.len() > 64 * 1024 {
                break;
            }
            total += encoded.len();
            lines.push(encoded);
        }
        Ok(lines.join("\n"))
    }

    pub(super) fn resolve_overview_locked(
        &self,
        body: &str,
        entries: &[MemoryEntry],
        now: u64,
    ) -> (String, usize) {
        let conflicts = conflicts(
            entries
                .iter()
                .filter(|e| self.eligible(e, now))
                .map(|e| e.body.as_str()),
        );
        let mut seen = BTreeSet::new();
        let mut invalid = 0;
        let mut rendered = String::new();
        let mut remaining = super::summary::MAX_SUMMARY_CHARS;
        for line in body.lines().skip(1) {
            let source = serde_json::from_str::<OverviewSource>(line).ok();
            let Some(entry) = source
                .as_ref()
                .and_then(|source| entries.iter().find(|e| source.matches(e)))
                .filter(|entry| self.eligible(entry, now))
            else {
                invalid += 1;
                continue;
            };
            if assignment(&entry.body).is_some_and(|(key, _)| conflicts.contains(key)) {
                continue;
            }
            let fact = statement(&entry.body);
            if !seen.insert(fact.clone()) {
                continue;
            }
            let row = format!("[{}@{}] {fact}\n", entry.id, entry.revision);
            let len = row.chars().count();
            if len <= remaining {
                rendered.push_str(&row);
                remaining -= len;
            }
        }
        (rendered, invalid)
    }

    /// Compare the exact text projected now to accessible, live source rows.
    /// The report carries no body or filename and never changes a topic.
    pub fn audit_overview(&self) -> MemoryResult<OverviewAudit> {
        self.with_read_lock(|_| {
            let loaded = self.load_entries_with_backups(false)?;
            let now = crate::now_millis();
            let projection = self.summary_projection_locked(&loaded, now)?;
            let overview = projection.text;
            let stale_links = projection.stale_links;
            let active: Vec<_> = loaded
                .entries
                .iter()
                .filter(|e| self.eligible(e, now))
                .collect();
            let conflicts = conflicts(active.iter().map(|e| e.body.as_str()));
            let mut grouped = BTreeMap::<String, OverviewClaim>::new();
            let mut matched = BTreeSet::new();
            let lines: Vec<_> = overview
                .lines()
                .map(statement)
                .filter(|s| !s.is_empty())
                .collect();
            for entry in &active {
                let text = statement(&entry.body);
                let claim = grouped
                    .entry(text.clone())
                    .or_insert_with(|| OverviewClaim {
                        sources: Vec::new(),
                        covered: false,
                        conflict: assignment(&entry.body)
                            .is_some_and(|(key, _)| conflicts.contains(key)),
                    });
                for (i, line) in lines.iter().enumerate() {
                    if line == &text || line == &format!("[{}@{}] {text}", entry.id, entry.revision)
                    {
                        claim.covered = true;
                        matched.insert(i);
                    }
                }
                claim.sources.push(OverviewSource::from_entry(entry));
            }
            Ok(OverviewAudit {
                claims: grouped.into_values().collect(),
                unsupported_lines: lines.len() - matched.len(),
                stale_links,
                unreadable_sources: loaded.blocked.len(),
                active_sources: active.len(),
                original_chars: active.iter().map(|entry| entry.body.chars().count()).sum(),
                overview_chars: overview.chars().count(),
                summary_attached: projection.attachment == SummaryAttachment::Attached,
                summary_attachment: projection.attachment,
            })
        })
    }

    /// A previously displayed source link is not authorization to read an old version.
    pub fn open_overview_source(
        &self,
        source: &OverviewSource,
    ) -> MemoryResult<Option<MemoryEntry>> {
        self.with_read_lock(|_| {
            let entry = match self.read_entry_with_backup(&source.id, false) {
                Ok(entry) => entry,
                Err(crate::MemoryError::EntryNotFound(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            Ok(
                (source.matches(&entry) && self.eligible(&entry, crate::now_millis()))
                    .then_some(entry),
            )
        })
    }
}

#[cfg(test)]
mod tests;
