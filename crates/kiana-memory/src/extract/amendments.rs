//! Project extraction never sends old topic bodies to a consolidator. The
//! host checks a proposed change against current user evidence, then pins
//! the exact local topic bytes for the existing write gate and lock.
use std::collections::HashSet;
use std::fs;

use super::{ConsolidationOperation, ConsolidationPlan, SessionTranscript, now_millis};
use crate::entry::{MemoryEntry, MemoryStatus, content_digest};
use crate::redact::redact_secrets;
use crate::store::{ManifestEntry, MemoryStore, WriteBatch, WriteOperation};

const REVOKE: &[&str] = &[
    "撤销",
    "撤回",
    "取消",
    "移除",
    "删除",
    "不再要求",
    "不用再",
    "revoke ",
    "remove ",
    "withdraw ",
];
const ADD: &[&str] = &["", "补充", "新增", "增加", "另外", "记住", "add ", "also "];
const MAX_TOPIC_FILE: u64 = 24 * 1024;
const MAX_BODY: usize = 12 * 1024;
const MAX_CHANGES: usize = 12;
const MAX_FACT: usize = 512;

pub(super) struct Reviewed {
    pub batch: WriteBatch,
    pub skipped: usize,
    pub bytes: u64,
}

fn load_current(store: &MemoryStore, header: &ManifestEntry) -> Option<MemoryEntry> {
    let metadata = fs::symlink_metadata(&header.path).ok()?;
    if !metadata.is_file()
        || metadata.len() > MAX_TOPIC_FILE
        || metadata.modified().ok()? != header.mtime
    {
        return None;
    }
    let old = store.read_entry(&header.id).ok()?;
    if old.body.len() > MAX_BODY
        || old.revision != header.revision
        || old.name != header.name
        || old.source_key != header.source_key
        || store.entry_status_at(&old, now_millis(), None) != MemoryStatus::Fresh
        || redact_secrets(&old.body).redacted()
        || fs::symlink_metadata(&header.path).ok()?.modified().ok()? != header.mtime
    {
        return None;
    }
    Some(old)
}

fn target<'a>(
    entries: &'a [ManifestEntry],
    name: &str,
    key: Option<&str>,
) -> Option<&'a ManifestEntry> {
    let mut matches = entries.iter().filter(|e| {
        e.name == name || key.is_some_and(|k| !k.is_empty() && e.source_key.as_deref() == Some(k))
    });
    let entry = matches.next()?;
    matches.next().is_none().then_some(entry)
}

fn boundary(c: char) -> bool {
    matches!(c, '\n' | '。' | '，' | '；' | ';' | ',' | '！' | '!')
}

/// Only a complete user-authored statement can authorize a change. In
/// particular "do not revoke ..." must never match a positive withdrawal.
fn supported(user: &str, fact: &str, revoke: bool) -> bool {
    if fact.is_empty()
        || fact.len() > MAX_FACT
        || fact != fact.trim()
        || fact.contains(boundary)
        || fact.contains(['?', '？', '\r'])
        || redact_secrets(fact).redacted()
    {
        return false;
    }
    if user.contains(['?', '？'])
        || REVOKE
            .iter()
            .any(|verb| fact.trim_start_matches('请').starts_with(verb))
    {
        return false;
    }
    let prefixes = if revoke { REVOKE } else { ADD };
    user.split(boundary).any(|clause| {
        let clause = clause.trim().trim_start_matches('请').trim_end_matches('.');
        prefixes.iter().any(|prefix| {
            clause.strip_prefix(prefix).is_some_and(|rest| {
                rest.trim_start_matches(['：', ':', ' '])
                    .trim_matches(['“', '”', '"', '「', '」'])
                    == fact
            })
        })
    })
}

/// Identify an entire, unique clause. A substring inside a longer rule is
/// ambiguous. Preserve every other character, including Markdown line breaks.
fn withdraw(body: &str, fact: &str) -> Option<String> {
    let mut hits = body.match_indices(fact);
    let (start, _) = hits.next()?;
    let end = start + fact.len();
    if hits.next().is_some() {
        return None;
    }
    let before = &body[..start];
    let after = &body[end..];
    let left = before.rsplit(boundary).next()?.trim();
    let right = after.split(boundary).next()?.trim();
    if !matches!(left, "" | "-" | "*" | "•") || !matches!(right, "" | ".") {
        return None;
    }
    let left = &before[..before.len() - before.rsplit(boundary).next()?.len()];
    let rest = after.trim_start_matches([' ', '\t', '\r', '.']);
    let right = rest.strip_prefix(boundary).unwrap_or(rest);
    let mut result = format!("{left}{right}");
    if right.trim().is_empty() {
        result = left.trim_end_matches(boundary).trim_end().to_owned();
    }
    Some(result)
}

