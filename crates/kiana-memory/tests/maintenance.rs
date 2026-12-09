use std::fs;
use std::path::Path;
use std::sync::Arc;

use kiana_memory::{
    DenyAllGate, MEMORY_TTL_MS, MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope,
    MemoryService, MemoryStatus, MemoryStore, MemoryType, ScopePaths, WriteBatch, WriteSource,
    maintenance::DreamConflict, now_millis,
};

fn service(root: &Path) -> MemoryService {
    let store = MemoryStore::open(
        ScopePaths::at_root(MemoryScope::User, root),
        MemoryConfig::default(),
    )
    .unwrap();
    MemoryService::trusted(store)
}

fn add_entries(service: &MemoryService, entries: &[(&str, &str)]) -> Vec<String> {
    let batch = entries
        .iter()
        .fold(WriteBatch::new(), |batch, (name, body)| {
            batch.add(MemoryEntryDraft::new(*name, *name, MemoryType::User, *body))
        });
    service
        .apply(batch, WriteSource::User)
        .unwrap()
        .applied
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

#[test]
fn migrates_claude_topics_and_standalone_index_with_redaction_and_idempotence() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("claude");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("MEMORY.md"),
        "# Memory\n- [Deployment preferences](deploy.md)\n\nStandalone notes from Claude.\n",
    )
    .unwrap();
    fs::write(source.join("deploy.md"), "---\nname: 'Deployment preferences'\n\n# hand-edited\ndescription: Prefer verified builds\ntype: feedback\n---\nVerify deployments\n\nWhy: outages are expensive\nHow to apply: run smoke tests\n").unwrap();
    fs::write(source.join("plain.md"), "---\nname: Plain project note\ndescription: Old deployment description\ntype: project\n---\nHistorical notes with password=very-secret-migrated-value\n").unwrap();
    fs::write(source.join("broken.md"), "---\nname: Missing delimiter\n").unwrap();

    let service = service(&dir.path().join("kiana"));
    let first = service.import_markdown_dir(&source).unwrap();
    let write = first.write.unwrap();
    assert_eq!(write.applied.len(), 3);
    assert_eq!(write.redactions, 1);
    assert_eq!(first.reclassified_as_reference, [Path::new("plain.md")]);
    assert_eq!(first.skipped[0].path, Path::new("broken.md"));
    let entries = service.store().list_entries().unwrap();
    assert_eq!(
        entries
            .iter()
            .find(|entry| entry.name == "Deployment preferences")
            .unwrap()
            .mtype,
        MemoryType::Feedback
    );
    let plain = entries
        .iter()
        .find(|entry| entry.name == "Plain project note")
        .unwrap();
    assert_eq!(plain.mtype, MemoryType::Reference);
    assert!(plain.body.contains("password=[REDACTED]"));
    assert!(plain.created_at_ms.is_some());
    let index = entries
        .iter()
        .find(|entry| entry.name == "Imported MEMORY.md")
        .unwrap();
    assert!(index.body.contains("Standalone notes from Claude."));
    assert!(!index.body.contains("deploy.md"));
    let again = service.import_markdown_dir(&source).unwrap();
    assert!(again.write.is_none());
    assert_eq!(again.already_present.len(), 3);
}

#[test]
fn migration_obeys_the_configured_write_gate() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("MEMORY.md"), "A note to import").unwrap();

    let store = service(&dir.path().join("kiana")).store().clone();
    let denied = MemoryService::new(store, Arc::new(DenyAllGate::default()));
    assert!(matches!(
        denied.import_markdown_dir(source),
        Err(MemoryError::PermissionDenied { .. })
    ));
    assert!(denied.store().list_entries().unwrap().is_empty());
}

#[test]
fn exports_portable_markdown_that_the_importer_can_read() {
    let dir = tempfile::tempdir().unwrap();
    let original = service(&dir.path().join("original"));
    let ids = add_entries(
        &original,
        &[
            ("Useful", "Run deterministic tests."),
            ("Local", "Read /home/alice/private/config."),
        ],
    );

    let bundle = original.export_portable_bundle().unwrap();
    assert_eq!(bundle.files.len(), 2);
    assert_eq!(bundle.omitted, [ids[1].clone()]);
    assert!(
        bundle
            .files
            .values()
            .all(|file| !file.contains("/home/alice/"))
    );
    let shared_dir = dir.path().join("bundle");
    for (relative, contents) in bundle.files {
        let file = shared_dir.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }
    let destination = service(&dir.path().join("destination"));
    let result = destination.import_markdown_dir(shared_dir).unwrap();
    assert_eq!(result.write.unwrap().applied.len(), 1);
    assert_eq!(
        destination.store().read_entry(&ids[0]).unwrap().body,
        "Run deterministic tests."
    );
}

