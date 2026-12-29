//! 治理验收：快照冻结、审批 pin、forget 墓碑/级联、审计与权限 gate。

use std::sync::Arc;

use kiana_memory::{
    DenyAllGate, MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope, MemoryService,
    MemorySession, MemoryStore, MemoryType, RecallConfig, RecallSession, ScopePaths, WriteBatch,
    WriteSource, read_audit, read_tombstones, slugify,
};

struct Fixture {
    _dir: tempfile::TempDir,
    service: MemoryService,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    Fixture {
        _dir: dir,
        service: MemoryService::trusted(store),
    }
}

fn user(name: &str, description: &str, body: &str) -> MemoryEntryDraft {
    MemoryEntryDraft::new(name, description, MemoryType::User, body)
}

fn derived(name: &str, body: &str, sources: &[String]) -> MemoryEntryDraft {
    let mut entry = user(name, name, body);
    entry.derived_from = sources.to_vec();
    entry
}

#[tokio::test]
async fn source_correction_marks_the_derived_closure_without_deleting_independent_facts() {
    let fixture = fixture();
    let a = slugify("database decision");
    let d = slugify("backup policy");
    let b = slugify("deployment overview");
    let c = slugify("handoff summary");
    fixture
        .service
        .apply(
            WriteBatch::new()
                .add(user("database decision", "source", "Use PostgreSQL 14."))
                .add(user(
                    "backup policy",
                    "source",
                    "Keep daily backups for 30 days.",
                ))
                .add(derived(
                    "deployment overview",
                    "Use PostgreSQL 14. Keep daily backups for 30 days.",
                    &[a.clone(), d.clone()],
                ))
                .add(derived(
                    "handoff summary",
                    "The deployment overview uses PostgreSQL 14 and daily backups.",
                    std::slice::from_ref(&b),
                )),
            WriteSource::Tool,
        )
        .unwrap();

    std::fs::write(
        &fixture.service.store().paths().summary_path,
        "PostgreSQL 14",
    )
    .unwrap();
    fixture
        .service
        .apply(
            WriteBatch::new().replace(
                a.clone(),
                user("database decision", "source", "Use PostgreSQL 16."),
            ),
            WriteSource::Tool,
        )
        .unwrap();

    let store = fixture.service.store();
    assert!(store.read_summary().unwrap().is_none());
    let overview = store.read_entry(&b).unwrap();
    let handoff = store.read_entry(&c).unwrap();
    let backup = store.read_entry(&d).unwrap();
    assert!(overview.requires_reverification);
    assert!(handoff.requires_reverification);
    assert!(!backup.requires_reverification);
    assert!(overview.body.contains("Keep daily backups for 30 days"));
    assert!(handoff.body.contains("daily backups"));

    fixture.service.revalidate(&b, 100).unwrap();
    assert!(!store.read_entry(&b).unwrap().requires_reverification);
    assert!(store.read_entry(&c).unwrap().requires_reverification);

    let report = RecallSession::new()
        .recall(store, "handoff summary", None, &RecallConfig::default())
        .await
        .unwrap();
    let recalled = report
        .selected
        .iter()
        .find(|memory| memory.id == c)
        .expect("dependent summary remains inspectable");
    assert!(recalled.requires_reverification);
    assert!(recalled.body.is_empty());
    assert!(
        report
            .message
            .unwrap()
            .content
            .contains("recorded source changed")
    );
}

