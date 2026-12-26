use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use kiana_memory::entry::{PreferenceScope, PreferenceUse};
use kiana_memory::{
    DenyAllGate, MEMORY_TTL_MS, Manifest, MemoryAlias, MemoryConfig, MemoryEntry, MemoryEntryDraft,
    MemoryError, MemoryLayer, MemoryScope, MemorySelector, MemoryService, MemoryStatus,
    MemoryStore, MemoryType, RecallCandidate, RecallConfig, RecallReport, RecallSession,
    RecallStrategy, ScopePaths, WriteBatch, WriteSource, maintenance::DreamConflict, now_millis,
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

const WORKBOOK_BODY: &str = "Retain the editable workbook.";

fn preference_scope(audience: &str) -> PreferenceScope {
    PreferenceScope {
        original: format!("@deliverable audience={audience}"),
        scene: None,
        topic: None,
        audience: Some(audience.to_owned()),
        goal: None,
    }
}

fn scoped_query(audience: &str) -> String {
    format!("@deliverable audience={audience}\neditable workbook")
}

async fn recall_at(service: &MemoryService, query: &str, now_ms: u64) -> RecallReport {
    let mut session = RecallSession::new();
    session
        .recall_at(
            service.store(),
            query,
            None,
            &RecallConfig::default(),
            SystemTime::UNIX_EPOCH + Duration::from_millis(now_ms),
        )
        .await
        .unwrap()
}

struct RecordingSelector {
    candidates: Mutex<Vec<RecallCandidate>>,
}

impl RecordingSelector {
    fn new() -> Self {
        Self {
            candidates: Mutex::new(Vec::new()),
        }
    }

    fn candidates(&self) -> Vec<RecallCandidate> {
        self.candidates.lock().unwrap().clone()
    }
}

#[async_trait]
impl MemorySelector for RecordingSelector {
    async fn select(
        &self,
        _query: &str,
        candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        *self.candidates.lock().unwrap() = candidates.to_vec();
        Ok(Vec::new())
    }
}

fn candidate_text(candidates: &[RecallCandidate]) -> String {
    let mut text = String::new();
    for candidate in candidates {
        text.push_str(&format!(
            "- id: {}\n  name: {}\n  type: {}\n  description: {}\n",
            candidate.id,
            candidate.name,
            candidate.mtype.as_deref().unwrap_or("unknown"),
            candidate.description
        ));
        if !candidate.aliases.is_empty() {
            text.push_str(&format!("  aliases: {}\n", candidate.aliases.join(", ")));
        }
    }
    text
}

fn merged_workbook(root: &Path) -> (MemoryService, String, String, u64) {
    let memory = service(root);
    let ids = add_entries(
        &memory,
        &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
    );
    assert_eq!(ids, vec!["annual-export".to_string(), "zircon".to_string()]);
    let now = now_millis();
    let report = memory.dream_consolidate(now).unwrap();
    assert_eq!(report.merged_duplicates.len(), 1);
    (memory, ids[0].clone(), ids[1].clone(), now)
}

struct ProbeResult {
    selected: Vec<String>,
    matched_aliases: Vec<Option<String>>,
    manifest_count: usize,
    candidate_count: usize,
    candidate_text_len: usize,
    tokens_estimated: usize,
    elapsed: Duration,
}

impl ProbeResult {
    fn hits_and_misdirects(&self, expected: &str) -> (usize, usize) {
        let hits = self
            .selected
            .iter()
            .filter(|id| id.as_str() == expected)
            .count();
        (hits, self.selected.len() - hits)
    }
}

async fn probe_recall(service: &MemoryService, query: &str, now_ms: u64) -> ProbeResult {
    let started = Instant::now();
    let report = recall_at(service, query, now_ms).await;
    let elapsed = started.elapsed();
    let recording = RecordingSelector::new();
    let mut session = RecallSession::new();
    let model_report = session
        .recall_at(
            service.store(),
            query,
            Some(&recording),
            &RecallConfig::default(),
            SystemTime::UNIX_EPOCH + Duration::from_millis(now_ms),
        )
        .await
        .unwrap();
    assert_eq!(model_report.manifest_count, report.manifest_count);
    let candidates = recording.candidates();
    ProbeResult {
        selected: report
            .selected
            .iter()
            .map(|memory| memory.id.clone())
            .collect(),
        matched_aliases: report
            .selected
            .iter()
            .map(|memory| memory.matched_alias.clone())
            .collect(),
        manifest_count: report.manifest_count,
        candidate_count: candidates.len(),
        candidate_text_len: candidate_text(&candidates).len(),
        tokens_estimated: report.tokens_estimated,
        elapsed,
    }
}

async fn assert_scoped_recall(
    service: &MemoryService,
    query: &str,
    now_ms: u64,
    expected: &[(&str, &str)],
) {
    let report = recall_at(service, query, now_ms).await;
    assert_eq!(
        report.selected.len(),
        expected.len(),
        "query={query:?} selected={:?}",
        report
            .selected
            .iter()
            .map(|memory| memory.id.as_str())
            .collect::<Vec<_>>()
    );
    for (id, body) in expected {
        let selected = report
            .selected
            .iter()
            .find(|memory| memory.id.as_str() == *id)
            .unwrap_or_else(|| panic!("query {query:?} 缺少条目 {id}"));
        assert_eq!(selected.body.as_str(), *body);
        let scoped = service
            .store()
            .read_entry(*id)
            .unwrap()
            .preference_scope
            .is_some();
        let expected_applicability = if scoped {
            Some(PreferenceUse::Entire)
        } else {
            None
        };
        assert_eq!(selected.applicability, expected_applicability);
        assert!(!selected.requires_reverification);
        assert!(!selected.expired);
    }
    let receipt = report.receipt();
    assert_eq!(receipt.recalled.len(), expected.len());
    for (id, _) in expected {
        let item = receipt
            .recalled
            .iter()
            .find(|item| item.id.as_str() == *id)
            .unwrap_or_else(|| panic!("回执缺少条目 {id}"));
        assert!(!item.stale);
    }
    match report.message {
        Some(message) => {
            for (_, body) in expected {
                assert!(message.content.contains(*body));
            }
        }
        None => assert!(expected.is_empty()),
    }
}

async fn assert_summaries_usable(
    service: &MemoryService,
    query: &str,
    now_ms: u64,
    expected_usable: &[&str],
    expected_pending: &[&str],
) {
    let report = recall_at(service, query, now_ms).await;
    let mut usable: Vec<&str> = report
        .selected
        .iter()
        .filter(|memory| !memory.requires_reverification && !memory.body.is_empty())
        .map(|memory| memory.id.as_str())
        .collect();
    usable.sort_unstable();
    let mut expected = expected_usable.to_vec();
    expected.sort_unstable();
    assert_eq!(usable, expected, "query={query:?}");
    for id in expected_usable {
        let selected = report
            .selected
            .iter()
            .find(|memory| memory.id.as_str() == *id)
            .unwrap_or_else(|| panic!("query {query:?} 缺少可直接使用的条目 {id}"));
        assert_eq!(selected.body, WORKBOOK_BODY);
        assert_eq!(selected.applicability, None);
        assert!(!selected.requires_reverification);
    }
    let receipt = report.receipt();
    for id in expected_usable {
        let item = receipt
            .recalled
            .iter()
            .find(|item| item.id.as_str() == *id)
            .unwrap_or_else(|| panic!("回执缺少条目 {id}"));
        assert!(!item.stale);
    }
    for id in expected_pending {
        // 待复核条目只作为空正文提醒出现（也可能因不匹配查询词而不出现）。
        if let Some(selected) = report
            .selected
            .iter()
            .find(|memory| memory.id.as_str() == *id)
        {
            assert!(selected.requires_reverification);
            assert!(selected.body.is_empty());
        }
        if let Some(item) = receipt.recalled.iter().find(|item| item.id.as_str() == *id) {
            assert!(item.stale);
        }
    }
}

#[tokio::test]
async fn dream_keeps_preferences_scoped_to_different_audiences_separate() {
    for finance_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let memory = service(dir.path());
        let entries = if finance_first {
            [
                ("Finance format", WORKBOOK_BODY),
                ("Audit format", WORKBOOK_BODY),
            ]
        } else {
            [
                ("Audit format", WORKBOOK_BODY),
                ("Finance format", WORKBOOK_BODY),
            ]
        };
        let ids: BTreeMap<_, _> = entries
            .iter()
            .map(|(name, _)| *name)
            .zip(add_entries(&memory, &entries))
            .collect();
        let audit_id = ids["Audit format"].clone();
        let finance_id = ids["Finance format"].clone();
        let audit = memory.store().read_entry(&audit_id).unwrap();
        memory
            .set_preference_scope(&audit_id, audit.revision, Some(preference_scope("audit")))
            .unwrap();
        let finance = memory.store().read_entry(&finance_id).unwrap();
        memory
            .set_preference_scope(
                &finance_id,
                finance.revision,
                Some(preference_scope("finance")),
            )
            .unwrap();

        let now = now_millis();
        assert_scoped_recall(
            &memory,
            &scoped_query("audit"),
            now,
            &[(audit_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(
            &memory,
            &scoped_query("finance"),
            now,
            &[(finance_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(&memory, &scoped_query("sales"), now, &[]).await;

        let report = memory.dream_consolidate(now).unwrap();
        assert!(
            report.merged_duplicates.is_empty(),
            "不同受众的约定不应合并: {:?}",
            report.merged_duplicates
        );
        for (id, audience) in [(&audit_id, "audit"), (&finance_id, "finance")] {
            let entry = memory.store().read_entry(id).unwrap();
            assert_eq!(entry.superseded_by, None);
            assert_eq!(entry.preference_scope, Some(preference_scope(audience)));
            assert_eq!(entry.body, WORKBOOK_BODY);
        }
        assert_scoped_recall(
            &memory,
            &scoped_query("audit"),
            now,
            &[(audit_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(
            &memory,
            &scoped_query("finance"),
            now,
            &[(finance_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(&memory, &scoped_query("sales"), now, &[]).await;

        let reopened = service(dir.path());
        let repeat = reopened.dream_consolidate(now).unwrap();
        assert!(repeat.merged_duplicates.is_empty());
        assert_scoped_recall(
            &reopened,
            &scoped_query("audit"),
            now,
            &[(audit_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(
            &reopened,
            &scoped_query("finance"),
            now,
            &[(finance_id.as_str(), WORKBOOK_BODY)],
        )
        .await;
        assert_scoped_recall(&reopened, &scoped_query("sales"), now, &[]).await;
    }
}

#[tokio::test]
async fn dream_keeps_unscoped_and_audience_scoped_preferences_separate() {
    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let entries = [
        ("Global format", WORKBOOK_BODY),
        ("Finance format", WORKBOOK_BODY),
    ];
    let ids: BTreeMap<_, _> = entries
        .iter()
        .map(|(name, _)| *name)
        .zip(add_entries(&memory, &entries))
        .collect();
    let global_id = ids["Global format"].clone();
    let finance_id = ids["Finance format"].clone();
    let finance = memory.store().read_entry(&finance_id).unwrap();
    memory
        .set_preference_scope(
            &finance_id,
            finance.revision,
            Some(preference_scope("finance")),
        )
        .unwrap();

    let now = now_millis();
    assert_scoped_recall(
        &memory,
        &scoped_query("audit"),
        now,
        &[(global_id.as_str(), WORKBOOK_BODY)],
    )
    .await;
    assert_scoped_recall(
        &memory,
        &scoped_query("finance"),
        now,
        &[
            (global_id.as_str(), WORKBOOK_BODY),
            (finance_id.as_str(), WORKBOOK_BODY),
        ],
    )
    .await;
    assert_scoped_recall(
        &memory,
        &scoped_query("sales"),
        now,
        &[(global_id.as_str(), WORKBOOK_BODY)],
    )
    .await;

    let report = memory.dream_consolidate(now).unwrap();
    assert!(
        report.merged_duplicates.is_empty(),
        "无范围与仅限财务的约定不应合并: {:?}",
        report.merged_duplicates
    );
    assert_eq!(
        memory
            .store()
            .read_entry(&global_id)
            .unwrap()
            .preference_scope,
        None
    );
    assert_eq!(
        memory
            .store()
            .read_entry(&finance_id)
            .unwrap()
            .preference_scope,
        Some(preference_scope("finance"))
    );
    assert_scoped_recall(
        &memory,
        &scoped_query("audit"),
        now,
        &[(global_id.as_str(), WORKBOOK_BODY)],
    )
    .await;
    assert_scoped_recall(
        &memory,
        &scoped_query("finance"),
        now,
        &[
            (global_id.as_str(), WORKBOOK_BODY),
            (finance_id.as_str(), WORKBOOK_BODY),
        ],
    )
    .await;
    assert_scoped_recall(
        &memory,
        &scoped_query("sales"),
        now,
        &[(global_id.as_str(), WORKBOOK_BODY)],
    )
    .await;

    let reopened = service(dir.path());
    let repeat = reopened.dream_consolidate(now).unwrap();
    assert!(repeat.merged_duplicates.is_empty());
    assert_scoped_recall(
        &reopened,
        &scoped_query("finance"),
        now,
        &[
            (global_id.as_str(), WORKBOOK_BODY),
            (finance_id.as_str(), WORKBOOK_BODY),
        ],
    )
    .await;
}

#[tokio::test]
async fn dream_keeps_summaries_from_different_contracts_separate() {
    for contract_b_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let memory = service(dir.path());
        let contract_entries = if contract_b_first {
            [
                ("Contract B", "Source contract B terms."),
                ("Contract A", "Source contract A terms."),
            ]
        } else {
            [
                ("Contract A", "Source contract A terms."),
                ("Contract B", "Source contract B terms."),
            ]
        };
        let contract_ids = add_entries(&memory, &contract_entries);
        let contract_a = contract_ids[if contract_b_first { 1 } else { 0 }].clone();
        let contract_b = contract_ids[if contract_b_first { 0 } else { 1 }].clone();

        let summary_entries = if contract_b_first {
            [
                ("b-export", contract_b.clone()),
                ("a-export", contract_a.clone()),
            ]
        } else {
            [
                ("a-export", contract_a.clone()),
                ("b-export", contract_b.clone()),
            ]
        };
        let batch = summary_entries
            .iter()
            .fold(WriteBatch::new(), |batch, (name, source)| {
                let mut draft =
                    MemoryEntryDraft::new(*name, *name, MemoryType::User, WORKBOOK_BODY);
                draft.derived_from = vec![source.clone()];
                batch.add(draft)
            });
        let summary_ids: BTreeMap<_, _> = memory
            .apply(batch, WriteSource::User)
            .unwrap()
            .applied
            .into_iter()
            .map(|entry| (entry.name, entry.id))
            .collect();
        let a_export = summary_ids["a-export"].clone();
        let b_export = summary_ids["b-export"].clone();
        for (id, source) in [(&a_export, &contract_a), (&b_export, &contract_b)] {
            let entry = memory.store().read_entry(id).unwrap();
            assert_eq!(entry.derived_from, vec![source.clone()]);
        }

        let now = now_millis();
        assert_summaries_usable(
            &memory,
            "editable workbook",
            now,
            &[a_export.as_str(), b_export.as_str()],
            &[],
        )
        .await;

        let report = memory.dream_consolidate(now).unwrap();
        assert!(
            report.merged_duplicates.is_empty(),
            "来自不同合同的约定不应合并: {:?}",
            report.merged_duplicates
        );
        for id in [&a_export, &b_export] {
            let entry = memory.store().read_entry(id).unwrap();
            assert_eq!(entry.superseded_by, None);
            assert_eq!(entry.body, WORKBOOK_BODY);
            assert_eq!(entry.derived_from.len(), 1);
        }
        assert_summaries_usable(
            &memory,
            "editable workbook",
            now,
            &[a_export.as_str(), b_export.as_str()],
            &[],
        )
        .await;

        let reopened = service(dir.path());
        let repeat = reopened.dream_consolidate(now).unwrap();
        assert!(repeat.merged_duplicates.is_empty());
        assert_summaries_usable(
            &reopened,
            "editable workbook",
            now,
            &[a_export.as_str(), b_export.as_str()],
            &[],
        )
        .await;

        // 只改合同 A：由 A 派生的 a-export 需要复核，由 B 派生的 b-export 不受影响。
        reopened
            .apply(
                WriteBatch::new().replace(
                    contract_a.as_str(),
                    MemoryEntryDraft::new(
                        "Contract A",
                        "Contract A",
                        MemoryType::User,
                        "Updated contract A terms.",
                    ),
                ),
                WriteSource::User,
            )
            .unwrap();
        let entry_a = reopened.store().read_entry(&a_export).unwrap();
        assert!(entry_a.requires_reverification);
        assert_eq!(entry_a.superseded_by, None);
        let entry_b = reopened.store().read_entry(&b_export).unwrap();
        assert!(!entry_b.requires_reverification);
        assert_eq!(entry_b.superseded_by, None);
        assert_eq!(entry_b.body, WORKBOOK_BODY);
        assert_summaries_usable(
            &reopened,
            "editable workbook",
            now,
            &[b_export.as_str()],
            &[a_export.as_str()],
        )
        .await;
    }
}

#[tokio::test]
async fn dream_keeps_joint_and_single_source_summaries_separate() {
    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let contract_ids = add_entries(
        &memory,
        &[
            ("Contract A", "Source contract A terms."),
            ("Contract B", "Source contract B terms."),
        ],
    );
    let contract_a = contract_ids[0].clone();
    let contract_b = contract_ids[1].clone();
    let mut joint_draft = MemoryEntryDraft::new(
        "joint-export",
        "joint-export",
        MemoryType::User,
        WORKBOOK_BODY,
    );
    joint_draft.derived_from = vec![contract_a.clone(), contract_b.clone()];
    let mut single_draft = MemoryEntryDraft::new(
        "single-export",
        "single-export",
        MemoryType::User,
        WORKBOOK_BODY,
    );
    single_draft.derived_from = vec![contract_a.clone()];
    let ids: BTreeMap<_, _> = memory
        .apply(
            WriteBatch::new().add(single_draft).add(joint_draft),
            WriteSource::User,
        )
        .unwrap()
        .applied
        .into_iter()
        .map(|entry| (entry.name, entry.id))
        .collect();
    let joint = ids["joint-export"].clone();
    let single = ids["single-export"].clone();

    let now = now_millis();
    assert_summaries_usable(
        &memory,
        "editable workbook",
        now,
        &[joint.as_str(), single.as_str()],
        &[],
    )
    .await;

    let report = memory.dream_consolidate(now).unwrap();
    assert!(
        report.merged_duplicates.is_empty(),
        "联合来源与单来源的摘要不应合并: {:?}",
        report.merged_duplicates
    );
    assert_eq!(
        memory.store().read_entry(&joint).unwrap().derived_from,
        vec![contract_a.clone(), contract_b.clone()]
    );
    assert_eq!(
        memory.store().read_entry(&single).unwrap().derived_from,
        vec![contract_a.clone()]
    );

    // 改合同 B：联合来源的摘要依赖 B，需要复核；单来源摘要只依赖 A，仍可直接使用。
    memory
        .apply(
            WriteBatch::new().replace(
                contract_b.as_str(),
                MemoryEntryDraft::new(
                    "Contract B",
                    "Contract B",
                    MemoryType::User,
                    "Updated contract B terms.",
                ),
            ),
            WriteSource::User,
        )
        .unwrap();
    assert!(
        memory
            .store()
            .read_entry(&joint)
            .unwrap()
            .requires_reverification
    );
    assert!(
        !memory
            .store()
            .read_entry(&single)
            .unwrap()
            .requires_reverification
    );
    assert_summaries_usable(
        &memory,
        "editable workbook",
        now,
        &[single.as_str()],
        &[joint.as_str()],
    )
    .await;
}

#[tokio::test]
async fn dream_merges_true_duplicates_with_identical_scope_and_sources() {
    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let contract_ids = add_entries(&memory, &[("Contract X", "Source contract X terms.")]);
    let contract = contract_ids[0].clone();
    let scope = preference_scope("finance");
    let entries = [("Copy one", WORKBOOK_BODY), ("Copy two", WORKBOOK_BODY)];
    let ids: BTreeMap<_, _> = entries
        .iter()
        .map(|(name, _)| *name)
        .zip(add_entries(&memory, &entries))
        .collect();
    let first = ids["Copy one"].clone();
    let second = ids["Copy two"].clone();
    for id in [&first, &second] {
        let entry = memory.store().read_entry(id).unwrap();
        let mut draft = entry.to_draft();
        draft.derived_from = vec![contract.clone()];
        memory
            .apply(
                WriteBatch::new().replace(id.as_str(), draft),
                WriteSource::User,
            )
            .unwrap();
        let entry = memory.store().read_entry(id).unwrap();
        memory
            .set_preference_scope(id.as_str(), entry.revision, Some(scope.clone()))
            .unwrap();
    }

    let now = now_millis();
    assert_scoped_recall(
        &memory,
        &scoped_query("finance"),
        now,
        &[
            (first.as_str(), WORKBOOK_BODY),
            (second.as_str(), WORKBOOK_BODY),
        ],
    )
    .await;

    let report = memory.dream_consolidate(now).unwrap();
    assert_eq!(report.merged_duplicates.len(), 1);
    assert_eq!(report.merged_duplicates[0].kept_id, first);
    assert_eq!(report.merged_duplicates[0].archived_id, second);
    let kept = memory.store().read_entry(&first).unwrap();
    assert_eq!(kept.superseded_by, None);
    assert_eq!(kept.preference_scope, Some(scope));
    assert_eq!(kept.derived_from, vec![contract]);
    let archived = memory.store().read_entry(&second).unwrap();
    assert_eq!(archived.superseded_by.as_deref(), Some(first.as_str()));
    assert_scoped_recall(
        &memory,
        &scoped_query("finance"),
        now,
        &[(first.as_str(), WORKBOOK_BODY)],
    )
    .await;
}

#[tokio::test]
async fn dream_merge_keeps_archived_name_for_recall_and_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let ids = add_entries(
        &memory,
        &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
    );
    assert_eq!(ids, vec!["annual-export".to_string(), "zircon".to_string()]);
    let now = now_millis();

    let before = recall_at(&memory, "zircon", now).await;
    assert_eq!(before.selected.len(), 1);
    assert_eq!(before.selected[0].id, "zircon");
    assert!(before.selected[0].matched_alias.is_none());

    let report = memory.dream_consolidate(now).unwrap();
    assert_eq!(report.merged_duplicates.len(), 1);
    assert_eq!(report.merged_duplicates[0].archived_id, "zircon");
    assert_eq!(report.merged_duplicates[0].kept_id, "annual-export");

    let kept = memory.store().read_entry("annual-export").unwrap();
    let archived = memory.store().read_entry("zircon").unwrap();
    assert_eq!(archived.revision, 2);
    assert_eq!(archived.superseded_by.as_deref(), Some("annual-export"));
    assert_eq!(
        kept.aliases,
        vec![MemoryAlias {
            name: "Zircon".to_string(),
            source_id: "zircon".to_string(),
            source_revision: archived.revision,
        }]
    );
    let kept_bytes = fs::read(memory.store().paths().entry_path("annual-export")).unwrap();
    let kept_text = String::from_utf8(kept_bytes.clone()).unwrap();
    let aliases_line = kept_text
        .lines()
        .position(|line| line.starts_with("aliases:"))
        .expect("aliases should be written to frontmatter");
    assert!(aliases_line < 30);
    let reparsed = MemoryEntry::from_topic_bytes(&kept_bytes, "annual-export").unwrap();
    assert_eq!(reparsed.aliases, kept.aliases);

    let old_name = recall_at(&memory, "zircon", now).await;
    let current_name = recall_at(&memory, "annual export", now).await;
    let body_word = recall_at(&memory, "editable workbook", now).await;
    for report in [&old_name, &current_name, &body_word] {
        assert_eq!(report.selected.len(), 1);
        assert_eq!(report.selected[0].id, "annual-export");
        assert_eq!(report.selected[0].body, WORKBOOK_BODY);
        assert_eq!(report.manifest_count, 1);
        assert_eq!(report.strategy, RecallStrategy::Heuristic);
    }
    assert_eq!(old_name.tokens_estimated, current_name.tokens_estimated);
    assert_eq!(
        old_name.selected[0].matched_alias.as_deref(),
        Some("Zircon")
    );
    assert!(current_name.selected[0].matched_alias.is_none());
    assert!(body_word.selected[0].matched_alias.is_none());

    let old_receipt = old_name.receipt();
    assert_eq!(old_receipt.recalled.len(), 1);
    assert_eq!(
        old_receipt.recalled[0].matched_alias.as_deref(),
        Some("Zircon")
    );
    let old_receipt_json = serde_json::to_string(&old_receipt).unwrap();
    assert!(old_receipt_json.contains("\"matched_alias\":\"Zircon\""));
    let current_receipt_json = serde_json::to_string(&current_name.receipt()).unwrap();
    assert!(!current_receipt_json.contains("matched_alias"));
    let body_receipt_json = serde_json::to_string(&body_word.receipt()).unwrap();
    assert!(!body_receipt_json.contains("matched_alias"));
}

#[tokio::test]
async fn alias_is_disabled_by_another_active_entry_with_the_old_name() {
    let dir = tempfile::tempdir().unwrap();
    let (memory, kept_id, _, now) = merged_workbook(dir.path());
    let active = MemoryEntry::from_draft(
        MemoryEntryDraft::new("Zircon", "Zircon", MemoryType::User, "Active zircon note."),
        "zircon-active".to_string(),
        1,
    );
    fs::write(
        memory.store().paths().entry_path("zircon-active"),
        active.to_file_bytes(),
    )
    .unwrap();
    let report = recall_at(&memory, "zircon", now).await;
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, "zircon-active");
    assert!(report.selected[0].matched_alias.is_none());
    assert!(report.selected.iter().all(|memory| memory.id != kept_id));

    let dir = tempfile::tempdir().unwrap();
    let (memory, kept_id, _, now) = merged_workbook(dir.path());
    let project_dir = tempfile::tempdir().unwrap();
    let project_store = MemoryStore::open(
        ScopePaths::at_root(MemoryScope::Project, project_dir.path()),
        MemoryConfig::default(),
    )
    .unwrap();
    let project_entry = MemoryEntry::from_draft(
        MemoryEntryDraft::new(
            "Zircon",
            "Zircon",
            MemoryType::User,
            "Active project zircon note.",
        ),
        "project-zircon".to_string(),
        1,
    );
    fs::write(
        project_store.paths().entry_path("project-zircon"),
        project_entry.to_file_bytes(),
    )
    .unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(now);
    let mut entries = project_store.scan_manifest_at(time).unwrap().entries;
    entries.extend(memory.store().scan_manifest_at(time).unwrap().entries);
    let manifest = Manifest {
        entries,
        scanned_files: 0,
        read_files: 0,
        truncated: false,
        errors: Vec::new(),
    };
    let mut session = RecallSession::new();
    let report = session
        .recall_from_manifest(manifest, "zircon", None, &RecallConfig::default())
        .await
        .unwrap();
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, "project-zircon");
    assert_eq!(report.selected[0].layer, MemoryLayer::ProjectShared);
    assert!(report.selected[0].matched_alias.is_none());
    assert!(report.selected.iter().all(|memory| memory.id != kept_id));
}

#[tokio::test]
async fn alias_is_not_used_after_hold_forget_undo_or_rename() {
    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, _, now) = merged_workbook(dir.path());
        let kept = memory.store().read_entry(&kept_id).unwrap();
        memory
            .set_recall_hold(&kept_id, kept.revision, Some(0), now)
            .unwrap();
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.is_empty());
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, archived_id, now) = merged_workbook(dir.path());
        let archived = memory.store().read_entry(&archived_id).unwrap();
        memory
            .set_recall_hold(&archived_id, archived.revision, Some(0), now)
            .unwrap();
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.iter().all(|memory| memory.id != kept_id));
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, archived_id, now) = merged_workbook(dir.path());
        memory
            .forget(
                &archived_id,
                "alias source forgotten",
                now,
                WriteSource::User,
            )
            .unwrap();
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.iter().all(|memory| memory.id != kept_id));
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, _, now) = merged_workbook(dir.path());
        memory
            .forget(&kept_id, "alias kept forgotten", now, WriteSource::User)
            .unwrap();
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.is_empty());
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let memory = service(dir.path());
        let ids = add_entries(
            &memory,
            &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
        );
        let now = now_millis();
        let report = memory.dream_consolidate(now).unwrap();
        assert_eq!(report.merged_duplicates.len(), 1);
        let receipt = report.write.clone().unwrap().receipt.clone().unwrap();
        let kept_undo = receipt
            .entries
            .iter()
            .find(|item| item.id == ids[0])
            .unwrap()
            .undo_id
            .clone();
        let archived_undo = receipt
            .entries
            .iter()
            .find(|item| item.id == ids[1])
            .unwrap()
            .undo_id
            .clone();
        memory.undo(&kept_undo).unwrap();
        let kept = memory.store().read_entry(&ids[0]).unwrap();
        assert!(kept.aliases.is_empty());
        assert!(kept.superseded_by.is_none());
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.iter().all(|memory| memory.id != ids[0]));
        memory.undo(&archived_undo).unwrap();
        let archived = memory.store().read_entry(&ids[1]).unwrap();
        assert!(archived.superseded_by.is_none());
        let report = recall_at(&memory, "zircon", now).await;
        assert_eq!(report.selected.len(), 1);
        assert_eq!(report.selected[0].id, ids[1]);
        assert!(report.selected[0].matched_alias.is_none());
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, archived_id, now) = merged_workbook(dir.path());
        let archived = memory.store().read_entry(&archived_id).unwrap();
        assert_eq!(archived.revision, 2);
        memory
            .apply(
                WriteBatch::new().replace(
                    &archived_id,
                    MemoryEntryDraft::new(
                        "Zircon renamed",
                        "Zircon renamed",
                        MemoryType::User,
                        WORKBOOK_BODY,
                    ),
                ),
                WriteSource::User,
            )
            .unwrap();
        let renamed = memory.store().read_entry(&archived_id).unwrap();
        assert_eq!(renamed.name, "Zircon renamed");
        assert_eq!(renamed.revision, 3);
        assert_eq!(renamed.superseded_by.as_deref(), Some(kept_id.as_str()));
        let report = recall_at(&memory, "zircon", now).await;
        assert!(report.selected.is_empty());
    }

    {
        let dir = tempfile::tempdir().unwrap();
        let (memory, kept_id, _, now) = merged_workbook(dir.path());
        let mut kept = memory.store().read_entry(&kept_id).unwrap();
        kept.name = "Zircon".to_string();
        kept.description = "Zircon".to_string();
        kept.revision += 1;
        fs::write(
            memory.store().paths().entry_path(&kept_id),
            kept.to_file_bytes(),
        )
        .unwrap();
        let report = recall_at(&memory, "zircon", now).await;
        assert_eq!(report.selected.len(), 1);
        assert_eq!(report.selected[0].id, kept_id);
        assert_eq!(report.selected[0].name, "Zircon");
        assert!(report.selected[0].matched_alias.is_none());
        let receipt = report.receipt();
        assert!(receipt.recalled[0].matched_alias.is_none());
    }
}

