//! 索引上限与字段校验的验收测试。

use std::fs;
use std::time::{Duration, SystemTime};

use filetime::{FileTime, set_file_mtime};
use kiana_memory::{
    IndexEntry, MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryError, MemoryScope,
    MemoryService, MemoryStateAnchors, MemoryStore, MemoryType, ScopePaths, WriteBatch,
    WriteSource, now_millis, render_entry_line, render_index,
};

fn service_in(dir: &std::path::Path) -> MemoryService {
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.join("memory"));
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
}

#[test]
fn five_hundred_entries_index_stays_within_caps_with_one_warning() {
    let entries: Vec<IndexEntry> = (0..500)
        .map(|index| {
            IndexEntry::new(
                format!("entry-{index}"),
                format!("Entry {index}"),
                "a fairly long description that is still a single line and gets truncated as needed"
                    .to_string(),
            )
        })
        .collect();
    let limits = kiana_memory::MemoryLimits::default();
    let rendered = render_index(&entries, 7, &limits);
    let line_count = rendered.content.lines().count();
    assert!(line_count <= 200, "line count {line_count}");
    assert!(
        rendered.content.len() <= 25_000,
        "byte count {}",
        rendered.content.len()
    );
    let warnings = rendered
        .content
        .lines()
        .filter(|line| line.starts_with("> WARNING:"))
        .count();
    assert_eq!(warnings, 1, "exactly one truncation warning");
    assert!(rendered.dropped > 0);
    for line in rendered.content.lines().skip(2) {
        assert!(
            line.chars().count() <= 200,
            "index line exceeds 200 chars: {}",
            line.chars().count()
        );
    }
    // 截断后的索引仍然可以解析。
    kiana_memory::parse_index(&rendered.content).unwrap();
}

#[test]
fn every_rendered_entry_line_is_bounded_even_for_huge_fields() {
    let line = render_entry_line(
        &IndexEntry::new("id", "n".repeat(400), "d".repeat(400)),
        200,
    );
    assert!(line.chars().count() <= 200);
    assert!(!line.contains('\n'));
}

#[test]
fn feedback_missing_why_returns_field_error_and_leaves_files_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    let paths = service.store().paths().clone();
    let before_index = fs::read(&paths.index_path).ok();
    let before_files: Vec<_> = fs::read_dir(&paths.topics_dir).unwrap().collect();

    let error = service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "no-why",
                "missing why",
                MemoryType::Feedback,
                "Rule: always test",
            )),
            WriteSource::Tool,
        )
        .unwrap_err();
    match error {
        MemoryError::MissingField { field, .. } => assert_eq!(field, "body.why"),
        other => panic!("unexpected error: {other}"),
    }

    assert_eq!(before_index, fs::read(&paths.index_path).ok());
    let after_files: Vec<_> = fs::read_dir(&paths.topics_dir).unwrap().collect();
    assert_eq!(before_files.len(), after_files.len());
    assert!(service.store().list_entries().unwrap().is_empty());
}

#[test]
fn feedback_missing_how_to_apply_returns_field_error_and_leaves_files_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    let paths = service.store().paths().clone();
    let before_index = fs::read(&paths.index_path).ok();

    let error = service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "no-how",
                "missing how",
                MemoryType::Project,
                "Fact: deploy freeze\nWhy: release branch",
            )),
            WriteSource::Tool,
        )
        .unwrap_err();
    match error {
        MemoryError::MissingField { field, .. } => assert_eq!(field, "body.how_to_apply"),
        other => panic!("unexpected error: {other}"),
    }
    assert_eq!(before_index, fs::read(&paths.index_path).ok());
    assert!(service.store().list_entries().unwrap().is_empty());
}

#[test]
fn valid_feedback_with_markdown_labels_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "integration-tests",
                "hit a real database",
                MemoryType::Feedback,
                "Integration tests must hit a real database\n\n**Why:** a mocked migration passed but prod failed\n\n**How to apply:** whenever a test touches the migration path",
            )),
            WriteSource::Tool,
        )
        .unwrap();
    let entries = service.store().list_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].mtype, MemoryType::Feedback);
}

