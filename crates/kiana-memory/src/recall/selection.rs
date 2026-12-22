use std::collections::{BTreeSet, HashMap, HashSet};

use tokio::time::timeout;

use crate::config::RecallConfig;
use crate::store::ManifestEntry;
use crate::sync_layers::MemoryLayer;

use super::render::layer_label;
use super::{
    DropReason, DroppedMemory, MemorySelector, RecallCandidate, RecallStrategy, ranking,
    read_fresh_entry,
};

pub(super) struct CandidateSet {
    pub(super) candidates: Vec<RecallCandidate>,
    pub(super) entries: HashMap<String, ManifestEntry>,
    pub(super) dropped: Vec<DroppedMemory>,
    pub(super) surfaced_count: usize,
}

impl CandidateSet {
    pub(super) fn new(
        manifest: Vec<ManifestEntry>,
        surfaced: &BTreeSet<(MemoryLayer, String)>,
        dismissed: HashSet<String>,
    ) -> Self {
        let mut candidates: Vec<RecallCandidate> = Vec::new();
        let mut entries: HashMap<String, ManifestEntry> = HashMap::new();
        let mut dropped = Vec::new();
        let mut surfaced_count = 0usize;
        let mut id_counts = HashMap::<String, usize>::new();
        for entry in &manifest {
            *id_counts.entry(entry.id.clone()).or_default() += 1;
        }
        for entry in manifest {
            if dismissed.contains(&entry.id) {
                dropped.push(DroppedMemory {
                    id: entry.id,
                    reason: DropReason::Dismissed,
                });
                continue;
            }
            if surfaced.contains(&(entry.layer, entry.id.clone())) {
                surfaced_count += 1;
                dropped.push(DroppedMemory {
                    id: entry.id,
                    reason: DropReason::AlreadySurfaced,
                });
                continue;
            }
            let mut candidate = RecallCandidate::from(&entry);
            if id_counts[&entry.id] > 1 {
                candidate.id = format!("{}:{}", layer_label(entry.layer), entry.id);
            }
            if let std::collections::hash_map::Entry::Vacant(slot) =
                entries.entry(candidate.id.clone())
            {
                slot.insert(entry);
                candidates.push(candidate);
            }
        }
        Self {
            candidates,
            entries,
            dropped,
            surfaced_count,
        }
    }
}

pub(super) struct Selection {
    pub(super) strategy: RecallStrategy,
    pub(super) ids: Vec<(String, f64)>,
    pub(super) fallback_reason: Option<String>,
}

pub(super) async fn select_candidates(
    query: &str,
    selector: Option<&dyn MemorySelector>,
    config: &RecallConfig,
    now_ms: u64,
    candidates: &[RecallCandidate],
    entries: &HashMap<String, ManifestEntry>,
    dropped: &mut Vec<DroppedMemory>,
) -> Selection {
    let provider_candidates: Vec<_> = candidates
        .iter()
        .filter(|candidate| now_ms < entries[&candidate.id].expires_at_ms)
        // A cached manifest may predate a suspension. Recheck before exposing
        // metadata to the provider as well as when loading the selected body.
        .filter(|candidate| {
            selector.is_none() || read_fresh_entry(&entries[&candidate.id], now_ms).is_ok()
        })
        .cloned()
        .collect();
    let model_selection =
        if let Some(selector) = selector.filter(|_| !provider_candidates.is_empty()) {
            Some(select_from_model(selector, query, &provider_candidates, config).await)
        } else {
            None
        };
    match model_selection {
        Some(Ok(ids)) => {
            dropped.extend(
                entries
                    .values()
                    .filter(|entry| now_ms >= entry.expires_at_ms)
                    .map(|entry| DroppedMemory {
                        id: entry.id.clone(),
                        reason: DropReason::Expired,
                    }),
            );
            let ranked: Vec<_> = ids
                .into_iter()
                .enumerate()
                .map(|(rank, id)| (id, 1.0 / (rank + 1) as f64))
                .collect();
            Selection {
                strategy: RecallStrategy::Model,
                ids: ranked,
                fallback_reason: None,
            }
        }
        fallback => {
            let mut reminders = Vec::new();
            let documents = candidates.iter().filter_map(|candidate| {
                let entry = entries.get(&candidate.id)?;
                if now_ms >= entry.expires_at_ms {
                    reminders.push((candidate, String::new()));
                    return None;
                }
                match read_fresh_entry(entry, now_ms) {
                    Ok(memory) if memory.requires_reverification => {
                        reminders.push((candidate, String::new()));
                        None
                    }
                    Ok(memory) => Some((candidate, memory.body)),
                    Err(reason) => {
                        dropped.push(DroppedMemory {
                            id: entry.id.clone(),
                            reason,
                        });
                        None
                    }
                }
            });
            // Relevance is for display. Sorting by it again here undoes coverage.
            // Stale reminders may fill spare slots but cannot displace live facts.
            let mut ids = ranking::select_scored(query, documents, usize::MAX);
            for (_, score) in &mut ids {
                *score /= 1.0 + *score;
            }
            ids.extend(
                ranking::select_scored(query, reminders.into_iter(), usize::MAX)
                    .into_iter()
                    .map(|(id, score)| (id, 0.1 * score / (1.0 + score))),
            );
            Selection {
                strategy: RecallStrategy::Heuristic,
                ids,
                fallback_reason: fallback.and_then(Result::err),
            }
        }
    }
}

async fn select_from_model(
    selector: &dyn MemorySelector,
    query: &str,
    candidates: &[RecallCandidate],
    config: &RecallConfig,
) -> Result<Vec<String>, String> {
    match timeout(config.provider_timeout, selector.select(query, candidates)).await {
        Ok(Ok(ids)) => Ok(ids),
        Ok(Err(error)) => Err(format!("selector error: {error}")),
        Err(_) => Err(format!(
            "The memory selector timed out after {} ms. The local search was used instead.",
            config.provider_timeout.as_millis()
        )),
    }
}