#[test]
fn failed_or_metadata_only_source_write_does_not_invalidate_dependents() {
    let fixture = fixture();
    let source = slugify("database decision");
    let dependent = slugify("deployment overview");
    fixture
        .service
        .apply(
            WriteBatch::new()
                .add(user("database decision", "source", "Use PostgreSQL 14."))
                .add(derived(
                    "deployment overview",
                    "Use PostgreSQL 14 for the test environment.",
                    std::slice::from_ref(&source),
                )),
            WriteSource::Tool,
        )
        .unwrap();

    let failed = fixture.service.apply(
        WriteBatch::new()
            .replace(
                source.clone(),
                user("database decision", "source", "Use PostgreSQL 16."),
            )
            .remove("missing-entry"),
        WriteSource::Tool,
    );
    assert!(failed.is_err());
    assert!(
        !fixture
            .service
            .store()
            .read_entry(&dependent)
            .unwrap()
            .requires_reverification
    );

    fixture
        .service
        .apply(
            WriteBatch::new().replace(
                source,
                user(
                    "database decision",
                    "updated description only",
                    "Use PostgreSQL 14.",
                ),
            ),
            WriteSource::Tool,
        )
        .unwrap();
    assert!(
        !fixture
            .service
            .store()
            .read_entry(&dependent)
            .unwrap()
            .requires_reverification
    );
}

#[test]
fn snapshot_is_frozen_mid_session_and_refreshes_after_compaction() {
    let fixture = fixture();
    let mut session = MemorySession::load(fixture.service.clone()).unwrap();
    let before = session.system_prompt_index().to_string();
    assert!(!before.is_empty());

    session
        .apply(
            WriteBatch::new().add(user("fresh", "new entry", "body")),
            WriteSource::Tool,
        )
        .unwrap();

    assert_eq!(session.system_prompt_index(), before);
    let disk = fixture.service.store().load_snapshot().unwrap();
    assert_eq!(disk.revision, 1);
    assert!(disk.index.contains("fresh"));

    let change = session.after_compaction().unwrap();
    assert!(change.changed);
    assert_eq!(change.previous_revision, 0);
    assert_eq!(change.new_revision, 1);
    assert!(session.system_prompt_index().contains("fresh"));
}

#[test]
fn write_previews_and_reports_redaction_without_echoing_values() {
    let fixture = fixture();
    let batch = WriteBatch::new().add(user(
        "credential note",
        "api_key=sk-ant-abcdefghijklmnopqrstuvwxyz012345",
        "password=hunter2 and password=other-secret",
    ));
    let preview = fixture.service.preview_redaction(&batch);
    assert_eq!(preview.replacements, 3);
    assert_eq!(preview.kinds, ["anthropic_key", "secret_assignment"]);
    let notice = preview.notice().unwrap();
    assert!(notice.contains("3 potential secrets"));
    assert!(notice.contains("kiana memory audit --json"));
    assert!(!notice.contains("hunter2"));
    assert!(!notice.contains("other-secret"));
    assert!(fixture.service.store().list_entries().unwrap().is_empty());

    let report = fixture.service.apply(batch, WriteSource::Tool).unwrap();
    assert_eq!(report.redaction_summary, preview);
    assert_eq!(report.redactions, preview.replacements);
    let id = &report.applied[0].id;
    let entry = fixture.service.store().read_entry(id).unwrap();
    assert_eq!(entry.description, "api_key=[REDACTED_API_KEY]");
    assert_eq!(entry.body, "password=[REDACTED] and password=[REDACTED]");
    let records = read_audit(&fixture.service.store().paths().audit_path).unwrap();
    assert_eq!(records[0].redactions, 3);

    let patch = WriteBatch::new().patch(id, "and", "followed by");
    assert!(fixture.service.preview_redaction(&patch).notice().is_none());
    let report = fixture.service.apply(patch, WriteSource::Tool).unwrap();
    assert!(report.redaction_summary.notice().is_none());
}