#[tokio::test]
async fn alias_recall_keeps_candidate_count_and_budget_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let unmerged_memory = service(dir.path());
    let unmerged_ids = add_entries(
        &unmerged_memory,
        &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
    );
    assert_eq!(unmerged_ids.len(), 2);
    let unmerged_now = now_millis();
    let unmerged = probe_recall(&unmerged_memory, "zircon", unmerged_now).await;

    let dir = tempfile::tempdir().unwrap();
    let (archived_memory, kept_id, _, archived_now) = merged_workbook(dir.path());
    let mut kept = archived_memory.store().read_entry(&kept_id).unwrap();
    kept.aliases.clear();
    fs::write(
        archived_memory.store().paths().entry_path(&kept_id),
        kept.to_file_bytes(),
    )
    .unwrap();
    let archived = probe_recall(&archived_memory, "zircon", archived_now).await;

    let dir = tempfile::tempdir().unwrap();
    let (alias_memory, kept_id, _, alias_now) = merged_workbook(dir.path());
    let alias = probe_recall(&alias_memory, "zircon", alias_now).await;
    let current = recall_at(&alias_memory, "annual export", alias_now).await;

    assert_eq!(unmerged.hits_and_misdirects("zircon"), (1, 0));
    assert_eq!(archived.hits_and_misdirects(&kept_id), (0, 0));
    assert_eq!(alias.hits_and_misdirects(&kept_id), (1, 0));
    assert_eq!(alias.matched_aliases, vec![Some("Zircon".to_string())]);
    assert!(archived.matched_aliases.is_empty());
    assert!(unmerged.matched_aliases.iter().all(Option::is_none));

    assert_eq!(unmerged.candidate_count, 2);
    assert_eq!(archived.candidate_count, 1);
    assert_eq!(alias.candidate_count, archived.candidate_count);
    assert!(alias.candidate_count <= unmerged.candidate_count);
    assert_eq!(alias.manifest_count, archived.manifest_count);
    assert_eq!(alias.manifest_count, 1);
    assert_eq!(unmerged.manifest_count, 2);
    assert_eq!(
        alias.candidate_text_len,
        archived.candidate_text_len + "  aliases: Zircon\n".len()
    );
    assert!(alias.tokens_estimated > 0);
    assert_eq!(alias.tokens_estimated, current.tokens_estimated);
    assert_eq!(archived.tokens_estimated, 0);
    assert!(unmerged.tokens_estimated > 0);
    let loose_limit = Duration::from_secs(10);
    assert!(unmerged.elapsed < loose_limit);
    assert!(archived.elapsed < loose_limit);
    assert!(alias.elapsed < loose_limit);
}

