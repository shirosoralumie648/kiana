//! 派生条目的有效范围：自身范围与全部必需来源范围的交集。
//!
//! 只认显式的 `derived_from`，不按文本相似度猜测来源。交集为空时绝不退化成“不限范围”。
//! 来源被停用（hold / superseded / 有效期外）、文件损坏或不可读、或有墓碑证明曾被本库删除时，
//! 保守视为不允许附加派生条目。从未落盘为条目的历史来源标签（如旧会话标识）不限制范围。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use crate::entry::{MemoryEntry, PreferenceScope, PreferenceUse, is_valid_id};
use crate::store::ManifestEntry;

pub(super) enum EffectiveScope {
    /// 没有适用范围的条目，沿用普通召回（也不写入偏好去重）。
    Unscoped,
    /// 在当前请求下适用的范围条件（自身或来源限定）。
    Applicable(PreferenceUse),
    /// 范围不相交，或来源已失效，不能附加。
    Blocked,
}

pub(super) struct ScopeGraph {
    entries: BTreeMap<String, ManifestEntry>,
    tombstoned: HashSet<String>,
    topics_dirs: Vec<PathBuf>,
    now_ms: u64,
}

impl ScopeGraph {
    pub(super) fn new(entries: &[ManifestEntry], now_ms: u64) -> Self {
        let mut by_id = BTreeMap::new();
        let mut topics_dirs = Vec::new();
        for entry in entries {
            by_id
                .entry(entry.id.clone())
                .or_insert_with(|| entry.clone());
            if let Some(parent) = entry.path.parent()
                && !topics_dirs
                    .iter()
                    .any(|dir: &PathBuf| dir.as_path() == parent)
            {
                topics_dirs.push(parent.to_path_buf());
            }
        }
        let mut tombstoned: HashSet<String> =
            read_tombstone_ids(&topics_dirs).into_iter().collect();
        for id in by_id.keys() {
            tombstoned.remove(id);
        }
        Self {
            entries: by_id,
            tombstoned,
            topics_dirs,
            now_ms,
        }
    }

    pub(super) fn evaluate(
        &self,
        derived_from: &[String],
        preference_scope: Option<&PreferenceScope>,
        query: &str,
    ) -> EffectiveScope {
        let own = preference_scope.map(|scope| scope.evaluate(query));
        if derived_from.is_empty() {
            return match own {
                None => EffectiveScope::Unscoped,
                Some(PreferenceUse::Skip) => EffectiveScope::Blocked,
                Some(other) => EffectiveScope::Applicable(other),
            };
        }

        let mut nodes = BTreeMap::new();
        let mut visiting = HashSet::new();
        for source_id in derived_from {
            self.collect_sources(source_id, &mut nodes, &mut visiting);
        }
        if nodes
            .values()
            .any(|node| matches!(node, SourceNode::Unavailable))
        {
            return EffectiveScope::Blocked;
        }
        let scopes: Vec<&PreferenceScope> = nodes
            .values()
            .filter_map(|node| match node {
                SourceNode::Scoped(scope) => Some(scope),
                SourceNode::Unscoped | SourceNode::Unavailable => None,
            })
            .chain(preference_scope)
            .collect();
        if scopes.is_empty() {
            return match own {
                Some(PreferenceUse::Skip) => EffectiveScope::Blocked,
                _ => EffectiveScope::Unscoped,
            };
        }

        let total_segments = query
            .lines()
            .filter(|line| line.trim().starts_with("@deliverable "))
            .count();
        let mut shared: Option<BTreeSet<usize>> = None;
        for scope in scopes {
            let matched = segment_numbers(&scope.evaluate(query), total_segments);
            shared = Some(match shared {
                Some(current) => current.intersection(&matched).copied().collect(),
                None => matched,
            });
        }
        let segments: Vec<usize> = shared.unwrap_or_default().into_iter().collect();
        if segments.is_empty() {
            EffectiveScope::Blocked
        } else if segments.len() == total_segments
            && query.trim_start().starts_with("@deliverable ")
        {
            EffectiveScope::Applicable(PreferenceUse::Entire)
        } else {
            EffectiveScope::Applicable(PreferenceUse::Segments(segments))
        }
    }

    fn collect_sources(
        &self,
        id: &str,
        nodes: &mut BTreeMap<String, SourceNode>,
        visiting: &mut HashSet<String>,
    ) {
        if nodes.contains_key(id) || !visiting.insert(id.to_string()) {
            return;
        }
        match self.load_source(id) {
            SourceLookup::Entry(source) => {
                for parent in &source.derived_from {
                    self.collect_sources(parent, nodes, visiting);
                }
                nodes.insert(
                    id.to_string(),
                    match source.preference_scope {
                        Some(scope) => SourceNode::Scoped(scope),
                        None => SourceNode::Unscoped,
                    },
                );
            }
            SourceLookup::DeletedOrBroken => {
                nodes.insert(id.to_string(), SourceNode::Unavailable);
            }
            SourceLookup::ExternalLabel => {}
        }
        visiting.remove(id);
    }

    fn load_source(&self, id: &str) -> SourceLookup {
        if !is_valid_id(id) {
            return SourceLookup::ExternalLabel;
        }
        let listed_in_manifest = self.entries.contains_key(id);
        for dir in &self.topics_dirs {
            let path = dir.join(format!("{id}.md"));
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                return SourceLookup::DeletedOrBroken;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                return SourceLookup::DeletedOrBroken;
            };
            let Ok(parsed) = MemoryEntry::from_topic_bytes(&bytes, id) else {
                return SourceLookup::DeletedOrBroken;
            };
            return if parsed.is_active_at(self.now_ms) {
                SourceLookup::Entry(parsed)
            } else {
                SourceLookup::DeletedOrBroken
            };
        }
        if listed_in_manifest || self.tombstoned.contains(id) {
            SourceLookup::DeletedOrBroken
        } else {
            SourceLookup::ExternalLabel
        }
    }
}

enum SourceNode {
    Scoped(PreferenceScope),
    Unscoped,
    Unavailable,
}

enum SourceLookup {
    Entry(MemoryEntry),
    DeletedOrBroken,
    ExternalLabel,
}

fn segment_numbers(use_: &PreferenceUse, total: usize) -> BTreeSet<usize> {
    match use_ {
        PreferenceUse::Entire => (1..=total).collect(),
        PreferenceUse::Segments(segments) => segments.iter().copied().collect(),
        PreferenceUse::Skip => BTreeSet::new(),
    }
}

fn read_tombstone_ids(topics_dirs: &[PathBuf]) -> Vec<String> {
    let mut ids = Vec::new();
    for dir in topics_dirs {
        let Some(root) = dir.parent() else {
            continue;
        };
        let path = root.join("state").join("tombstones.jsonl");
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            if let Ok(record) = serde_json::from_str::<crate::store::TombstoneRecord>(line) {
                ids.push(record.entry_id);
            }
        }
    }
    ids
}
