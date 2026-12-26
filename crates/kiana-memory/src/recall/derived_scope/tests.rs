use std::collections::HashSet;
use std::path::PathBuf;

use super::{EffectiveScope, ScopeGraph};
use crate::config::{MemoryConfig, MemoryScope, ScopePaths};
use crate::entry::{MemoryEntryDraft, MemoryType, PreferenceScope, PreferenceUse, slugify};
use crate::service::{MemoryService, WriteSource, now_millis};
use crate::store::{ManifestEntry, MemoryStore, WriteBatch};

const INTERNAL_QUERY: &str = "@deliverable audience=internal\n内部周报：本周进展。";
const PUBLIC_QUERY: &str = "@deliverable audience=public\n对外周报：本周进展。";
const UNLABELLED_QUERY: &str = "请写本周周报。";

fn service_at(root: PathBuf, scope: MemoryScope) -> MemoryService {
    let paths = ScopePaths::at_root(scope, root);
    MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap())
}

fn add_entry(service: &MemoryService, name: &str, body: &str, derived_from: &[&str]) -> String {
    let mut draft =
        MemoryEntryDraft::new(name, format!("{name} description"), MemoryType::User, body);
    draft.derived_from = derived_from.iter().map(|id| (*id).to_string()).collect();
    service
        .apply(WriteBatch::new().add(draft), WriteSource::Tool)
        .unwrap();
    slugify(name)
}

fn audience_scope(audience: &str) -> PreferenceScope {
    PreferenceScope {
        original: format!("{audience} weekly report preference"),
        scene: None,
        topic: None,
        audience: Some(audience.to_string()),
        goal: None,
    }
}

fn set_scope(service: &MemoryService, id: &str, scope: PreferenceScope) {
    let revision = service.store().read_entry(id).unwrap().revision;
    service
        .set_preference_scope(id, revision, Some(scope))
        .unwrap();
}

fn merged_entries(project: &MemoryService, user: &MemoryService) -> Vec<ManifestEntry> {
    let project = project.store().scan_manifest().unwrap();
    let user = user.store().scan_manifest().unwrap();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut merged = Vec::new();
    for entry in project.entries {
        ids.insert(entry.id.clone());
        names.insert(entry.name.clone());
        merged.push(entry);
    }
    for entry in user.entries {
        if ids.contains(&entry.id) || names.contains(&entry.name) {
            continue;
        }
        ids.insert(entry.id.clone());
        names.insert(entry.name.clone());
        merged.push(entry);
    }
    merged
}

#[test]
fn same_source_id_resolves_within_the_entries_store() {
    let dir = tempfile::tempdir().unwrap();
    let project = service_at(dir.path().join("project-memory"), MemoryScope::Project);
    let user = service_at(dir.path().join("user-memory"), MemoryScope::User);
    let project_source = add_entry(&project, "Shared preference", "project copy", &[]);
    let user_source = add_entry(&user, "Shared preference", "user copy", &[]);
    assert_eq!(project_source, "shared-preference");
    assert_eq!(user_source, project_source);
    set_scope(&user, &user_source, audience_scope("internal"));
    let checklist = add_entry(
        &user,
        "User checklist",
        "derived checklist",
        &[user_source.as_str()],
    );
    let merged = merged_entries(&project, &user);
    let now_ms = now_millis();
    let graph = ScopeGraph::new(&merged, now_ms);
    let entry = merged
        .iter()
        .find(|entry| entry.id == checklist)
        .expect("user checklist should survive merged manifest dedupe");
    assert!(entry.preference_scope.is_none());

    assert!(matches!(
        graph.evaluate(
            &entry.path,
            &entry.derived_from,
            entry.preference_scope.as_ref(),
            INTERNAL_QUERY
        ),
        EffectiveScope::Applicable(PreferenceUse::Entire)
    ));
    assert!(matches!(
        graph.evaluate(
            &entry.path,
            &entry.derived_from,
            entry.preference_scope.as_ref(),
            PUBLIC_QUERY
        ),
        EffectiveScope::Blocked
    ));
    assert!(matches!(
        graph.evaluate(
            &entry.path,
            &entry.derived_from,
            entry.preference_scope.as_ref(),
            UNLABELLED_QUERY
        ),
        EffectiveScope::Blocked
    ));
}

#[test]
fn tombstones_are_scoped_to_the_entries_store() {
    let dir = tempfile::tempdir().unwrap();
    let project = service_at(dir.path().join("project-memory"), MemoryScope::Project);
    let user = service_at(dir.path().join("user-memory"), MemoryScope::User);
    let project_source = add_entry(&project, "Retired source", "project copy", &[]);
    let user_source = add_entry(&user, "Retired source", "user copy", &[]);
    assert_eq!(project_source, "retired-source");
    assert_eq!(user_source, project_source);
    user.forget(
        &user_source,
        "test removal",
        now_millis(),
        WriteSource::User,
    )
    .unwrap();
    let checklist = add_entry(
        &user,
        "User checklist",
        "derived checklist",
        &[user_source.as_str()],
    );
    let merged = merged_entries(&project, &user);
    let now_ms = now_millis();
    let graph = ScopeGraph::new(&merged, now_ms);
    let entry = merged
        .iter()
        .find(|entry| entry.id == checklist)
        .expect("user checklist should survive merged manifest dedupe");

    assert!(matches!(
        graph.evaluate(
            &entry.path,
            &entry.derived_from,
            entry.preference_scope.as_ref(),
            UNLABELLED_QUERY
        ),
        EffectiveScope::Blocked
    ));
}

#[test]
fn derived_chain_reads_each_source_once_across_candidate_evaluations() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_at(dir.path().join("memory"), MemoryScope::Project);
    let mut batch = WriteBatch::new();
    for index in 0..200 {
        let name = format!("chain-{index:03}");
        let mut draft = MemoryEntryDraft::new(
            &name,
            format!("{name} description"),
            MemoryType::User,
            "chain body",
        );
        if index > 0 {
            draft.derived_from = vec![format!("chain-{:03}", index - 1)];
        }
        batch = batch.add(draft);
    }
    service.apply(batch, WriteSource::Tool).unwrap();
    let manifest = service.store().scan_manifest().unwrap();
    assert_eq!(manifest.entries.len(), 200);
    let graph = ScopeGraph::new(&manifest.entries, now_millis());
    for entry in &manifest.entries {
        assert!(matches!(
            graph.evaluate(
                &entry.path,
                &entry.derived_from,
                entry.preference_scope.as_ref(),
                UNLABELLED_QUERY
            ),
            EffectiveScope::Unscoped
        ));
    }

    let topics_dir = service.store().paths().topics_dir.clone();
    let store = graph
        .stores
        .get(&topics_dir)
        .expect("store should be known");
    let cache = store.cache.lock().unwrap();
    assert_eq!(cache.source_reads, 199);
    assert_eq!(cache.closures.len(), 199);
}