/// Skip literal polarity flips unless the older clause was explicitly
/// withdrawn in the same operation. This is deliberately not an inference
/// about the meaning of arbitrary natural-language corrections.
fn conflicts(body: &str, fact: &str) -> bool {
    const POSITIVE: &[&str] = &["可以", "允许", "必须", "应该", "应当"];
    const NEGATIVE: &[&str] = &["不可以", "不要", "不允许", "禁止", "不得", "不能"];
    let alternatives = |from: &[&str], to: &[&str]| {
        from.iter().any(|marker| {
            fact.contains(marker)
                && to.iter().any(|other| {
                    let opposite = fact.replacen(marker, other, 1);
                    body.split(boundary)
                        .any(|s| s.trim().trim_start_matches(['-', '*', '•']).trim() == opposite)
                })
        })
    };
    alternatives(POSITIVE, NEGATIVE) || alternatives(NEGATIVE, POSITIVE)
}

fn revise(
    old: &MemoryEntry,
    user: &str,
    add: &[String],
    revoke: &[String],
) -> Option<WriteOperation> {
    let count = add.len() + revoke.len();
    let mut draft = old.to_draft();
    if !(1..=MAX_CHANGES).contains(&count)
        || user.len() > MAX_BODY
        || add.iter().chain(revoke).collect::<HashSet<_>>().len() != count
    {
        return None;
    }
    for fact in revoke {
        if !supported(user, fact, true) || old.name.contains(fact) || old.description.contains(fact)
        {
            return None;
        }
        draft.body = withdraw(&draft.body, fact)?;
    }
    for fact in add {
        if !supported(user, fact, false)
            || revoke.iter().any(|item| fact.contains(item))
            || draft.body.contains(fact)
            || conflicts(&draft.body, fact)
        {
            return None;
        }
        if !draft.body.is_empty() && !draft.body.ends_with('\n') {
            draft.body.push('\n');
        }
        draft.body.push_str(fact);
    }
    if draft.body.len() > MAX_BODY
        || draft.validate().is_err()
        || redact_secrets(&draft.body).redacted()
    {
        return None;
    }
    Some(WriteOperation::ReplaceIfUnchanged {
        id: old.id.clone(),
        expected_entry_digest: content_digest(&old.to_file_bytes()),
        entry: draft,
    })
}

pub(super) fn review(
    store: &MemoryStore,
    revision: u64,
    entries: &[ManifestEntry],
    transcript: &SessionTranscript,
    plan: &ConsolidationPlan,
    retired: &[String],
) -> Reviewed {
    let (mut batch, _) = super::batch::build_batch(entries, plan, retired);
    batch.expected_revision = Some(revision);
    let mut skipped = 0;
    let user = transcript
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.text.trim());
    let mut amended = HashSet::new();
    let mut conflicting = HashSet::new();
    for change in &plan.operations {
        if let ConsolidationOperation::Amend {
            name, source_key, ..
        } = change
            && let Some(header) = target(entries, name, source_key.as_deref())
            && !amended.insert(&header.id)
        {
            conflicting.insert(header.id.clone());
        }
    }
    // Only provisional ids can be replaced without a pinned digest. Whole
    // topic removals need explicit evidence for that exact title and may
    // not override an amendment in the same response.
    batch.operations.retain(|op| {
        let allow = match op {
            WriteOperation::Replace { id, .. } if entries.iter().any(|e| &e.id == id) => {
                conflicting.insert(id.clone());
                false
            }
            WriteOperation::Remove { id } => {
                let Some(header) = entries.iter().find(|e| &e.id == id) else {
                    return false;
                };
                if amended.contains(&header.id) {
                    conflicting.insert(header.id.clone());
                    false
                } else {
                    user.is_some_and(|text| supported(text, &header.name, true))
                        && target(entries, &header.name, None).is_some()
                        && load_current(store, header).is_some()
                }
            }
            _ => true,
        };
        if !allow {
            skipped += 1;
        }
        allow
    });
    for change in &plan.operations {
        let ConsolidationOperation::Amend {
            name,
            source_key,
            add,
            revoke,
        } = change
        else {
            continue;
        };
        let op = target(entries, name, source_key.as_deref()).and_then(|header| {
            if conflicting.contains(&header.id) {
                return None;
            }
            let text = user?;
            let evidence = if let Some(rest) = text
                .strip_prefix(&header.name)
                .and_then(|suffix| suffix.trim_start().strip_prefix([':', '：']))
            {
                rest.trim()
            } else if entries.len() == 1 {
                text
            } else {
                return None;
            };
            let old = load_current(store, header)?;
            revise(&old, evidence, add, revoke)
        });
        if let Some(op) = op {
            batch.operations.push(op);
        } else {
            skipped += 1;
        }
    }
    let bytes = batch
        .operations
        .iter()
        .map(|op| match op {
            WriteOperation::Add(entry) => {
                MemoryEntry::from_draft(entry.clone(), crate::entry::slugify(&entry.name), 1)
                    .to_file_bytes()
                    .len() as u64
            }
            WriteOperation::Replace { id, entry }
            | WriteOperation::ReplaceIfUnchanged { id, entry, .. } => {
                MemoryEntry::from_draft(entry.clone(), id.clone(), 1)
                    .to_file_bytes()
                    .len() as u64
            }
            _ => 0,
        })
        .sum();
    Reviewed {
        batch,
        skipped,
        bytes,
    }
}