#[test]
fn rebuilding_an_index_from_five_hundred_topic_files_stays_within_caps() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    let paths = service.store().paths().clone();
    for index in 0..500u32 {
        let entry = MemoryEntry::from_draft(
            MemoryEntryDraft::new(
                format!("Entry {index}"),
                "a long but single-line description used to exercise the byte budget",
                MemoryType::User,
                "body",
            ),
            format!("entry-{index}"),
            1,
        );
        fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();
    }
    let snapshot = service.rebuild_index(1).unwrap();
    assert!(snapshot.index.lines().count() <= 200);
    assert!(snapshot.index.len() <= 25_000);
    assert_eq!(
        snapshot
            .index
            .lines()
            .filter(|line| line.starts_with("> WARNING:"))
            .count(),
        1
    );
    let on_disk = fs::read_to_string(&paths.index_path).unwrap();
    assert_eq!(on_disk, snapshot.index);
    assert_eq!(
        kiana_memory::parse_index(&on_disk).unwrap().warnings.len(),
        1
    );
    let restored = service.store_snapshot().unwrap();
    assert!(restored.truncated);
    assert_eq!(restored.index, snapshot.index);
    assert_eq!(restored.warnings, snapshot.warnings);
    assert_eq!(
        restored.entries,
        kiana_memory::parse_index(&on_disk).unwrap().entries
    );
}

#[test]
fn loading_index_with_tighter_limits_preserves_truncation_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let mut config = MemoryConfig::default();
    config.limits.max_index_lines = 4;
    let store = MemoryStore::open(paths.clone(), config).unwrap();
    let entries = [
        IndexEntry::new("one", "One", "描述一"),
        IndexEntry::new("two", "Two", "描述二"),
        IndexEntry::new("three", "Three", "描述三"),
    ];
    let disk_index = render_index(&entries, 7, &kiana_memory::MemoryLimits::default());
    let warning = "> WARNING: MEMORY.md was truncated (previously omitted entries)";
    for existing_warning in [None, Some(warning)] {
        let mut disk = disk_index.content.clone();
        if let Some(warning) = existing_warning {
            disk.push_str(warning);
            disk.push('\n');
        }
        fs::write(&paths.index_path, disk).unwrap();
        let restored = store.load_snapshot().unwrap();
        assert!(restored.truncated);
        assert_eq!(restored.index.lines().count(), 4);
        assert_eq!(restored.entries, entries[..1]);
        let rendered = kiana_memory::parse_index(&restored.index).unwrap();
        assert_eq!(rendered.warnings, restored.warnings);
        assert_eq!(rendered.entries, restored.entries);
        assert_eq!(restored.warnings.len(), 1);
        if let Some(warning) = existing_warning {
            assert_eq!(restored.warnings[0], warning);
        } else {
            assert!(restored.warnings[0].contains("2 entries omitted"));
        }
    }
}

#[test]
fn new_chinese_memory_survives_both_default_index_caps() {
    for (old_description, retained) in
        [("Old note".to_string(), Some(197)), ("x".repeat(190), None)]
    {
        let dir = tempfile::tempdir().unwrap();
        let service = service_in(dir.path());
        let paths = service.store().paths();
        let old = FileTime::from_system_time(SystemTime::now() - Duration::from_secs(3_600));
        for index in 0..260 {
            let entry = MemoryEntry::from_draft(
                MemoryEntryDraft::new(
                    format!("Early English entry {index}"),
                    old_description.clone(),
                    MemoryType::User,
                    "body",
                ),
                format!("old-{index:03}"),
                1,
            );
            let path = paths.entry_path(&entry.id);
            fs::write(&path, entry.to_file_bytes()).unwrap();
            set_file_mtime(path, old).unwrap();
        }
        let report = service
            .apply(
                WriteBatch::new().add(MemoryEntryDraft::new(
                    "生产库禁止直接改表",
                    "数据库迁移规范",
                    MemoryType::Reference,
                    "Always use a migration plan.",
                )),
                WriteSource::User,
            )
            .unwrap();
        let snapshot = service.store_snapshot().unwrap();
        assert_eq!(snapshot.entries[0].id, report.applied[0].id);
        assert_eq!(snapshot.entries[0].name, "生产库禁止直接改表");
        assert_eq!(snapshot.entries[0].mtype, Some(MemoryType::Reference));
        assert!(
            snapshot
                .index
                .contains("- [reference] [生产库禁止直接改表]")
        );
        assert!(snapshot.index.contains("- [user] [Early English entry"));
        assert!(snapshot.warnings[0].contains("kiana memory list"));
        assert!(snapshot.index.len() <= 25_000);
        assert!(snapshot.index.lines().count() <= 200);
        if let Some(retained) = retained {
            assert_eq!(snapshot.entries.len(), retained);
            assert_eq!(snapshot.index.lines().count(), 200);
        } else {
            assert!(snapshot.entries.len() < 197);
            assert!(snapshot.index.len() > 24_700);
        }
        let rebuilt = service.rebuild_index_with(now_millis(), false).unwrap();
        assert!(!rebuilt.changed);
        assert_eq!(rebuilt.snapshot.index, snapshot.index);
    }
}