#[test]
fn assembled_patch_is_redacted_and_reports_the_change() {
    let fixture = fixture();
    let created = fixture
        .service
        .apply(
            WriteBatch::new().add(user("patch", "patch entry", "password=[REDACTED]")),
            WriteSource::Tool,
        )
        .unwrap();
    let id = &created.applied[0].id;
    let patch = WriteBatch::new().patch(id, "[REDACTED]", "hunter2");
    assert!(fixture.service.preview_redaction(&patch).notice().is_none());
    let report = fixture.service.apply(patch, WriteSource::Tool).unwrap();
    assert_eq!(report.redaction_summary.replacements, 1);
    assert_eq!(report.redaction_summary.kinds, ["secret_assignment"]);
    assert!(
        report
            .redaction_summary
            .notice()
            .unwrap()
            .contains("1 potential secret.")
    );
    let entry = fixture.service.store().read_entry(id).unwrap();
    assert_eq!(entry.body, "password=[REDACTED]");
}

#[test]
fn approval_and_tombstone_writes_report_their_redactions() {
    let fixture = fixture();
    let created = fixture
        .service
        .apply(
            WriteBatch::new().add(user("approval", "example", "original body")),
            WriteSource::Tool,
        )
        .unwrap();
    let id = &created.applied[0].id;
    let staged = fixture
        .service
        .stage_replace(
            id,
            "",
            user("approval", "example", "token=reviewed-secret"),
            1,
            WriteSource::Tool,
        )
        .unwrap();
    let approved = fixture.service.approve(&staged, 2).unwrap();
    assert_eq!(approved.redaction_summary.replacements, 1);
    assert_eq!(approved.redaction_summary.kinds, ["secret_assignment"]);
    let forgotten = fixture
        .service
        .forget(id, "retiring password=old-password", 3, WriteSource::User)
        .unwrap();
    assert_eq!(forgotten.redaction_summary.replacements, 1);
    assert!(forgotten.redaction_summary.notice().is_some());
    let records = read_tombstones(&fixture.service.store().paths().tombstone_path).unwrap();
    assert_eq!(records[0].reason, "retiring password=[REDACTED]");
}

#[test]
fn approval_pins_full_entry_bytes_and_rejects_toctou_changes() {
    let fixture = fixture();
    fixture
        .service
        .apply(
            WriteBatch::new().add(user("rule", "the rule", "old rule")),
            WriteSource::Tool,
        )
        .unwrap();
    let id = slugify("rule");

    let staged = fixture
        .service
        .stage_replace(
            &id,
            "old",
            user("rule", "the rule", "new rule"),
            1,
            WriteSource::Tool,
        )
        .unwrap();

    // 审批期间另一个写入改了同一条目。
    fixture
        .service
        .apply(
            WriteBatch::new().replace(id.clone(), user("rule", "the rule", "changed rule")),
            WriteSource::Tool,
        )
        .unwrap();

    let error = fixture.service.approve(&staged, 2).unwrap_err();
    assert!(matches!(error, MemoryError::PinnedEntryChanged { .. }));
    assert_eq!(
        fixture.service.store().read_entry(&id).unwrap().body,
        "changed rule"
    );

    // 未变化时按 pinned 字节应用成功。
    let staged = fixture
        .service
        .stage_replace(
            &id,
            "changed",
            user("rule", "the rule", "approved rule"),
            3,
            WriteSource::Tool,
        )
        .unwrap();
    fixture.service.approve(&staged, 4).unwrap();
    assert_eq!(
        fixture.service.store().read_entry(&id).unwrap().body,
        "approved rule"
    );
}

#[test]
fn staging_is_read_only_and_approval_is_the_gated_write() {
    let fixture = fixture();
    fixture
        .service
        .apply(
            WriteBatch::new().add(user("entry", "desc", "old body")),
            WriteSource::Tool,
        )
        .unwrap();
    let service = MemoryService::new(
        fixture.service.store().clone(),
        Arc::new(DenyAllGate::new("user has not approved")),
    );
    let staged = service
        .stage_replace(
            &slugify("entry"),
            "old",
            user("entry", "desc", "new body"),
            1,
            WriteSource::Tool,
        )
        .unwrap();
    let error = service.approve(&staged, 2).unwrap_err();
    assert!(matches!(error, MemoryError::PermissionDenied { .. }));
    assert_eq!(
        fixture
            .service
            .store()
            .read_entry(&slugify("entry"))
            .unwrap()
            .body,
        "old body"
    );
}