#[test]
fn portable_export_rejects_device_topics_even_through_an_unbound_alias() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::device_for(dir.path(), "device-1").unwrap();
    let alias = ScopePaths::at_root(MemoryScope::User, &paths.root);
    let device = MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
    add_entries(&device, &[("Device detail", "Docker is available.")]);
    assert!(matches!(
        device.export_portable_bundle(),
        Err(MemoryError::PermissionDenied { .. })
    ));

    let opened_as_user = MemoryStore::open(alias, MemoryConfig::default());
    if let Ok(store) = opened_as_user {
        assert!(
            MemoryService::trusted(store)
                .export_portable_bundle()
                .is_err()
        );
    } else {
        assert!(matches!(
            opened_as_user,
            Err(MemoryError::InvalidArgument(_))
        ));
    }
}

#[test]
fn doctor_reports_corruption_without_creating_backups() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path());
    let ids = add_entries(
        &service,
        &[("Clean", "A good note"), ("Broken", "A damaged note")],
    );
    let paths = service.store().paths();
    let broken = paths.entry_path(&ids[1]);
    fs::write(&broken, "missing frontmatter").unwrap();
    fs::write(&paths.index_path, "broken index").unwrap();
    fs::write(&paths.extraction_state_path, "{").unwrap();

    let report = service.doctor(now_millis()).unwrap();
    assert_eq!(report.statuses[&ids[0]], MemoryStatus::Fresh);
    assert!(report.used_bytes > 0 && report.used_bytes < report.max_bytes);
    assert!(report.index.present);
    assert!(!report.extraction.backed_off);
    assert_eq!(report.issues.len(), 3);
    assert!(!paths.topics_dir.join("broken.md.bak").exists());
    assert!(!paths.root.join("MEMORY.md.bak").exists());
    assert!(!paths.state_dir.join("extraction.json.bak").exists());
}

#[test]
fn dream_consolidates_duplicates_and_expires_candidates_without_erasing_them() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(dir.path());
    let ids = add_entries(
        &service,
        &[
            ("A preferred note", "Run contract tests."),
            ("B alternate title", "Run contract tests.\n"),
            ("Build strategy", "Use tooling A."),
            ("build strategy", "Use tooling B."),
            ("Expired note", "An expired process."),
        ],
    );
    let now = now_millis();
    let mut expired = service.store().read_entry(&ids[4]).unwrap();
    expired.last_verified_at_ms = Some(now - MEMORY_TTL_MS);
    expired.ttl_started_at_ms = Some(now - MEMORY_TTL_MS);
    fs::write(
        service.store().paths().entry_path(&ids[4]),
        expired.to_file_bytes(),
    )
    .unwrap();

    let report = service.dream_consolidate(now).unwrap();
    assert_eq!(report.merged_duplicates.len(), 1);
    assert_eq!(report.merged_duplicates[0].kept_id, ids[0]);
    assert_eq!(report.merged_duplicates[0].archived_id, ids[1]);
    assert_eq!(report.expired_ids, [ids[4].clone()]);
    assert_eq!(report.pruned_expired_ids, [ids[4].clone()]);
    assert_eq!(
        report.unresolved_conflicts,
        [DreamConflict::DifferentContent(vec![
            ids[2].clone(),
            ids[3].clone()
        ])]
    );
    assert!(report.index_changed);
    let duplicate = service.store().read_entry(&ids[1]).unwrap();
    assert_eq!(duplicate.superseded_by.as_deref(), Some(ids[0].as_str()));
    let index = fs::read_to_string(&service.store().paths().index_path).unwrap();
    assert!(!index.contains(&format!("{}.md", ids[1])));
    assert!(!index.contains(&format!("{}.md", ids[4])));
    assert!(service.store().read_entry(&ids[4]).is_ok());
    let repeat = service.dream_consolidate(now).unwrap();
    assert!(repeat.merged_duplicates.is_empty());
    assert!(repeat.pruned_expired_ids.is_empty());
    assert!(!repeat.index_changed);

    let mut replaced = service.store().read_entry(&ids[2]).unwrap();
    replaced.superseded_by = Some(ids[3].clone());
    fs::write(
        service.store().paths().entry_path(&ids[2]),
        replaced.to_file_bytes(),
    )
    .unwrap();
    let reconciled = service.dream_consolidate(now).unwrap();
    assert!(reconciled.unresolved_conflicts.is_empty());
    assert!(
        reconciled
            .resolved_supersessions
            .iter()
            .any(|resolution| resolution.archived_id == ids[2] && resolution.kept_id == ids[3])
    );
    let index = fs::read_to_string(&service.store().paths().index_path).unwrap();
    assert!(!index.contains(&format!("{}.md", ids[2])));
}