#[test]
fn editing_a_legacy_topic_ranks_its_persisted_mtime_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    let paths = service.store().paths();
    let now = SystemTime::now();
    for (id, name, age) in [
        ("old", "旧交接笔记", 7_200),
        ("recent", "Recent note", 3_600),
    ] {
        let topic = MemoryEntry::from_draft(
            MemoryEntryDraft::new(name, "desc", MemoryType::User, "body"),
            id.into(),
            1,
        );
        let path = paths.entry_path(id);
        fs::write(&path, topic.to_file_bytes()).unwrap();
        set_file_mtime(
            path,
            FileTime::from_system_time(now - Duration::from_secs(age)),
        )
        .unwrap();
    }
    let baseline = service.rebuild_index_with(now_millis(), false).unwrap();
    assert_eq!(baseline.snapshot.entries[0].id, "recent");

    service
        .apply(
            WriteBatch::new().replace(
                "old",
                MemoryEntryDraft::new("旧交接笔记", "updated", MemoryType::User, "new body"),
            ),
            WriteSource::User,
        )
        .unwrap();
    assert_eq!(service.store_snapshot().unwrap().entries[0].id, "old");
    let rebuilt = service.rebuild_index_with(now_millis(), false).unwrap();
    assert!(!rebuilt.changed);
}

#[test]
fn index_prioritizes_current_evidence_and_activity_with_stable_ties() {
    let dir = tempfile::tempdir().unwrap();
    let service = service_in(dir.path());
    let paths = service.store().paths();
    for (id, activity_ms, anchored, active) in [
        ("nearby-entry", 11_000_000, false, true),
        ("newest", 20_000_000, false, true),
        ("superseded", 30_000_000, true, false),
        ("recheckable", 10_000_000, true, true),
        ("tie-z", 1_000_000, false, true),
        ("tie-a", 1_000_000, false, true),
    ] {
        let mut entry = MemoryEntry::from_draft(
            MemoryEntryDraft::new(id, "Indexed description", MemoryType::User, "body"),
            id.to_owned(),
            1,
        );
        entry.created_at_ms = Some(1);
        entry.updated_at_ms = Some(activity_ms);
        if !active {
            entry.superseded_by = Some("newest".to_owned());
        }
        if anchored {
            entry.state_anchors = Some(MemoryStateAnchors {
                git_head: Some("12345".to_owned()),
                ..MemoryStateAnchors::default()
            });
        }
        fs::write(paths.entry_path(&entry.id), entry.to_file_bytes()).unwrap();
    }
    let snapshot = service.rebuild_index(1).unwrap();
    let ids: Vec<_> = snapshot
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "newest",
            "recheckable",
            "nearby-entry",
            "tie-a",
            "tie-z",
            "superseded"
        ]
    );
}

#[test]
fn loading_an_oversized_warning_keeps_its_original_diagnostic_and_bounds_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let mut config = MemoryConfig::default();
    config.limits.max_index_bytes = 100;
    let store = MemoryStore::open(paths.clone(), config).unwrap();
    let header = render_index(&[], 7, &kiana_memory::MemoryLimits::default()).content;
    let warning = format!("> WARNING: MEMORY.md was truncated {}", "中文".repeat(100));
    fs::write(&paths.index_path, format!("{header}{warning}\n")).unwrap();

    let snapshot = store.load_snapshot().unwrap();
    assert!(snapshot.truncated);
    assert_eq!(snapshot.warnings, [warning]);
    assert!(snapshot.index.len() <= 100);
    assert_eq!(
        kiana_memory::parse_index(&snapshot.index)
            .unwrap()
            .warnings
            .len(),
        1
    );
}
