//! A local, editable recall selection over fresh entries in the current manifest.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewTopic {
    pub id: String,
    pub title: String,
    pub layer: MemoryLayer,
    pub revision: u64,
    pub mtime: SystemTime,
}

impl RecallSession {
    /// List candidates eligible for manual recall. Existing per-session dedup is preserved.
    pub fn preview_topics(&self, manifest: &Manifest, query: &str) -> Vec<PreviewTopic> {
        let now = crate::service::now_millis();
        let mut anchors = anchors::AnchorState::new(self.workspace.as_deref(), None, manifest);
        let scope_graph = super::derived_scope::ScopeGraph::new(&manifest.entries, now);
        manifest
            .entries
            .iter()
            .filter(|entry| {
                !self.dismissed.contains(&entry.id)
                    && !self
                        .surfaced_by_layer
                        .contains(&(entry.layer, entry.id.clone()))
            })
            .filter(|entry| {
                load_fresh(entry, now, &mut anchors, 0, query, &scope_graph)
                    .is_ok_and(|memory| !memory.requires_reverification)
            })
            .map(|entry| PreviewTopic {
                id: entry.id.clone(),
                title: entry.name.clone(),
                layer: entry.layer,
                revision: entry.revision,
                mtime: entry.mtime,
            })
            .collect()
    }

    /// Rerender the ordered choice using only the frozen, still-eligible versions.
    pub fn render_preview(
        &mut self,
        manifest: &Manifest,
        topics: &[PreviewTopic],
        query: &str,
        config: &RecallConfig,
        commit: bool,
    ) -> (Option<MemoryContextMessage>, Vec<RecalledMemory>) {
        let now = crate::service::now_millis();
        let mut anchors = anchors::AnchorState::new(self.workspace.as_deref(), None, manifest);
        let scope_graph = super::derived_scope::ScopeGraph::new(&manifest.entries, now);
        let mut seen = BTreeSet::new();
        let chosen = topics
            .iter()
            .filter(|topic| seen.insert((topic.layer, topic.id.clone())))
            .filter(|topic| {
                !self.dismissed.contains(&topic.id)
                    && !self
                        .surfaced_by_layer
                        .contains(&(topic.layer, topic.id.clone()))
            })
            .filter_map(|topic| {
                let entry = manifest.entries.iter().find(|entry| {
                    entry.layer == topic.layer
                        && entry.id == topic.id
                        && entry.revision == topic.revision
                        && entry.mtime == topic.mtime
                })?;
                let memory = load_fresh(entry, now, &mut anchors, 0, query, &scope_graph).ok()?;
                (!memory.requires_reverification).then_some(memory)
            })
            .take(config.max_selected)
            .collect();
        let (message, selected, _) = render_context(chosen, config.token_budget);
        if commit {
            for memory in selected
                .iter()
                .filter(|memory| memory.applicability.is_none())
            {
                self.surfaced.insert(memory.id.clone());
                self.surfaced_by_layer
                    .insert((memory.layer, memory.id.clone()));
            }
        }
        (message, selected)
    }
}
