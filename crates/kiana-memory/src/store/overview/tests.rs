use super::*;
use crate::SummaryAttachment;
use crate::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryType, ScopePaths, WriteBatch,
    WriteSource, now_millis,
};
use std::fs;

fn seed(root: &std::path::Path) -> MemoryService {
    let scope = ScopePaths::at_root(MemoryScope::Project, root);
    let service =
        MemoryService::trusted(MemoryStore::open(scope, MemoryConfig::default()).unwrap());
    let mut batch = WriteBatch::new();
    for (id, body) in [
        ("default", "default = PDF"),
        ("copy", "default = PDF"),
        ("finance", "finance = XLSX"),
        ("one", "region = north"),
        ("two", "region = south"),
        ("single", "Do not attach any personal identifiers."),
    ] {
        let mut item = MemoryEntryDraft::new(id, "summary", MemoryType::User, body);
        item.source_key = Some(format!("user:confirmed:1:{id}"));
        batch = batch.add(item);
    }
    service.apply(batch, WriteSource::User).unwrap();
    service
}

#[test]
fn audit_detects_missing_exceptions_unsupported_additions_and_conflicting_assignments() {
    let dir = tempfile::tempdir().unwrap();
    let service = seed(dir.path());
    let store = service.store();
    let path = &store.paths().summary_path;
    let legacy = "default = PDF\nfinance = PDF\nregion = north";
    fs::write(path, legacy).unwrap();
    let before = store.audit_overview().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), legacy);
    assert_eq!(before.active_sources, 6);
    assert_eq!(before.claims.len(), 5);
    assert_eq!(before.unsupported_lines, 1);
    assert_eq!(before.claims.iter().filter(|c| c.conflict).count(), 2);
    assert_eq!(
        before
            .claims
            .iter()
            .filter(|c| !c.covered && !c.conflict)
            .count(),
        2
    );
    assert!(
        before
            .claims
            .iter()
            .any(|c| c.sources.len() == 2 && c.covered)
    );
    let snapshot = store.list_entries().unwrap();
    store
        .write_summary(VERIFIED_OVERVIEW, 0, || Ok(()))
        .unwrap();
    let file = fs::read_to_string(path).unwrap();
    assert!(!file.contains("XLSX") && !file.contains("personal identifiers"));
    let projection = store.read_summary().unwrap().unwrap();
    assert!(projection.contains("[finance@1] finance = XLSX"));
    assert!(projection.contains("Do not attach any personal identifiers."));
    assert_eq!(projection.matches("default = PDF").count(), 1);
    assert!(!projection.contains("region ="));
    let after = store.audit_overview().unwrap();
    assert_eq!(
        after
            .claims
            .iter()
            .filter(|c| !c.covered && !c.conflict)
            .count(),
        0
    );
    assert_eq!(after.unsupported_lines, 0);
    assert_eq!(after.stale_links, 0);
    assert_eq!(store.list_entries().unwrap(), snapshot);
    for source in after.claims.iter().flat_map(|row| &row.sources) {
        assert!(store.open_overview_source(source).unwrap().is_some());
    }
    println!(
        "overview chars {} -> {} from {} source chars",
        before.overview_chars, after.overview_chars, after.original_chars
    );
}

#[test]
fn old_references_cannot_resurrect_a_changed_withheld_or_forgotten_fact() {
    let dir = tempfile::tempdir().unwrap();
    let service = seed(dir.path());
    let store = service.store();
    store
        .write_summary(VERIFIED_OVERVIEW, 0, || Ok(()))
        .unwrap();
    let refs = fs::read(&store.paths().summary_path).unwrap();
    let source = OverviewSource::from_entry(&store.read_entry("finance").unwrap());
    service
        .set_recall_hold("finance", 1, Some(0), now_millis())
        .unwrap();
    assert!(store.open_overview_source(&source).unwrap().is_none());
    let live = store.read_summary().unwrap().unwrap();
    assert!(!live.contains("XLSX") && live.contains("PDF"));
    assert_eq!(store.audit_overview().unwrap().stale_links, 1);
    service
        .set_recall_hold("finance", 2, None, now_millis())
        .unwrap();
    assert!(store.open_overview_source(&source).unwrap().is_none());
    let mut finance = store.read_entry("finance").unwrap();
    finance.body = "finance = CSV".into();
    // A manual edit without a revision update also breaks the content binding.
    let manual = OverviewSource::from_entry(&store.read_entry("finance").unwrap());
    fs::write(store.paths().entry_path("finance"), finance.to_file_bytes()).unwrap();
    assert!(store.open_overview_source(&manual).unwrap().is_none());
    service
        .forget("finance", "remove", now_millis(), WriteSource::User)
        .unwrap();
    fs::write(&store.paths().summary_path, refs).unwrap();
    assert!(store.open_overview_source(&source).unwrap().is_none());
    assert!(!store.read_summary().unwrap().unwrap().contains("finance"));
    assert_eq!(store.audit_overview().unwrap().stale_links, 1);
}

fn seed_deadline_and_layout(root: &std::path::Path) -> MemoryService {
    let scope = ScopePaths::at_root(MemoryScope::Project, root);
    let service =
        MemoryService::trusted(MemoryStore::open(scope, MemoryConfig::default()).unwrap());
    let mut batch = WriteBatch::new();
    for (id, body) in [
        ("deadline", "Deadline = Friday"),
        ("layout", "Layout = Blue"),
    ] {
        let mut item = MemoryEntryDraft::new(id, "summary", MemoryType::User, body);
        item.source_key = Some(format!("user:confirmed:1:{id}"));
        batch = batch.add(item);
    }
    service.apply(batch, WriteSource::User).unwrap();
    service
}

