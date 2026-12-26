//! 派生条目的有效范围：自身范围与全部必需来源范围的交集。
//!
//! 只认显式的 `derived_from`，不按文本相似度猜测来源。交集为空时绝不退化成“不限范围”。
//! 来源只在该派生条目所属的 store 内解析，墓碑也按该 store 读取，避免不同 store 的同名
//! source ID 互相顶替。来源被停用（hold / superseded / 有效期外）、文件损坏或不可读、
//! 或有墓碑证明曾被本库删除时，保守视为不允许附加派生条目。从未落盘为条目的历史来源标签
//! （如旧会话标识）不限制范围。一次召回内会缓存来源快照与已解析的祖先闭包，避免链式
//! 派生反复读取和解析同一批文件；被选中条目附加前仍会单独复查新鲜度。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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
    stores: BTreeMap<PathBuf, StoreScope>,
    /// 合并后 manifest 里的全部条目 id。只用于区分“曾经是条目的缺失来源”和
    /// “从未落盘的外部标签”；文件本身仍只在派生条目所属 store 内读取。
    manifest_ids: HashSet<String>,
    now_ms: u64,
}

struct StoreScope {
    topics_dir: PathBuf,
    entries: HashSet<String>,
    tombstoned: HashSet<String>,
    cache: Mutex<StoreCache>,
}

#[derive(Default)]
struct StoreCache {
    /// 每个 source ID 的文件解析结果，一次召回内只读一次。
    lookups: HashMap<String, SourceLookup>,
    /// 每个 source ID 已解析的祖先闭包（包含自身），避免重复遍历链。
    closures: HashMap<String, Vec<String>>,
    #[cfg(test)]
    source_reads: usize,
}

impl ScopeGraph {
    pub(super) fn new(entries: &[ManifestEntry], now_ms: u64) -> Self {
        let mut stores: BTreeMap<PathBuf, StoreScope> = BTreeMap::new();
        let mut manifest_ids = HashSet::new();
        for entry in entries {
            manifest_ids.insert(entry.id.clone());
            let Some(topics_dir) = entry.path.parent() else {
                continue;
            };
            let store = stores
                .entry(topics_dir.to_path_buf())
                .or_insert_with(|| StoreScope {
                    topics_dir: topics_dir.to_path_buf(),
                    entries: HashSet::new(),
                    tombstoned: HashSet::new(),
                    cache: Mutex::new(StoreCache::default()),
                });
            store.entries.insert(entry.id.clone());
        }
        for store in stores.values_mut() {
            let tombstoned: HashSet<String> = read_tombstone_ids(&store.topics_dir)
                .into_iter()
                .filter(|id| !store.entries.contains(id))
                .collect();
            store.tombstoned = tombstoned;
        }
        Self {
            stores,
            manifest_ids,
            now_ms,
        }
    }

    pub(super) fn evaluate(
        &self,
        entry_path: &Path,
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
        let Some(topics_dir) = entry_path.parent() else {
            return EffectiveScope::Blocked;
        };
        let Some(store) = self.stores.get(topics_dir) else {
            return EffectiveScope::Blocked;
        };
        let mut cache = store
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut visiting = HashSet::new();
        let mut node_ids = BTreeSet::new();
        for source_id in derived_from {
            let resolved = self.resolve_source(store, source_id, &mut cache, &mut visiting);
            node_ids.extend(resolved.ids);
        }

        let mut scopes: Vec<&PreferenceScope> = Vec::new();
        for id in &node_ids {
            match cache.lookups.get(id) {
                Some(SourceLookup::Entry(snapshot)) => {
                    if let Some(scope) = &snapshot.preference_scope {
                        scopes.push(scope);
                    }
                }
                Some(SourceLookup::DeletedOrBroken) | None => return EffectiveScope::Blocked,
                Some(SourceLookup::ExternalLabel) => {}
            }
        }
        if let Some(scope) = preference_scope {
            scopes.push(scope);
        }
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

    fn resolve_source(
        &self,
        store: &StoreScope,
        id: &str,
        cache: &mut StoreCache,
        visiting: &mut HashSet<String>,
    ) -> ResolvedClosure {
        if let Some(cached) = cache.closures.get(id) {
            return ResolvedClosure {
                ids: cached.clone(),
                complete: true,
            };
        }
        if !visiting.insert(id.to_string()) {
            return ResolvedClosure {
                ids: Vec::new(),
                complete: false,
            };
        }
        let lookup = self.lookup_source(store, id, cache);
        let mut ids = BTreeSet::new();
        let mut complete = true;
        match lookup {
            SourceLookup::Entry(snapshot) => {
                for parent in &snapshot.derived_from {
                    let resolved = self.resolve_source(store, parent, cache, visiting);
                    complete &= resolved.complete;
                    ids.extend(resolved.ids);
                }
                ids.insert(id.to_string());
            }
            SourceLookup::DeletedOrBroken => {
                ids.insert(id.to_string());
            }
            SourceLookup::ExternalLabel => {}
        }
        visiting.remove(id);
        let ids: Vec<String> = ids.into_iter().collect();
        if complete {
            cache.closures.insert(id.to_string(), ids.clone());
        }
        ResolvedClosure { ids, complete }
    }

    fn lookup_source(&self, store: &StoreScope, id: &str, cache: &mut StoreCache) -> SourceLookup {
        if let Some(cached) = cache.lookups.get(id) {
            return cached.clone();
        }
        #[cfg(test)]
        {
            if is_valid_id(id) {
                cache.source_reads += 1;
            }
        }
        let lookup = self.read_source(store, id);
        cache.lookups.insert(id.to_string(), lookup.clone());
        lookup
    }

    fn read_source(&self, store: &StoreScope, id: &str) -> SourceLookup {
        if !is_valid_id(id) {
            return SourceLookup::ExternalLabel;
        }
        let path = store.topics_dir.join(format!("{id}.md"));
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.is_file() || meta.file_type().is_symlink() {
                    return SourceLookup::DeletedOrBroken;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    return SourceLookup::DeletedOrBroken;
                };
                let Ok(parsed) = MemoryEntry::from_topic_bytes(&bytes, id) else {
                    return SourceLookup::DeletedOrBroken;
                };
                if !parsed.is_active_at(self.now_ms) {
                    return SourceLookup::DeletedOrBroken;
                }
                SourceLookup::Entry(SourceSnapshot {
                    derived_from: parsed.derived_from,
                    preference_scope: parsed.preference_scope,
                })
            }
            Err(_) => {
                if self.manifest_ids.contains(id) || store.tombstoned.contains(id) {
                    SourceLookup::DeletedOrBroken
                } else {
                    SourceLookup::ExternalLabel
                }
            }
        }
    }
}

struct ResolvedClosure {
    ids: Vec<String>,
    complete: bool,
}

#[derive(Clone)]
struct SourceSnapshot {
    derived_from: Vec<String>,
    preference_scope: Option<PreferenceScope>,
}

#[derive(Clone)]
enum SourceLookup {
    Entry(SourceSnapshot),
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

fn read_tombstone_ids(topics_dir: &Path) -> Vec<String> {
    let Some(root) = topics_dir.parent() else {
        return Vec::new();
    };
    let path = root.join("state").join("tombstones.jsonl");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if let Ok(record) = serde_json::from_str::<crate::store::TombstoneRecord>(line) {
            ids.push(record.entry_id);
        }
    }
    ids
}

#[cfg(test)]
mod tests;