#[test]
fn two_approvals_based_on_the_same_pinned_bytes_cannot_both_apply() {
    let fixture = fixture();
    fixture
        .service
        .apply(
            WriteBatch::new().add(user("rule", "the rule", "pinned body")),
            WriteSource::Tool,
        )
        .unwrap();
    let id = slugify("rule");
    let first = fixture
        .service
        .stage_replace(
            &id,
            "pinned",
            user("rule", "the rule", "first approved body"),
            1,
            WriteSource::Tool,
        )
        .unwrap();
    let second = fixture
        .service
        .stage_replace(
            &id,
            "pinned",
            user("rule", "the rule", "second approved body"),
            2,
            WriteSource::Tool,
        )
        .unwrap();
    fixture.service.approve(&first, 3).unwrap();
    let error = fixture.service.approve(&second, 4).unwrap_err();
    assert!(matches!(error, MemoryError::PinnedEntryChanged { .. }));
    assert_eq!(
        fixture.service.store().read_entry(&id).unwrap().body,
        "first approved body"
    );
}

#[test]
fn forget_writes_body_scrubbed_tombstones_and_cascades_derived_entries() {
    let fixture = fixture();
    let source = "source entry";
    let derived = "derived entry";
    fixture
        .service
        .apply(
            WriteBatch::new()
                .add(user(source, "source", "source body with private detail"))
                .add(MemoryEntryDraft {
                    name: derived.into(),
                    description: "derived".into(),
                    mtype: MemoryType::User,
                    body: "derived body".into(),
                    derived_from: vec![slugify(source)],
                    source_key: None,
                })
                .add(user("unrelated", "keep", "keep body")),
            WriteSource::Tool,
        )
        .unwrap();

    let report = fixture
        .service
        .forget(
            &slugify(source),
            "user asked to forget",
            42,
            WriteSource::User,
        )
        .unwrap();
    assert_eq!(report.removed.len(), 2);
    assert!(
        report
            .removed
            .iter()
            .any(|entry| entry.id == slugify(source) && entry.reason == "user asked to forget")
    );
    assert!(
        report
            .removed
            .iter()
            .any(|entry| entry.id == slugify(derived)
                && entry.reason == format!("derived_from:{}", slugify(source)))
    );

    let remaining = fixture.service.store().list_entries().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].name, "unrelated");

    let tombstones = read_tombstones(&fixture.service.store().paths().tombstone_path).unwrap();
    assert_eq!(tombstones.len(), 2);
    let source_tombstone = tombstones
        .iter()
        .find(|record| record.entry_id == slugify(source))
        .unwrap();
    assert_eq!(source_tombstone.cascaded, vec![slugify(derived)]);
    assert!(!source_tombstone.body_digest.is_empty());
    let serialized = kiana_json::stringify(&serde_json::to_value(&tombstones).unwrap());
    assert!(!serialized.contains("source body with private detail"));

    let audit = read_audit(&fixture.service.store().paths().audit_path).unwrap();
    let forget_records: Vec<_> = audit
        .iter()
        .filter(|record| record.op == "forget" && record.outcome == "applied")
        .collect();
    assert_eq!(forget_records.len(), 2);
}

#[test]
fn hostile_gate_blocks_write_and_audits_the_rejection() {
    let fixture = fixture();
    let service = MemoryService::new(
        fixture.service.store().clone(),
        Arc::new(DenyAllGate::new("approval missing")),
    );
    let error = service
        .apply(
            WriteBatch::new().add(user("blocked", "desc", "body")),
            WriteSource::Tool,
        )
        .unwrap_err();
    assert!(matches!(error, MemoryError::PermissionDenied { .. }));
    assert!(service.store().list_entries().unwrap().is_empty());
    let audit = read_audit(&service.store().paths().audit_path).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].outcome, "rejected");
    assert_eq!(audit[0].op, "add");
    assert!(
        audit[0]
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("approval missing")
    );
}

