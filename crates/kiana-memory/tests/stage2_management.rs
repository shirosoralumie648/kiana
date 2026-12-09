use std::fs;
use std::sync::Arc;

use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryError, MemoryPreset, MemoryScope, MemoryService,
    MemoryStore, MemoryType, RememberOptions, RememberOutcome, ScopePaths, TrustedGate, WriteBatch,
    WriteReceiptCapsule, WriteSource, read_tombstones,
};
use tempfile::TempDir;

fn service(dir: &TempDir, config: MemoryConfig) -> MemoryService {
    let paths = ScopePaths::at_root(MemoryScope::User, dir.path().join("memory"));
    MemoryService::new(
        MemoryStore::open(paths, config).unwrap(),
        Arc::new(TrustedGate),
    )
}

fn memory(title: &str, body: &str) -> MemoryEntryDraft {
    MemoryEntryDraft::new(title, "A working preference", MemoryType::User, body)
}

fn committed(outcome: RememberOutcome) -> WriteReceiptCapsule {
    let RememberOutcome::Committed(receipt) = outcome else {
        panic!("write was not committed");
    };
    receipt
}

#[test]
fn balanced_default_supports_undo_update_and_tombstoned_undo_addition() {
    let dir = tempfile::tempdir().unwrap();
    let defaults = MemoryConfig::default();
    assert_eq!(defaults.preset, MemoryPreset::Balanced);
    assert!(defaults.auto_extraction_enabled());
    let service = service(&dir, defaults);
    let receipt = committed(service.remember(memory("回复规范", "先给结论")).unwrap());
    let added = &receipt.entries[0];
    assert!(!added.updated);
    assert_eq!(service.search("给结论").unwrap()[0].id, added.id);
    let updated = committed(
        service
            .remember_with(
                memory("回复规范", "先列关键数据"),
                RememberOptions {
                    target_id: Some(added.id.clone()),
                    ..Default::default()
                },
            )
            .unwrap(),
    );
    assert!(updated.entries[0].updated);
    assert!(updated.entries[0].revision > added.revision);
    assert!(matches!(
        service.undo(&added.undo_id),
        Err(MemoryError::PinnedEntryChanged { .. })
    ));
    service.undo(&updated.entries[0].undo_id).unwrap();
    assert_eq!(service.search("给结论").unwrap().len(), 1);

    let other = committed(
        service
            .remember(memory("Formatting", "Use compact lists"))
            .unwrap(),
    );
    service.undo(&other.entries[0].undo_id).unwrap();
    assert!(service.search("compact").unwrap().is_empty());
    assert_eq!(
        read_tombstones(&service.store().paths().tombstone_path).unwrap()[0].entry_id,
        other.entries[0].id
    );
    assert!(!service.drain_write_receipts().is_empty());
    assert!(service.drain_write_receipts().is_empty());
}

#[test]
fn pending_writes_are_redacted_and_cannot_commit_against_a_changed_base() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(
        &dir,
        MemoryConfig::for_workspace(MemoryPreset::Strict, true),
    );
    let options = RememberOptions {
        source: WriteSource::Tool,
        ..Default::default()
    };
    let RememberOutcome::Pending(pending) = service
        .remember_with(
            memory(
                "Credential guidance",
                "The old example said password=never-store-this",
            ),
            options.clone(),
        )
        .unwrap()
    else {
        panic!("strict tool write should be staged")
    };
    assert!(pending.body_preview.contains("[REDACTED]"));
    assert!(!pending.body_preview.contains("never-store-this"));
    assert!(service.search("Credential").unwrap().is_empty());
    assert_eq!(service.pending_approvals(), std::slice::from_ref(&pending));

    service
        .remember(memory("Scope changed", "Prefer local state"))
        .unwrap();
    assert!(matches!(
        service.approve_pending(&pending.id),
        Err(MemoryError::RevisionConflict { .. })
    ));
    let RememberOutcome::Pending(pending) = service
        .remember_with(memory("Tool guidance", "Prefer fast checks"), options)
        .unwrap()
    else {
        panic!("strict tool write should be staged")
    };
    let receipt = service.approve_pending(&pending.id).unwrap();
    assert_eq!(receipt.entries[0].title, "Tool guidance");
    assert!(service.approve_pending(&pending.id).is_err());
}

#[test]
fn workspace_preset_is_fail_closed_even_with_an_allowing_gate() {
    let dir = tempfile::tempdir().unwrap();
    let config = MemoryConfig::for_workspace(MemoryPreset::Balanced, false);
    assert!(config.reads_enabled());
    assert!(!config.auto_extraction_enabled());
    let service = service(&dir, config);
    let path = &service.store().paths().root;
    assert!(
        service
            .remember(memory("No write", "Forbidden in this workspace"))
            .is_err()
    );
    assert!(
        service
            .apply(
                WriteBatch::new().add(memory("No bypass", "Forbidden")),
                WriteSource::Tool
            )
            .is_err()
    );
    assert!(service.search("").unwrap().is_empty());
    assert!(!path.exists());

    let disabled = MemoryConfig::for_workspace(MemoryPreset::Off, true);
    assert!(!disabled.reads_enabled());
    assert!(!disabled.writes_enabled());
}

#[test]
fn clear_removes_topics_and_summary_while_preserving_tombstones() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir, MemoryConfig::default());
    let added = committed(service.remember(memory("A", "first topic")).unwrap());
    service.remember(memory("B", "second topic")).unwrap();
    let paths = service.store().paths();
    fs::write(&paths.summary_path, "a generated summary").unwrap();
    let report = service.clear("cleanup").unwrap();
    assert_eq!(report.removed.len(), 2);
    assert_eq!(read_tombstones(&paths.tombstone_path).unwrap().len(), 2);
    assert!(!paths.summary_path.exists());
    assert!(service.search("").unwrap().is_empty());
    assert!(service.undo(&added.entries[0].undo_id).is_err());
    let fresh = committed(service.remember(memory("A", "a new topic")).unwrap());
    assert_ne!(fresh.entries[0].id, added.entries[0].id);
}