#[tokio::test]
async fn dream_does_not_alias_different_scope_derived_or_resolved_supersessions() {
    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let ids = add_entries(
        &memory,
        &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
    );
    for (id, audience) in [(&ids[0], "finance"), (&ids[1], "legal")] {
        let entry = memory.store().read_entry(id).unwrap();
        memory
            .set_preference_scope(id, entry.revision, Some(preference_scope(audience)))
            .unwrap();
    }
    let now = now_millis();
    let report = memory.dream_consolidate(now).unwrap();
    assert!(report.merged_duplicates.is_empty());
    for id in &ids {
        let entry = memory.store().read_entry(id).unwrap();
        assert!(entry.aliases.is_empty());
        assert!(entry.superseded_by.is_none());
    }
    let scoped_query = format!("@deliverable audience=finance\nzircon");
    let report = recall_at(&memory, &scoped_query, now).await;
    assert!(report.selected.iter().all(|memory| memory.id != ids[0]));

    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let contracts = add_entries(
        &memory,
        &[
            ("Contract A", "Source contract A terms."),
            ("Contract B", "Source contract B terms."),
        ],
    );
    let ids = add_entries(
        &memory,
        &[("Annual export", WORKBOOK_BODY), ("Zircon", WORKBOOK_BODY)],
    );
    for (id, contract) in [(&ids[0], &contracts[0]), (&ids[1], &contracts[1])] {
        let entry = memory.store().read_entry(id).unwrap();
        let mut draft = entry.to_draft();
        draft.derived_from = vec![contract.clone()];
        memory
            .apply(
                WriteBatch::new().replace(id.as_str(), draft),
                WriteSource::User,
            )
            .unwrap();
    }
    let now = now_millis();
    let report = memory.dream_consolidate(now).unwrap();
    assert!(report.merged_duplicates.is_empty());
    for id in &ids {
        let entry = memory.store().read_entry(id).unwrap();
        assert!(entry.aliases.is_empty());
        assert!(entry.superseded_by.is_none());
    }
    let report = recall_at(&memory, "zircon", now).await;
    assert!(report.selected.iter().all(|memory| memory.id != ids[0]));

    let dir = tempfile::tempdir().unwrap();
    let memory = service(dir.path());
    let ids = add_entries(
        &memory,
        &[
            ("Legacy workbook", "Retain the editable workbook."),
            ("Signed ledger", "Keep the signed ledger."),
        ],
    );
    let mut legacy = memory.store().read_entry(&ids[0]).unwrap();
    legacy.superseded_by = Some(ids[1].clone());
    fs::write(
        memory.store().paths().entry_path(&ids[0]),
        legacy.to_file_bytes(),
    )
    .unwrap();
    let now = now_millis();
    let report = memory.dream_consolidate(now).unwrap();
    assert!(report.merged_duplicates.is_empty());
    assert!(
        report
            .resolved_supersessions
            .iter()
            .any(|merge| merge.archived_id == ids[0] && merge.kept_id == ids[1])
    );
    for id in &ids {
        let entry = memory.store().read_entry(id).unwrap();
        assert!(entry.aliases.is_empty());
    }
    let report = recall_at(&memory, "legacy workbook", now).await;
    assert!(report.selected.iter().all(|memory| memory.id != ids[1]));
}