#[test]
fn every_operation_gets_one_audit_record() {
    let fixture = fixture();
    fixture
        .service
        .apply(
            WriteBatch::new()
                .add(user("one", "desc one", "body one"))
                .add(user("two", "desc two", "body two")),
            WriteSource::Tool,
        )
        .unwrap();
    let audit = read_audit(&fixture.service.store().paths().audit_path).unwrap();
    assert_eq!(audit.len(), 2);
    assert!(audit.iter().all(|record| record.outcome == "applied"));
    assert!(audit.iter().all(|record| record.source == "tool"));
    assert_eq!(audit[0].revision, Some(1));
}

#[test]
fn denied_hold_or_release_cannot_change_the_source_or_its_derived_facts() {
    let fixture = fixture();
    let owner = &fixture.service;
    let source = slugify("job search");
    let copy = slugify("related note");
    owner
        .apply(
            WriteBatch::new()
                .add(user("job search", "private", "save this text"))
                .add(derived(
                    "related note",
                    "leave intact",
                    std::slice::from_ref(&source),
                )),
            WriteSource::User,
        )
        .unwrap();
    let store = owner.store();
    let blocked = MemoryService::new(store.clone(), Arc::new(DenyAllGate::new("unapproved")));
    let before = store.read_entry(&source).unwrap();
    let other = store.read_entry(&copy).unwrap();
    assert!(matches!(
        blocked.set_recall_hold(&source, before.revision, Some(0), 10),
        Err(MemoryError::PermissionDenied { .. })
    ));
    assert_eq!(store.read_entry(&source).unwrap(), before);
    owner
        .set_recall_hold(&source, before.revision, Some(0), 10)
        .unwrap();
    let held = store.read_entry(&source).unwrap();
    assert!(matches!(
        blocked.set_recall_hold(&source, held.revision, None, 20),
        Err(MemoryError::PermissionDenied { .. })
    ));
    assert_eq!(store.read_entry(&source).unwrap(), held);
    assert_eq!(store.read_entry(&copy).unwrap(), other);
    assert_eq!(held.body, before.body);
    assert!(held.is_withheld_at(30));
}

#[test]
fn another_client_can_revoke_a_cached_prompt_row_without_refreshing_other_rows() {
    let fixture = fixture();
    let writer = &fixture.service;
    writer
        .apply(
            WriteBatch::new()
                .add(user("job search", "private", "private body"))
                .add(user("travel", "public", "public body")),
            WriteSource::User,
        )
        .unwrap();
    let frozen = MemorySession::load(writer.clone()).unwrap();
    let initial = frozen.visible_prompt_index().unwrap().unwrap();
    assert!(initial.contains("private"));
    writer
        .apply(
            WriteBatch::new().add(user("later", "unseen", "no automatic refresh")),
            WriteSource::User,
        )
        .unwrap();
    assert_eq!(frozen.visible_prompt_index().unwrap().unwrap(), initial);
    let id = slugify("job search");
    let revision = writer.store().read_entry(&id).unwrap().revision;
    writer.set_recall_hold(&id, revision, Some(0), 100).unwrap();
    let view = frozen.visible_prompt_index().unwrap().unwrap();
    assert!(view.contains("public"));
    assert!(!view.contains("private") && !view.contains("unseen"));
    writer
        .set_recall_hold(&id, revision + 1, None, 200)
        .unwrap();
    assert_eq!(frozen.visible_prompt_index().unwrap().unwrap(), initial);
}

