use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope, MemoryService, MemoryStore,
    MemoryType, ScopePaths, WriteBatch, WriteSource, is_valid_id, slugify,
};

#[test]
fn chinese_and_mixed_reasoned_bodies_round_trip_through_the_store() {
    let root = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, root.path().join("memory"));
    let service =
        MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
    let samples = [
        (
            "数据库迁移测试规范",
            MemoryType::Feedback,
            "迁移测试必须连接真实数据库。\n原因：上季度 mock 漏过线上故障。\n如何应用：涉及 schema 改动时使用。",
        ),
        (
            "灰度发布复盘",
            MemoryType::Project,
            "灰度发布覆盖两个区域。\r\n- **为什么**: 限制部署影响。\r\n- **适用场景：** 周末发布。",
        ),
        (
            "CI 快照",
            MemoryType::Project,
            "Why we preserve CI snapshots\n+ **wHy：** compare output\n* HOW TO APPLY：compare before release",
        ),
        (
            "CI 归档",
            MemoryType::Feedback,
            "归档示例。\nWhy: compare output\n如何应用: 每次发布后归档。",
        ),
    ];
    let mut batch = WriteBatch::new();
    for (name, mtype, body) in samples {
        batch = batch.add(MemoryEntryDraft::new(name, "记忆内容简述", mtype, body));
    }
    let report = service.apply(batch, WriteSource::Tool).unwrap();
    for (operation, (name, mtype, body)) in report.applied.iter().zip(samples) {
        let entry = service.store().read_entry(&operation.id).unwrap();
        assert_eq!(entry.name, name);
        assert_eq!(entry.mtype, mtype);
        assert_eq!(entry.body, body);
        assert_eq!(entry.id, slugify(name));
        assert!(service.store().paths().entry_path(&entry.id).is_file());
    }
    assert_eq!(report.applied.len(), samples.len());
}

#[test]
fn localized_labels_must_have_content_and_follow_a_rule() {
    let empty_how = MemoryEntryDraft::new(
        "示例",
        "规则说明",
        MemoryType::Feedback,
        "保留快照。\n原因：检查输出。\n**如何应用：**",
    );
    assert!(matches!(
        empty_how.validate(),
        Err(MemoryError::MissingField {
            field: "body.how_to_apply",
            ..
        })
    ));

    let missing_rule = MemoryEntryDraft::new(
        "示例",
        "规则说明",
        MemoryType::Project,
        "- **如何应用：** 发布时。\n原因：检查输出。",
    );
    assert!(matches!(
        missing_rule.validate(),
        Err(MemoryError::InvalidField { field: "body", .. })
    ));
}

#[test]
fn chinese_slugs_are_stable_distinct_and_safe_for_topic_files() {
    assert_eq!(slugify("数据库迁移测试规范"), "memory-8fc9d2d0");
    assert_eq!(slugify("灰度发布复盘"), "memory-683ff2a0");
    assert_ne!(slugify("CI 工件缓存"), slugify("CI 发布"));
    assert!(slugify("CI 工件缓存").starts_with("ci-"));
    let long_name = format!("{}复盘", "Release".repeat(20));
    let long_slug = slugify(&long_name);
    assert_eq!(long_slug.len(), 48);
    assert!(is_valid_id(&long_slug));
    for reserved in ["CON", "PRN", "AUX", "NUL", "COM1", "LPT9"] {
        assert_eq!(
            slugify(reserved),
            format!("memory-{}", reserved.to_ascii_lowercase())
        );
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, root.path().join("memory"));
    let service =
        MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
    let title = "数据库迁移测试规范";
    let occupied = slugify(title);
    let batch = WriteBatch::new()
        .add(MemoryEntryDraft::new(
            &occupied,
            "Existing",
            MemoryType::User,
            "existing body",
        ))
        .add(MemoryEntryDraft::new(
            title,
            "新条目",
            MemoryType::User,
            "中文正文",
        ));
    let report = service.apply(batch, WriteSource::Tool).unwrap();
    assert_eq!(report.applied[0].id, occupied);
    assert_eq!(report.applied[1].id, format!("{occupied}-2"));
    assert_eq!(
        service.store().read_entry(&occupied).unwrap().body,
        "existing body"
    );
    assert_eq!(
        service
            .store()
            .read_entry(&report.applied[1].id)
            .unwrap()
            .body,
        "中文正文"
    );
}