#[test]
fn overview_keeps_coverage_and_reports_paused_attachment_separately() {
    use crate::entry::PreferenceScope;
    let dir = tempfile::tempdir().unwrap();
    let service = seed_deadline_and_layout(dir.path());
    let store = service.store();
    store
        .write_summary(VERIFIED_OVERVIEW, 0, || Ok(()))
        .unwrap();
    let initial = store.audit_overview().unwrap();
    assert!(initial.summary_attached);
    assert_eq!(initial.summary_attachment, SummaryAttachment::Attached);
    assert!(initial.overview_chars > 0);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::Attached
    );

    let layout = store.read_entry("layout").unwrap();
    let rule = PreferenceScope {
        original: "内部周报用蓝色封面".into(),
        scene: None,
        topic: None,
        audience: Some("internal".into()),
        goal: None,
    };
    service
        .set_preference_scope("layout", layout.revision, Some(rule))
        .unwrap();
    store
        .write_summary(VERIFIED_OVERVIEW, 0, || Ok(()))
        .unwrap();
    let paused = store.audit_overview().unwrap();
    let deadline = paused
        .claims
        .iter()
        .find(|claim| claim.sources.iter().any(|source| source.id == "deadline"))
        .unwrap();
    assert!(deadline.covered);
    assert!(paused.overview_chars > 0);
    assert_eq!(paused.stale_links, 0);
    assert!(!paused.summary_attached);
    assert_eq!(
        paused.summary_attachment,
        SummaryAttachment::PreferenceScope
    );
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::PreferenceScope
    );
    assert_eq!(store.read_summary().unwrap(), None);
    let json = kiana_json::stringify(&serde_json::json!({
        "scope": "project",
        "overview": &paused
    }));
    assert!(json.contains("\"covered\":true"), "{json}");
    assert!(json.contains("\"summary_attached\":false"), "{json}");
    assert!(
        json.contains("\"summary_attachment\":\"preference_scope\""),
        "{json}"
    );

    let layout = store.read_entry("layout").unwrap();
    service
        .set_preference_scope("layout", layout.revision, None)
        .unwrap();
    store
        .write_summary(VERIFIED_OVERVIEW, 0, || Ok(()))
        .unwrap();
    let restored = store.audit_overview().unwrap();
    assert!(restored.summary_attached);
    assert_eq!(restored.summary_attachment, SummaryAttachment::Attached);
    let live = store.read_summary().unwrap().unwrap();
    assert!(live.contains("[deadline@1] Deadline = Friday"));
    assert!(live.contains("Layout = Blue"));
}

#[test]
fn overview_reports_not_generated_unsupported_and_unreadable_summary() {
    let dir = tempfile::tempdir().unwrap();
    let service = seed_deadline_and_layout(dir.path());
    let store = service.store();
    let path = &store.paths().summary_path;
    let missing = store.audit_overview().unwrap();
    assert!(!missing.summary_attached);
    assert_eq!(missing.summary_attachment, SummaryAttachment::NotGenerated);
    assert_eq!(missing.overview_chars, 0);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::NotGenerated
    );
    assert_eq!(store.read_summary().unwrap(), None);

    fs::write(
        path,
        "<!-- kiana-memory-summary: 99 -->\nDeadline = Friday\n",
    )
    .unwrap();
    let unsupported = store.audit_overview().unwrap();
    assert!(!unsupported.summary_attached);
    assert_eq!(
        unsupported.summary_attachment,
        SummaryAttachment::UnsupportedVersion
    );
    assert_eq!(unsupported.overview_chars, 0);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::UnsupportedVersion
    );
    assert!(matches!(
        store.read_summary(),
        Err(crate::MemoryError::UnsupportedFormat { version: 99, .. })
    ));

    fs::write(
        path,
        "<!-- kiana-memory-summary: nope -->\nDeadline = Friday\n",
    )
    .unwrap();
    let unreadable = store.audit_overview().unwrap();
    assert!(!unreadable.summary_attached);
    assert_eq!(unreadable.summary_attachment, SummaryAttachment::Unreadable);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::Unreadable
    );
}

#[test]
fn overview_reports_stale_references_and_withheld_legacy_summary() {
    let dir = tempfile::tempdir().unwrap();
    let service = seed_deadline_and_layout(dir.path());
    let store = service.store();
    let path = &store.paths().summary_path;
    let stale = format!(
        "<!-- kiana-memory-summary: 1 -->\n{}\n{{\"id\":\"missing\",\"revision\":1,\"digest\":\"deadbeef\"}}\n",
        super::REFERENCES
    );
    fs::write(path, stale).unwrap();
    let audit = store.audit_overview().unwrap();
    assert_eq!(audit.stale_links, 1);
    assert_eq!(audit.overview_chars, 0);
    assert!(!audit.summary_attached);
    assert_eq!(audit.summary_attachment, SummaryAttachment::StaleReferences);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::StaleReferences
    );
    assert_eq!(store.read_summary().unwrap(), None);

    fs::write(
        path,
        "<!-- kiana-memory-summary: 1 -->\nDeadline = Friday\nLayout = Blue\n",
    )
    .unwrap();
    let deadline = store.read_entry("deadline").unwrap();
    service
        .set_recall_hold("deadline", deadline.revision, Some(0), now_millis())
        .unwrap();
    let audit = store.audit_overview().unwrap();
    assert!(!audit.summary_attached);
    assert_eq!(audit.summary_attachment, SummaryAttachment::WithheldSources);
    assert_eq!(
        store.summary_attachment().unwrap(),
        SummaryAttachment::WithheldSources
    );
    assert_eq!(store.read_summary().unwrap(), None);
}