#[test]
fn frozen_prompt_rows_expire_at_their_original_deadlines_without_writes() {
    let fixture = fixture();
    let service = &fixture.service;
    service
        .apply(
            WriteBatch::new()
                .add(user(
                    "temporary agreement",
                    "temporary agreement",
                    "temporary body",
                ))
                .add(user("aging agreement", "aging agreement", "aging body"))
                .add(user(
                    "unrelated agreement",
                    "unrelated agreement",
                    "unrelated body",
                )),
            WriteSource::User,
        )
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let until = now + 30_000;
    let stale = now + 40_000;
    let store = service.store();
    let mut temporary = store.read_entry(&slugify("temporary agreement")).unwrap();
    temporary.valid_until_ms = Some(until);
    std::fs::write(
        store.paths().entry_path(&temporary.id),
        temporary.to_file_bytes(),
    )
    .unwrap();
    let mut aging = store.read_entry(&slugify("aging agreement")).unwrap();
    aging.last_verified_at_ms = None;
    aging.ttl_started_at_ms = Some(stale - kiana_memory::MEMORY_TTL_MS);
    std::fs::write(store.paths().entry_path(&aging.id), aging.to_file_bytes()).unwrap();
    service.rebuild_index_with(now, false).unwrap();
    let session = MemorySession::load_at(service.clone(), now).unwrap();
    let initial_revision = session.snapshot().revision;
    let before = session.visible_prompt_index_at(until - 1).unwrap().unwrap();
    assert!(before.contains("temporary agreement") && before.contains("aging agreement"));
    for time in [until, until + 1, stale - 1] {
        let index = session.visible_prompt_index_at(time).unwrap().unwrap();
        assert!(!index.contains("temporary agreement"));
        assert!(index.contains("aging agreement") && index.contains("unrelated agreement"));
        let other = MemorySession::load_at(service.clone(), time).unwrap();
        assert_eq!(other.snapshot().revision, initial_revision);
        assert!(
            !other
                .visible_prompt_index_at(time)
                .unwrap()
                .unwrap()
                .contains("temporary agreement")
        );
    }
    for time in [stale, stale + 1] {
        let index = session.visible_prompt_index_at(time).unwrap().unwrap();
        assert!(!index.contains("temporary agreement") && !index.contains("aging agreement"));
        assert!(index.contains("unrelated agreement"));
    }
    // A wall-clock rollback must not resurrect a row already observed expired in this session.
    let rolled_back = session.visible_prompt_index_at(until - 1).unwrap().unwrap();
    assert!(
        !rolled_back.contains("temporary agreement") && !rolled_back.contains("aging agreement")
    );
    let independent = MemorySession::load_at(service.clone(), until - 1).unwrap();
    let independent_index = independent
        .visible_prompt_index_at(until - 1)
        .unwrap()
        .unwrap();
    assert!(
        independent_index.contains("temporary agreement")
            && independent_index.contains("aging agreement")
    );
    let clone = session.clone();
    assert!(
        !clone
            .visible_prompt_index_at(until - 1)
            .unwrap()
            .unwrap()
            .contains("temporary agreement")
    );
    service
        .apply(
            WriteBatch::new().add(user("new agreement", "new agreement", "new body")),
            WriteSource::User,
        )
        .unwrap();
    let index = session.visible_prompt_index_at(stale).unwrap().unwrap();
    assert!(index.contains("unrelated agreement"));
    assert!(
        !index.contains("new agreement")
            && !index.contains("temporary agreement")
            && !index.contains("aging agreement")
    );
    let unrelated = store.read_entry(&slugify("unrelated agreement")).unwrap();
    service
        .set_preference_scope(
            &unrelated.id,
            unrelated.revision,
            Some(kiana_memory::entry::PreferenceScope {
                original: "internal agreement".into(),
                scene: None,
                topic: None,
                audience: Some("internal".into()),
                goal: None,
            }),
        )
        .unwrap();
    assert!(session.visible_prompt_index_at(stale).unwrap().is_none());
}
