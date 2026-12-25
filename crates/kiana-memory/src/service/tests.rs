use super::*;
use crate::config::ScopePaths;
use crate::entry::MemoryType;

fn service() -> (tempfile::TempDir, MemoryService) {
    service_with(MemoryConfig::default())
}

fn service_with(config: MemoryConfig) -> (tempfile::TempDir, MemoryService) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let store = MemoryStore::open(paths, config).unwrap();
    (dir, MemoryService::trusted(store))
}

#[test]
fn denied_write_creates_audit_and_no_entry() {
    let (_dir, trusted) = service();
    let service = MemoryService::new(
        trusted.store().clone(),
        Arc::new(DenyAllGate::new("no approval")),
    );
    let error = service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new("x", "d", MemoryType::User, "b")),
            WriteSource::Tool,
        )
        .unwrap_err();
    assert!(matches!(error, MemoryError::PermissionDenied { .. }));
    assert!(service.store().read_entry("x").is_err());
    let records = read_audit(&service.store().paths().audit_path).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, "rejected");
}

#[test]
fn write_redacts_secret_before_disk() {
    let (_dir, service) = service();
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "x",
                "d",
                MemoryType::User,
                "token=super-secret-value-1234567890",
            )),
            WriteSource::Tool,
        )
        .unwrap();
    let entry = service.store().read_entry("x").unwrap();
    assert!(!entry.body.contains("super-secret-value"));
    assert!(entry.body.contains("[REDACTED]"));
}

#[test]
fn audit_failure_is_not_silently_ignored() {
    let (_dir, service) = service();
    // 让 audit.jsonl 变成目录：打开追加必然失败。业务写入不能假装成功。
    std::fs::create_dir_all(&service.store().paths().audit_path).unwrap();
    let error = service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new("x", "d", MemoryType::User, "b")),
            WriteSource::Tool,
        )
        .expect_err("audit append failure must surface");
    assert!(matches!(error, MemoryError::Io { .. }), "{error}");
    assert!(service.store().list_entries().unwrap().is_empty());
    assert_eq!(service.store().load_snapshot().unwrap().revision, 0);
}

#[test]
fn rejected_maintenance_operations_are_audited() {
    let (_dir, trusted) = service();
    let service = MemoryService::new(
        trusted.store().clone(),
        Arc::new(DenyAllGate::new("no approval")),
    );
    let error = service.rebuild_index(1).unwrap_err();
    assert!(matches!(error, MemoryError::PermissionDenied { .. }));
    service
        .write_summary("summary", WriteSource::Extraction, 2, 0)
        .unwrap_err();
    let records = read_audit(&service.store().paths().audit_path).unwrap();
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(records.iter().all(|record| record.outcome == "rejected"));
    assert!(records.iter().any(|record| record.op == "add"));
}

#[test]
fn forget_store_error_is_audited() {
    let (_dir, service) = service();
    service
        .forget("missing", "cleanup", 1, WriteSource::User)
        .unwrap_err();
    let records = read_audit(&service.store().paths().audit_path).unwrap();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].op, "forget");
    assert_eq!(records[0].outcome, "rejected");
}

#[test]
fn concurrent_audit_appends_stay_well_formed() {
    // 八个写入排队落盘，慢磁盘会超过默认的 2 秒等锁上限。这里只验证记录完整，
    // 超时行为由 tests/lock_timeout.rs 验证。
    let (_dir, service) = service_with(MemoryConfig {
        lock_timeout: std::time::Duration::from_secs(60),
        ..MemoryConfig::default()
    });
    std::thread::scope(|scope| {
        for index in 0..8 {
            let service = service.clone();
            scope.spawn(move || {
                service
                    .apply(
                        WriteBatch::new().add(MemoryEntryDraft::new(
                            format!("entry-{index}"),
                            "concurrent",
                            MemoryType::User,
                            "body",
                        )),
                        WriteSource::Tool,
                    )
                    .unwrap();
            });
        }
    });
    let records = read_audit(&service.store().paths().audit_path).unwrap();
    assert_eq!(records.len(), 8, "{records:?}");
    assert!(records.iter().all(|record| record.outcome == "applied"));
}

#[test]
fn forget_and_summary_rollback_on_audit_failure_and_old_extractions_cannot_republish() {
    let (_dir, service) = service();
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "remembered",
                "d",
                MemoryType::User,
                "body",
            )),
            WriteSource::User,
        )
        .unwrap();
    let store = service.store();
    let paths = store.paths();
    let generation = store.deletion_generation().unwrap();
    service
        .write_summary("previous summary", WriteSource::Extraction, 1, generation)
        .unwrap();
    let id = store.list_entries().unwrap().remove(0).id;
    let revision = store.load_snapshot().unwrap().revision;
    let old_audit = paths.audit_path.with_extension("saved");
    std::fs::rename(&paths.audit_path, &old_audit).unwrap();
    std::fs::create_dir(&paths.audit_path).unwrap();
    service
        .forget(&id, "requested", 2, WriteSource::User)
        .unwrap_err();
    assert_eq!(store.load_snapshot().unwrap().revision, revision);
    assert_eq!(store.deletion_generation().unwrap(), generation);
    assert!(store.read_entry(&id).is_ok());
    assert_eq!(
        store.read_summary().unwrap().as_deref(),
        Some("previous summary")
    );
    std::fs::remove_dir(&paths.audit_path).unwrap();
    std::fs::rename(&old_audit, &paths.audit_path).unwrap();
    service
        .forget(&id, "requested", 3, WriteSource::User)
        .unwrap();
    service
        .write_summary("stale summary", WriteSource::Extraction, 4, generation)
        .unwrap_err();
    assert!(store.read_summary().unwrap().is_none());
}
