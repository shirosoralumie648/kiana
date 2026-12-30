//! 停用记忆后的有界补读与截断报告。

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use filetime::FileTime;
use kiana_memory::entry::{PreferenceScope, PreferenceUse};
use kiana_memory::{
    DropReason, Manifest, MemoryConfig, MemoryEntryDraft, MemoryScope, MemorySelector,
    MemoryService, MemoryStatus, MemoryStore, MemoryType, MemoryWriteMetadata, RecallCandidate,
    RecallConfig, RecallReport, RecallSession, RememberOptions, ScopePaths, WriteBatch,
    WriteSource, now_millis, slugify,
};

struct Fixture {
    _dir: tempfile::TempDir,
    service: MemoryService,
    config: MemoryConfig,
}

fn fixture(scan_max_files: usize) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut config = MemoryConfig::default();
    config.limits.scan_max_files = scan_max_files;
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let store = MemoryStore::open(paths, config.clone()).unwrap();
    Fixture {
        _dir: dir,
        service: MemoryService::trusted(store),
        config,
    }
}

fn reopen(fixture: &Fixture) -> MemoryStore {
    let paths = fixture.service.store().paths().clone();
    MemoryStore::open(paths, fixture.config.clone()).unwrap()
}

fn add(service: &MemoryService, name: &str, description: &str, body: &str) -> String {
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                name,
                description,
                MemoryType::User,
                body,
            )),
            WriteSource::Tool,
        )
        .unwrap();
    slugify(name)
}

fn set_mtime(store: &MemoryStore, id: &str, mtime_ms: u64) {
    filetime::set_file_mtime(
        store.paths().entry_path(id),
        FileTime::from_system_time(SystemTime::UNIX_EPOCH + Duration::from_millis(mtime_ms)),
    )
    .unwrap();
}

fn recall_config() -> RecallConfig {
    RecallConfig {
        max_selected: 5,
        token_budget: 2_000,
        provider_timeout: Duration::from_millis(400),
    }
}

fn at(ms: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(ms)
}

fn selected_ids(report: &RecallReport) -> Vec<&str> {
    report
        .selected
        .iter()
        .map(|item| item.id.as_str())
        .collect()
}

fn candidate_ids(manifest: &Manifest) -> Vec<&str> {
    manifest
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect()
}

async fn baseline_recall(store: &MemoryStore, query: &str, now_ms: u64) -> (RecallReport, f64) {
    let started = Instant::now();
    let report = RecallSession::new()
        .recall_at(store, query, None, &recall_config(), at(now_ms))
        .await
        .unwrap();
    (report, started.elapsed().as_secs_f64() * 1000.0)
}

struct NoHeldMetadata {
    hidden_id: String,
    hidden_name: String,
    hidden_description: String,
    visible_id: String,
}

#[async_trait::async_trait]
impl MemorySelector for NoHeldMetadata {
    async fn select(
        &self,
        _query: &str,
        candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        assert!(
            !candidates.iter().any(|candidate| {
                candidate.id == self.hidden_id
                    || candidate.name.contains(&self.hidden_name)
                    || candidate.description.contains(&self.hidden_description)
            }),
            "withheld metadata leaked into selector candidates: {candidates:?}"
        );
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.id == self.visible_id),
            "visible candidate missing: {candidates:?}"
        );
        Ok(vec![self.hidden_id.clone(), self.visible_id.clone()])
    }
}

#[tokio::test]
async fn replay_1_hold_does_not_displace_current_candidate() {
    let fixture = fixture(2);
    let base = now_millis();
    let meeting = add(
        &fixture.service,
        "Meeting notes",
        "sync agenda",
        "weekly planning notes",
    );
    let current = add(
        &fixture.service,
        "Current project",
        "active project",
        "Use the editable workbook for this quarter.",
    );
    let paused = add(
        &fixture.service,
        "Paused project",
        "hidden paused description",
        "private paused secret body",
    );
    set_mtime(fixture.service.store(), &meeting, base - 1_000);
    set_mtime(fixture.service.store(), &current, base - 2_000);
    set_mtime(fixture.service.store(), &paused, base - 3_000);

    let before_manifest = fixture.service.store().scan_manifest_at(at(base)).unwrap();
    let (before, before_ms) =
        baseline_recall(fixture.service.store(), "editable workbook", base).await;
    eprintln!(
        "[replay-1 before hold] scanned={} read={} entries={} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={before_ms:.2}",
        before_manifest.scanned_files,
        before_manifest.read_files,
        before_manifest.entries.len(),
        before_manifest.truncated,
        before.manifest_count,
        before.manifest_truncated,
        selected_ids(&before),
    );
    assert_eq!(before_manifest.scanned_files, 3);
    assert_eq!(before_manifest.read_files, 2);
    assert_eq!(before_manifest.entries.len(), 2);
    assert!(before_manifest.truncated);
    assert_eq!(before.manifest_count, 2);
    assert!(before.manifest_truncated);
    assert_eq!(selected_ids(&before), vec![current.as_str()]);

    let revision = fixture
        .service
        .store()
        .read_entry(&paused)
        .unwrap()
        .revision;
    fixture
        .service
        .set_recall_hold(&paused, revision, Some(0), now_millis())
        .unwrap();
    // 停用会重写文件，固定回最新 mtime 以复现回放顺序。
    set_mtime(fixture.service.store(), &paused, base);
    let reopened = reopen(&fixture);
    let after_manifest = reopened.scan_manifest_at(at(base)).unwrap();
    let after_candidates = candidate_ids(&after_manifest);
    let (after, after_ms) = baseline_recall(&reopened, "editable workbook", base).await;
    eprintln!(
        "[replay-1 after hold] scanned={} read={} entries={} truncated={} candidates={after_candidates:?} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={after_ms:.2}",
        after_manifest.scanned_files,
        after_manifest.read_files,
        after_manifest.entries.len(),
        after_manifest.truncated,
        after.manifest_count,
        after.manifest_truncated,
        selected_ids(&after),
    );
    assert_eq!(after_manifest.scanned_files, 3);
    assert_eq!(after_manifest.read_files, 3);
    assert_eq!(after_manifest.entries.len(), 2);
    assert!(after_manifest.errors.is_empty());
    assert!(!after_manifest.truncated);
    assert_eq!(after_candidates, vec![meeting.as_str(), current.as_str()]);
    assert_eq!(after.manifest_count, 2);
    assert!(!after.manifest_truncated);
    assert_eq!(selected_ids(&after), vec![current.as_str()]);

    let selector = NoHeldMetadata {
        hidden_id: paused.clone(),
        hidden_name: "Paused project".into(),
        hidden_description: "hidden paused description".into(),
        visible_id: current.clone(),
    };
    let selected = RecallSession::new()
        .recall_at(
            &reopened,
            "editable workbook",
            Some(&selector),
            &recall_config(),
            at(base),
        )
        .await
        .unwrap();
    assert_eq!(selected.selected.len(), 1);
    assert_eq!(selected.selected[0].id, current);
    assert!(
        !selected.selected[0]
            .body
            .contains("private paused secret body")
    );
    assert!(
        !selected.selected[0]
            .description
            .contains("hidden paused description")
    );
    assert!(
        !selected
            .message
            .as_ref()
            .unwrap()
            .content
            .contains("Paused project")
    );
}

#[tokio::test]
async fn replay_2_hold_of_oldest_record_keeps_zircon_candidate() {
    let fixture = fixture(200);
    let base = now_millis();
    let mut batch = WriteBatch::new();
    for index in 0..201u32 {
        let body = if index == 199 {
            "Zircon deployment uses the blue pipeline.".to_string()
        } else {
            format!("routine notes for record {index}")
        };
        batch = batch.add(MemoryEntryDraft::new(
            format!("record-{index}"),
            format!("description {index}"),
            MemoryType::User,
            body,
        ));
    }
    fixture.service.apply(batch, WriteSource::Tool).unwrap();
    let store = fixture.service.store();
    for index in 0..201u32 {
        set_mtime(
            store,
            &format!("record-{index}"),
            base - u64::from(index) * 1_000,
        );
    }

    let before_manifest = store.scan_manifest_at(at(base)).unwrap();
    let (before, before_ms) = baseline_recall(store, "Zircon deployment", base).await;
    eprintln!(
        "[replay-2 before hold] scanned={} read={} entries={} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={before_ms:.2}",
        before_manifest.scanned_files,
        before_manifest.read_files,
        before_manifest.entries.len(),
        before_manifest.truncated,
        before.manifest_count,
        before.manifest_truncated,
        selected_ids(&before),
    );
    assert_eq!(before_manifest.scanned_files, 201);
    assert_eq!(before_manifest.read_files, 200);
    assert_eq!(before_manifest.entries.len(), 200);
    assert!(before_manifest.truncated);
    assert_eq!(before.manifest_count, 200);
    assert!(before.manifest_truncated);
    assert_eq!(selected_ids(&before), vec!["record-199"]);

    let revision = store.read_entry("record-200").unwrap().revision;
    fixture
        .service
        .set_recall_hold("record-200", revision, Some(0), now_millis())
        .unwrap();
    set_mtime(store, "record-200", base + 1_000);
    let reopened = reopen(&fixture);
    let after_manifest = reopened.scan_manifest_at(at(base)).unwrap();
    let (after, after_ms) = baseline_recall(&reopened, "Zircon deployment", base).await;
    eprintln!(
        "[replay-2 after hold] scanned={} read={} entries={} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={after_ms:.2}",
        after_manifest.scanned_files,
        after_manifest.read_files,
        after_manifest.entries.len(),
        after_manifest.truncated,
        after.manifest_count,
        after.manifest_truncated,
        selected_ids(&after),
    );
    assert_eq!(after_manifest.scanned_files, 201);
    assert_eq!(after_manifest.read_files, 201);
    assert_eq!(after_manifest.entries.len(), 200);
    assert!(after_manifest.errors.is_empty());
    assert!(!after_manifest.truncated);
    assert!(
        !after_manifest
            .entries
            .iter()
            .any(|entry| entry.id == "record-200")
    );
    assert_eq!(after.manifest_count, 200);
    assert!(!after.manifest_truncated);
    assert_eq!(selected_ids(&after), vec!["record-199"]);
}

#[tokio::test]
async fn all_withheld_entries_yield_empty_manifest_without_errors() {
    let fixture = fixture(2);
    let base = now_millis();
    let ids = [
        add(&fixture.service, "first note", "first", "first body"),
        add(&fixture.service, "second note", "second", "second body"),
        add(&fixture.service, "third note", "third", "third body"),
    ];
    for id in &ids {
        let revision = fixture.service.store().read_entry(id).unwrap().revision;
        fixture
            .service
            .set_recall_hold(id, revision, Some(0), base)
            .unwrap();
    }
    for (index, id) in ids.iter().enumerate() {
        let offset = u64::try_from(index).unwrap() * 1_000;
        set_mtime(fixture.service.store(), id, base - offset);
    }

    let reopened = reopen(&fixture);
    let manifest = reopened.scan_manifest_at(at(base)).unwrap();
    let (report, elapsed_ms) = baseline_recall(&reopened, "first body", base).await;
    eprintln!(
        "[all withheld] scanned={} read={} entries={} truncated={} errors={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={elapsed_ms:.2}",
        manifest.scanned_files,
        manifest.read_files,
        manifest.entries.len(),
        manifest.truncated,
        manifest.errors.len(),
        report.manifest_count,
        report.manifest_truncated,
        selected_ids(&report),
    );
    assert_eq!(manifest.scanned_files, 3);
    assert_eq!(manifest.read_files, 3);
    assert!(manifest.entries.is_empty());
    assert!(manifest.errors.is_empty());
    assert!(!manifest.truncated);
    assert_eq!(report.manifest_count, 0);
    assert!(report.selected.is_empty());
    assert!(report.message.is_none());
    assert!(!report.manifest_truncated);
}

#[tokio::test]
async fn broken_header_is_skipped_without_hiding_valid_candidates() {
    let fixture = fixture(2);
    let base = now_millis();
    let first = add(
        &fixture.service,
        "valid alpha",
        "alpha",
        "alpha routine notes",
    );
    let second = add(
        &fixture.service,
        "valid beta",
        "beta",
        "Use the cobalt trail marker for the workbook.",
    );
    fs::write(
        fixture
            .service
            .store()
            .paths()
            .entry_path("broken-header"),
        "---\nid: INVALID ID\nname: broken entry\ndescription: broken description\n---\nbroken body\n",
    )
    .unwrap();
    set_mtime(fixture.service.store(), &first, base - 2_000);
    set_mtime(fixture.service.store(), &second, base - 1_000);
    set_mtime(fixture.service.store(), "broken-header", base);

    let reopened = reopen(&fixture);
    let manifest = reopened.scan_manifest_at(at(base)).unwrap();
    let (report, elapsed_ms) = baseline_recall(&reopened, "cobalt trail", base).await;
    eprintln!(
        "[broken header] scanned={} read={} entries={} truncated={} errors={} error={:?} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={elapsed_ms:.2}",
        manifest.scanned_files,
        manifest.read_files,
        manifest.entries.len(),
        manifest.truncated,
        manifest.errors.len(),
        manifest.errors.first().map(|error| error.message.as_str()),
        report.manifest_count,
        report.manifest_truncated,
        selected_ids(&report),
    );
    assert_eq!(manifest.scanned_files, 3);
    assert_eq!(manifest.read_files, 3);
    assert_eq!(manifest.errors.len(), 1);
    assert!(manifest.errors[0].message.contains("invalid id"));
    assert_eq!(
        candidate_ids(&manifest),
        vec![second.as_str(), first.as_str()]
    );
    assert!(!manifest.truncated);
    assert_eq!(report.manifest_count, 2);
    assert!(!report.manifest_truncated);
    assert_eq!(selected_ids(&report), vec![second.as_str()]);
}

#[tokio::test]
async fn hold_expiry_reopen_and_release_follow_normal_competition() {
    let fixture = fixture(2);
    let base = now_millis();
    let current = add(
        &fixture.service,
        "Current project",
        "active project",
        "Use the editable workbook for this quarter.",
    );
    let fresh_a = add(
        &fixture.service,
        "Fresh alpha",
        "alpha",
        "alpha routine notes",
    );
    let fresh_b = add(&fixture.service, "Fresh beta", "beta", "beta routine notes");
    let end = base + 10_000;
    let revision = fixture
        .service
        .store()
        .read_entry(&current)
        .unwrap()
        .revision;
    fixture
        .service
        .set_recall_hold(&current, revision, Some(end), base)
        .unwrap();
    set_mtime(fixture.service.store(), &current, base + 3_000);
    set_mtime(fixture.service.store(), &fresh_a, base + 2_000);
    set_mtime(fixture.service.store(), &fresh_b, base + 1_000);

    let reopened = reopen(&fixture);
    let before_manifest = reopened.scan_manifest_at(at(end - 1)).unwrap();
    let (before, before_ms) = baseline_recall(&reopened, "editable workbook", end - 1).await;
    eprintln!(
        "[hold expiry before end] scanned={} read={} candidates={:?} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={before_ms:.2}",
        before_manifest.scanned_files,
        before_manifest.read_files,
        candidate_ids(&before_manifest),
        before_manifest.truncated,
        before.manifest_count,
        before.manifest_truncated,
        selected_ids(&before),
    );
    assert_eq!(before_manifest.scanned_files, 3);
    assert_eq!(before_manifest.read_files, 3);
    assert_eq!(
        candidate_ids(&before_manifest),
        vec![fresh_a.as_str(), fresh_b.as_str()]
    );
    assert!(!before_manifest.truncated);
    assert_eq!(before.manifest_count, 2);
    assert!(!before.manifest_truncated);
    assert!(before.selected.is_empty());

    let reopened_again = reopen(&fixture);
    let boundary_manifest = reopened.scan_manifest_at(at(end)).unwrap();
    let again_manifest = reopened_again.scan_manifest_at(at(end)).unwrap();
    assert_eq!(boundary_manifest, again_manifest);
    let (boundary, boundary_ms) = baseline_recall(&reopened_again, "editable workbook", end).await;
    eprintln!(
        "[hold expiry at end] scanned={} read={} candidates={:?} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={boundary_ms:.2}",
        boundary_manifest.scanned_files,
        boundary_manifest.read_files,
        candidate_ids(&boundary_manifest),
        boundary_manifest.truncated,
        boundary.manifest_count,
        boundary.manifest_truncated,
        selected_ids(&boundary),
    );
    assert_eq!(boundary_manifest.read_files, 2);
    assert_eq!(
        candidate_ids(&boundary_manifest),
        vec![current.as_str(), fresh_a.as_str()]
    );
    assert!(boundary_manifest.truncated);
    assert_eq!(boundary.manifest_count, 2);
    assert!(boundary.manifest_truncated);
    assert_eq!(selected_ids(&boundary), vec![current.as_str()]);

    let held = reopened.read_entry(&current).unwrap();
    fixture
        .service
        .set_recall_hold(&current, held.revision, None, end)
        .unwrap();
    set_mtime(fixture.service.store(), &current, base + 4_000);
    set_mtime(fixture.service.store(), &fresh_a, base + 6_000);
    set_mtime(fixture.service.store(), &fresh_b, base + 5_000);
    let released = reopened_again.scan_manifest_at(at(end)).unwrap();
    let (after_release, release_ms) =
        baseline_recall(&reopened_again, "editable workbook", end).await;
    eprintln!(
        "[release normal competition] scanned={} read={} candidates={:?} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={release_ms:.2}",
        released.scanned_files,
        released.read_files,
        candidate_ids(&released),
        released.truncated,
        after_release.manifest_count,
        after_release.manifest_truncated,
        selected_ids(&after_release),
    );
    assert_eq!(released.scanned_files, 3);
    assert_eq!(released.read_files, 2);
    assert_eq!(
        candidate_ids(&released),
        vec![fresh_a.as_str(), fresh_b.as_str()]
    );
    assert!(released.truncated);
    assert_eq!(after_release.manifest_count, 2);
    assert!(after_release.manifest_truncated);
    assert!(after_release.selected.is_empty());
}

#[tokio::test]
async fn hard_read_limit_reports_truncation_and_full_read_does_not() {
    let hard = fixture(2);
    let base = now_millis();
    let mut batch = WriteBatch::new();
    for index in 0..6u32 {
        let body = if index >= 4 {
            format!("Use the amber marker for record {index}.")
        } else {
            format!("parked notes {index}")
        };
        batch = batch.add(MemoryEntryDraft::new(
            format!("held-{index}"),
            format!("description {index}"),
            MemoryType::User,
            body,
        ));
    }
    hard.service.apply(batch, WriteSource::Tool).unwrap();
    for index in 0..6u32 {
        let id = format!("held-{index}");
        if index < 4 {
            let revision = hard.service.store().read_entry(&id).unwrap().revision;
            hard.service
                .set_recall_hold(&id, revision, Some(0), base)
                .unwrap();
        }
        set_mtime(hard.service.store(), &id, base - u64::from(index) * 1_000);
    }

    let reopened = reopen(&hard);
    let manifest = reopened.scan_manifest_at(at(base)).unwrap();
    let (report, elapsed_ms) = baseline_recall(&reopened, "amber marker", base).await;
    eprintln!(
        "[hard read limit] scanned={} read={} entries={} truncated={} errors={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={elapsed_ms:.2}",
        manifest.scanned_files,
        manifest.read_files,
        manifest.entries.len(),
        manifest.truncated,
        manifest.errors.len(),
        report.manifest_count,
        report.manifest_truncated,
        selected_ids(&report),
    );
    assert_eq!(manifest.scanned_files, 6);
    assert_eq!(manifest.read_files, 4);
    assert!(manifest.entries.is_empty());
    assert!(manifest.errors.is_empty());
    assert!(manifest.truncated);
    assert_eq!(report.manifest_count, 0);
    assert!(report.selected.is_empty());
    assert!(report.manifest_truncated);

    let contrast = fixture(2);
    let contrast_base = now_millis();
    let parked = add(&contrast.service, "parked note", "parked", "parked notes");
    let useful = add(
        &contrast.service,
        "useful note",
        "useful",
        "Use the jade marker for the workbook.",
    );
    let other = add(&contrast.service, "other note", "other", "other notes");
    let revision = contrast
        .service
        .store()
        .read_entry(&parked)
        .unwrap()
        .revision;
    contrast
        .service
        .set_recall_hold(&parked, revision, Some(0), contrast_base)
        .unwrap();
    set_mtime(contrast.service.store(), &parked, contrast_base);
    set_mtime(contrast.service.store(), &useful, contrast_base - 1_000);
    set_mtime(contrast.service.store(), &other, contrast_base - 2_000);
    let contrast_reopened = reopen(&contrast);
    let contrast_manifest = contrast_reopened
        .scan_manifest_at(at(contrast_base))
        .unwrap();
    let (contrast_report, contrast_ms) =
        baseline_recall(&contrast_reopened, "jade marker", contrast_base).await;
    eprintln!(
        "[full read contrast] scanned={} read={} entries={} truncated={} manifest_count={} manifest_truncated={} selected={:?} elapsed_ms={contrast_ms:.2}",
        contrast_manifest.scanned_files,
        contrast_manifest.read_files,
        contrast_manifest.entries.len(),
        contrast_manifest.truncated,
        contrast_report.manifest_count,
        contrast_report.manifest_truncated,
        selected_ids(&contrast_report),
    );
    assert_eq!(contrast_manifest.scanned_files, 3);
    assert_eq!(contrast_manifest.read_files, 3);
    assert_eq!(
        candidate_ids(&contrast_manifest),
        vec![useful.as_str(), other.as_str()]
    );
    assert!(!contrast_manifest.truncated);
    assert_eq!(contrast_report.manifest_count, 2);
    assert!(!contrast_report.manifest_truncated);
    assert_eq!(selected_ids(&contrast_report), vec![useful.as_str()]);
}

const INTERNAL_QUERY: &str = "@deliverable audience=internal\n内部周报：本周进展。";
const PUBLIC_QUERY: &str = "@deliverable audience=public\n对外周报：本周进展。";
const UNLABELLED_QUERY: &str = "请写本周周报。";

fn audience_scope(audience: &str) -> PreferenceScope {
    PreferenceScope {
        original: format!("{audience} weekly report preference"),
        scene: None,
        topic: None,
        audience: Some(audience.to_string()),
        goal: None,
    }
}

fn add_derived(
    service: &MemoryService,
    name: &str,
    description: &str,
    body: &str,
    derived_from: &[&str],
) -> String {
    let mut draft = MemoryEntryDraft::new(name, description, MemoryType::User, body);
    draft.derived_from = derived_from.iter().map(|id| (*id).to_string()).collect();
    service
        .apply(WriteBatch::new().add(draft), WriteSource::Tool)
        .unwrap();
    slugify(name)
}

fn apply_scope(service: &MemoryService, id: &str, scope: Option<PreferenceScope>) {
    let revision = service.store().read_entry(id).unwrap().revision;
    service.set_preference_scope(id, revision, scope).unwrap();
}

struct PrioritySelector {
    priority: Vec<String>,
}

#[async_trait::async_trait]
impl MemorySelector for PrioritySelector {
    async fn select(
        &self,
        _query: &str,
        candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        // 只返回调用方点名的候选，按 priority 顺序；没点名的候选不参与这次召回。
        Ok(self
            .priority
            .iter()
            .filter(|id| candidates.iter().any(|candidate| &candidate.id == *id))
            .cloned()
            .collect())
    }
}

async fn recall_with(
    store: &MemoryStore,
    query: &str,
    priority: &[&str],
    max_selected: usize,
    now_ms: u64,
) -> RecallReport {
    let selector = PrioritySelector {
        priority: priority.iter().map(|id| (*id).to_string()).collect(),
    };
    let mut config = recall_config();
    config.max_selected = max_selected;
    RecallSession::new()
        .recall_at(store, query, Some(&selector), &config, at(now_ms))
        .await
        .unwrap()
}

#[tokio::test]
async fn priority_selector_returns_only_requested_available_candidates() {
    let fixture = fixture(20);
    let first = add(&fixture.service, "First", "first", "First body.");
    let second = add(&fixture.service, "Second", "second", "Second body.");
    let report = recall_with(
        fixture.service.store(),
        "first second",
        &[first.as_str(), "missing"],
        5,
        now_millis(),
    )
    .await;
    assert_eq!(selected_ids(&report), vec![first.as_str()]);
    assert!(!selected_ids(&report).contains(&second.as_str()));
    let content = report.message.unwrap().content;
    assert!(content.contains("First body."));
    assert!(!content.contains("Second body."));
}

fn sorted(ids: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
    ids.sort();
    ids
}

fn sorted_selected(report: &RecallReport) -> Vec<String> {
    let mut ids: Vec<String> = report.selected.iter().map(|item| item.id.clone()).collect();
    ids.sort();
    ids
}

fn dropped_reason(report: &RecallReport, id: &str) -> Option<DropReason> {
    report
        .dropped
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.reason.clone())
}

fn selected_body<'a>(report: &'a RecallReport, id: &str) -> Option<&'a str> {
    report
        .selected
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.body.as_str())
}

fn selected_applicability<'a>(report: &'a RecallReport, id: &str) -> Option<&'a PreferenceUse> {
    report
        .selected
        .iter()
        .find(|item| item.id == id)
        .and_then(|item| item.applicability.as_ref())
}

async fn assert_scope_matrix(
    service: &MemoryService,
    pref: &str,
    checklist: &str,
    scoped_checklist: &str,
) {
    let store = service.store();
    let now = now_millis();
    let ids = [pref, checklist, scoped_checklist];
    let internal = recall_with(store, INTERNAL_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&internal), sorted(&ids));
    for id in ids {
        assert!(
            selected_body(&internal, id).is_some_and(|body| body.contains("blue cover")),
            "internal query should attach body for {id}"
        );
        assert_eq!(
            selected_applicability(&internal, id),
            Some(&PreferenceUse::Entire),
            "internal query should attach {id} as a whole"
        );
        assert!(
            !store.read_entry(id).unwrap().requires_reverification,
            "{id} should not be marked for review"
        );
    }

    for (label, query) in [("public", PUBLIC_QUERY), ("unlabelled", UNLABELLED_QUERY)] {
        let report = recall_with(store, query, &ids, 5, now).await;
        assert!(
            report.selected.is_empty(),
            "{label} query should select nothing: {:?}",
            selected_ids(&report)
        );
        for id in ids {
            assert_eq!(
                dropped_reason(&report, id),
                Some(DropReason::OutsideScope),
                "{label} query should drop {id} outside scope"
            );
        }
        assert!(report.message.is_none());
    }
}

#[tokio::test]
async fn derived_scope_matrix_matches_three_audiences_in_any_write_order() {
    let scoped_first = fixture(20);
    let service = &scoped_first.service;
    let pref = add(
        service,
        "Weekly Preference",
        "preference",
        "Use the blue cover for internal weekly reports.",
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    let checklist = add_derived(
        service,
        "Weekly Checklist",
        "checklist",
        "Checklist: confirm the blue cover is set.",
        &[pref.as_str()],
    );
    let scoped = add_derived(
        service,
        "Weekly Checklist Scoped",
        "scoped checklist",
        "Scoped checklist: confirm the blue cover is set.",
        &[pref.as_str()],
    );
    apply_scope(service, &scoped, Some(audience_scope("internal")));
    assert_scope_matrix(service, &pref, &checklist, &scoped).await;

    let derived_first = fixture(20);
    let service = &derived_first.service;
    let pref = add(
        service,
        "Weekly Preference",
        "preference",
        "Use the blue cover for internal weekly reports.",
    );
    let checklist = add_derived(
        service,
        "Weekly Checklist",
        "checklist",
        "Checklist: confirm the blue cover is set.",
        &[pref.as_str()],
    );
    let scoped = add_derived(
        service,
        "Weekly Checklist Scoped",
        "scoped checklist",
        "Scoped checklist: confirm the blue cover is set.",
        &[pref.as_str()],
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    apply_scope(service, &scoped, Some(audience_scope("internal")));
    assert_scope_matrix(service, &pref, &checklist, &scoped).await;
}

#[tokio::test]
async fn two_level_chain_follows_original_preference_scope_change_and_cycle_is_safe() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let pref = add(
        service,
        "Weekly Preference",
        "preference",
        "Use the blue cover for internal weekly reports.",
    );
    let checklist = add_derived(
        service,
        "Weekly Checklist",
        "checklist",
        "Checklist: confirm the blue cover.",
        &[pref.as_str()],
    );
    let outline = add_derived(
        service,
        "Weekly Outline",
        "outline",
        "Outline: intro, results, checklist.",
        &[checklist.as_str()],
    );
    let ids = [pref.as_str(), checklist.as_str(), outline.as_str()];

    let unscoped = recall_with(store, UNLABELLED_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&unscoped), sorted(&ids));

    apply_scope(service, &pref, Some(audience_scope("internal")));
    let updated = store.read_entry(&pref).unwrap();
    assert_eq!(updated.revision, 2);
    assert!(updated.body.contains("blue cover"));
    assert!(
        !store
            .read_entry(&checklist)
            .unwrap()
            .requires_reverification
    );
    assert!(!store.read_entry(&outline).unwrap().requires_reverification);

    let internal = recall_with(store, INTERNAL_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&internal), sorted(&ids));
    for id in ids {
        assert!(
            selected_body(&internal, id).is_some_and(|body| !body.is_empty()),
            "internal query should keep body for {id}"
        );
    }

    let public = recall_with(store, PUBLIC_QUERY, &ids, 5, now).await;
    assert!(public.selected.is_empty());
    for id in ids {
        assert_eq!(dropped_reason(&public, id), Some(DropReason::OutsideScope));
    }

    apply_scope(service, &pref, None);
    let reopened_public = recall_with(store, PUBLIC_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&reopened_public), sorted(&ids));

    // 互相引用的派生条目不会无限递归，并保守沿用来源范围。
    // Use a separate store so unrelated, eligible weekly entries do not fill the selection.
    let cycle_fixture = self::fixture(20);
    let service = &cycle_fixture.service;
    let store = service.store();
    let cycle_a = add_derived(
        service,
        "Cycle Alpha",
        "cycle a",
        "Cycle alpha body.",
        &["cycle-beta"],
    );
    let cycle_b = add_derived(
        service,
        "Cycle Beta",
        "cycle b",
        "Cycle beta body.",
        &["cycle-alpha"],
    );
    assert_eq!(cycle_a, "cycle-alpha");
    assert_eq!(cycle_b, "cycle-beta");
    apply_scope(service, &cycle_a, Some(audience_scope("internal")));
    let cycle_ids = [cycle_a.as_str(), cycle_b.as_str()];
    // The earlier weekly entries remain eligible in their original store.
    let original = recall_with(fixture.service.store(), PUBLIC_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&original), sorted(&ids));
    let internal_cycle = recall_with(store, INTERNAL_QUERY, &cycle_ids, 5, now).await;
    assert_eq!(sorted_selected(&internal_cycle), sorted(&cycle_ids));
    let public_cycle = recall_with(store, PUBLIC_QUERY, &cycle_ids, 5, now).await;
    assert!(public_cycle.selected.is_empty());
    for id in cycle_ids {
        assert_eq!(
            dropped_reason(&public_cycle, id),
            Some(DropReason::OutsideScope)
        );
    }

    // In a shared store, selection also includes the three eligible weekly entries.
    let original_service = &fixture.service;
    let original_store = original_service.store();
    let shared_a = add_derived(
        original_service,
        "Shared Alpha",
        "cycle a",
        "Shared alpha body.",
        &["shared-beta"],
    );
    let shared_b = add_derived(
        original_service,
        "Shared Beta",
        "cycle b",
        "Shared beta body.",
        &["shared-alpha"],
    );
    apply_scope(
        original_service,
        &shared_a,
        Some(audience_scope("internal")),
    );
    let all_ids = [
        pref.as_str(),
        checklist.as_str(),
        outline.as_str(),
        shared_a.as_str(),
        shared_b.as_str(),
    ];
    let shared_internal = recall_with(original_store, INTERNAL_QUERY, &all_ids, 5, now).await;
    assert_eq!(sorted_selected(&shared_internal), sorted(&all_ids));
    let shared_public = recall_with(original_store, PUBLIC_QUERY, &all_ids, 5, now).await;
    assert_eq!(sorted_selected(&shared_public), sorted(&ids));
    for id in [shared_a.as_str(), shared_b.as_str()] {
        assert_eq!(
            dropped_reason(&shared_public, id),
            Some(DropReason::OutsideScope)
        );
    }
}

#[tokio::test]
async fn mixed_internal_and_public_sources_block_and_mark_needs_review() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let internal = add(
        service,
        "Internal Weekly Report",
        "internal",
        "Internal weekly report prefers the blue cover.",
    );
    let public = add(
        service,
        "Public Weekly Report",
        "public",
        "Public weekly report uses the white cover.",
    );
    apply_scope(service, &internal, Some(audience_scope("internal")));
    apply_scope(service, &public, Some(audience_scope("public")));
    let mixed = add_derived(
        service,
        "Mixed Checklist",
        "mixed",
        "Mixed checklist: confirm the blue cover and white cover.",
        &[internal.as_str(), public.as_str()],
    );

    let mixed_entry = store.read_entry(&mixed).unwrap();
    assert!(mixed_entry.requires_reverification);
    assert_eq!(
        store.entry_status_at(&mixed_entry, now, None),
        MemoryStatus::NeedsReview
    );
    assert!(
        store
            .read_entry(&internal)
            .unwrap()
            .body
            .contains("blue cover")
    );
    assert!(
        store
            .read_entry(&public)
            .unwrap()
            .body
            .contains("white cover")
    );

    let all = [mixed.as_str(), internal.as_str(), public.as_str()];
    let internal_report = recall_with(store, INTERNAL_QUERY, &all, 5, now).await;
    assert_eq!(selected_ids(&internal_report), vec![internal.as_str()]);
    assert_eq!(
        dropped_reason(&internal_report, &mixed),
        Some(DropReason::OutsideScope)
    );
    assert_eq!(
        dropped_reason(&internal_report, &public),
        Some(DropReason::OutsideScope)
    );
    assert!(
        !internal_report
            .message
            .as_ref()
            .unwrap()
            .content
            .contains("Mixed checklist")
    );

    let public_report = recall_with(store, PUBLIC_QUERY, &all, 5, now).await;
    assert_eq!(selected_ids(&public_report), vec![public.as_str()]);
    assert_eq!(
        dropped_reason(&public_report, &mixed),
        Some(DropReason::OutsideScope)
    );
    assert_eq!(
        dropped_reason(&public_report, &internal),
        Some(DropReason::OutsideScope)
    );

    let unlabelled_report = recall_with(store, UNLABELLED_QUERY, &all, 5, now).await;
    assert!(unlabelled_report.selected.is_empty());
    for id in all {
        assert_eq!(
            dropped_reason(&unlabelled_report, id),
            Some(DropReason::OutsideScope)
        );
    }

    // 先建混合清单、后分别给来源设互斥范围，也会被标为待复核并拦截。
    let late = self::fixture(20);
    let late_service = &late.service;
    let late_store = late_service.store();
    let late_internal = add(
        late_service,
        "Late Internal",
        "internal",
        "Late internal blue cover.",
    );
    let late_public = add(
        late_service,
        "Late Public",
        "public",
        "Late public white cover.",
    );
    let late_mixed = add_derived(
        late_service,
        "Late Mixed",
        "mixed",
        "Late mixed checklist.",
        &[late_internal.as_str(), late_public.as_str()],
    );
    apply_scope(
        late_service,
        &late_internal,
        Some(audience_scope("internal")),
    );
    assert!(
        !late_store
            .read_entry(&late_mixed)
            .unwrap()
            .requires_reverification
    );
    apply_scope(late_service, &late_public, Some(audience_scope("public")));
    let late_entry = late_store.read_entry(&late_mixed).unwrap();
    assert!(late_entry.requires_reverification);
    assert_eq!(
        late_store.entry_status_at(&late_entry, now, None),
        MemoryStatus::NeedsReview
    );
    for (query, allowed, expected_body, forbidden_body) in [
        (
            INTERNAL_QUERY,
            &late_internal,
            "Late internal blue cover.",
            "Late public white cover.",
        ),
        (
            PUBLIC_QUERY,
            &late_public,
            "Late public white cover.",
            "Late internal blue cover.",
        ),
    ] {
        let report = recall_with(
            late_store,
            query,
            &[
                late_mixed.as_str(),
                late_internal.as_str(),
                late_public.as_str(),
            ],
            5,
            now,
        )
        .await;
        assert_eq!(selected_ids(&report), vec![allowed.as_str()]);
        assert_eq!(
            dropped_reason(&report, &late_mixed),
            Some(DropReason::OutsideScope)
        );
        let message = report.message.unwrap();
        assert!(message.content.contains(expected_body));
        assert!(!message.content.contains(forbidden_body));
        assert!(!message.content.contains("Late mixed checklist."));
    }
}

#[tokio::test]
async fn source_scope_changes_before_and_after_checklist_creation() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let pref = add(
        service,
        "Changing Preference",
        "pref",
        "Use the blue cover for internal weekly reports.",
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    let checklist = add_derived(
        service,
        "Changing Checklist",
        "checklist",
        "Checklist: confirm the blue cover.",
        &[pref.as_str()],
    );
    let ids = [pref.as_str(), checklist.as_str()];

    let internal = recall_with(store, INTERNAL_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&internal), sorted(&ids));
    let public = recall_with(store, PUBLIC_QUERY, &ids, 5, now).await;
    assert!(public.selected.is_empty());

    apply_scope(service, &pref, Some(audience_scope("public")));
    let internal_after = recall_with(store, INTERNAL_QUERY, &ids, 5, now).await;
    assert!(internal_after.selected.is_empty());
    for id in ids {
        assert_eq!(
            dropped_reason(&internal_after, id),
            Some(DropReason::OutsideScope)
        );
    }
    let public_after = recall_with(store, PUBLIC_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&public_after), sorted(&ids));

    apply_scope(service, &pref, Some(audience_scope("internal")));
    let internal_again = recall_with(store, INTERNAL_QUERY, &ids, 5, now).await;
    assert_eq!(sorted_selected(&internal_again), sorted(&ids));
    let public_again = recall_with(store, PUBLIC_QUERY, &ids, 5, now).await;
    assert!(public_again.selected.is_empty());
}

#[tokio::test]
async fn one_round_with_internal_and_public_deliverables_applies_per_segment() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let internal_pref = add(
        service,
        "Internal Weekly Preference",
        "internal pref",
        "Internal weekly report uses the blue cover.",
    );
    apply_scope(service, &internal_pref, Some(audience_scope("internal")));
    let internal_checklist = add_derived(
        service,
        "Internal Weekly Checklist",
        "internal checklist",
        "Internal checklist: blue cover.",
        &[internal_pref.as_str()],
    );
    let public_pref = add(
        service,
        "Public Weekly Preference",
        "public pref",
        "Public weekly report uses the white cover.",
    );
    apply_scope(service, &public_pref, Some(audience_scope("public")));
    let public_checklist = add_derived(
        service,
        "Public Weekly Checklist",
        "public checklist",
        "Public checklist: white cover.",
        &[public_pref.as_str()],
    );
    let mixed = add_derived(
        service,
        "Mixed Weekly Checklist",
        "mixed checklist",
        "Mixed checklist body.",
        &[internal_pref.as_str(), public_pref.as_str()],
    );
    let all = [
        internal_pref.as_str(),
        internal_checklist.as_str(),
        public_pref.as_str(),
        public_checklist.as_str(),
    ];

    let query = "@deliverable audience=internal\n内部周报：本周进展。\n@deliverable audience=public\n对外周报：本周进展。";
    let report = recall_with(store, query, &all, 5, now).await;
    assert_eq!(sorted_selected(&report), sorted(&all));
    assert_eq!(
        selected_applicability(&report, &internal_pref),
        Some(&PreferenceUse::Segments(vec![1]))
    );
    assert_eq!(
        selected_applicability(&report, &internal_checklist),
        Some(&PreferenceUse::Segments(vec![1]))
    );
    assert_eq!(
        selected_applicability(&report, &public_pref),
        Some(&PreferenceUse::Segments(vec![2]))
    );
    assert_eq!(
        selected_applicability(&report, &public_checklist),
        Some(&PreferenceUse::Segments(vec![2]))
    );
    assert_eq!(
        dropped_reason(&report, &mixed),
        Some(DropReason::OutsideScope)
    );
    let content = &report.message.as_ref().unwrap().content;
    assert!(content.contains("numbered [1]"));
    assert!(content.contains("numbered [2]"));
    assert!(!content.contains("Mixed checklist body."));

    let reversed = "@deliverable audience=public\n对外周报：本周进展。\n@deliverable audience=internal\n内部周报：本周进展。";
    let report = recall_with(store, reversed, &all, 5, now).await;
    assert_eq!(sorted_selected(&report), sorted(&all));
    assert_eq!(
        selected_applicability(&report, &internal_pref),
        Some(&PreferenceUse::Segments(vec![2]))
    );
    assert_eq!(
        selected_applicability(&report, &internal_checklist),
        Some(&PreferenceUse::Segments(vec![2]))
    );
    assert_eq!(
        selected_applicability(&report, &public_pref),
        Some(&PreferenceUse::Segments(vec![1]))
    );
    assert_eq!(
        selected_applicability(&report, &public_checklist),
        Some(&PreferenceUse::Segments(vec![1]))
    );
    assert_eq!(
        dropped_reason(&report, &mixed),
        Some(DropReason::OutsideScope)
    );
}

#[tokio::test]
async fn similar_text_without_derived_from_is_not_bound_to_scoped_source() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let pref = add(
        service,
        "Blue Cover Preference",
        "blue cover preference",
        "Blue cover is only for the internal weekly report.",
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    let legacy = add(
        service,
        "Blue Cover Legacy Note",
        "legacy note",
        "Blue cover is only for the internal weekly report. Checklist: confirm blue cover.",
    );
    let legacy_external = add_derived(
        service,
        "Blue Cover External Note",
        "external note",
        "Blue cover checklist from an old session label.",
        &["session-legacy-label"],
    );
    let all = [pref.as_str(), legacy.as_str(), legacy_external.as_str()];
    let legacy_ids = [legacy.as_str(), legacy_external.as_str()];

    let public = recall_with(store, PUBLIC_QUERY, &all, 5, now).await;
    assert_eq!(sorted_selected(&public), sorted(&legacy_ids));
    assert!(
        selected_body(&public, &legacy)
            .unwrap()
            .contains("Checklist: confirm blue cover")
    );
    assert_eq!(
        dropped_reason(&public, &pref),
        Some(DropReason::OutsideScope)
    );

    let unlabelled = recall_with(store, UNLABELLED_QUERY, &all, 5, now).await;
    assert_eq!(sorted_selected(&unlabelled), sorted(&legacy_ids));
    assert_eq!(
        dropped_reason(&unlabelled, &pref),
        Some(DropReason::OutsideScope)
    );

    let internal = recall_with(store, INTERNAL_QUERY, &all, 5, now).await;
    assert_eq!(sorted_selected(&internal), sorted(&all));
}

#[tokio::test]
async fn withheld_or_forgotten_source_blocks_derived_entries() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let pref = add(
        service,
        "Hold Preference",
        "pref",
        "Use the blue cover for internal weekly reports.",
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    let checklist = add_derived(
        service,
        "Hold Checklist",
        "checklist",
        "Checklist: confirm the blue cover.",
        &[pref.as_str()],
    );
    let outline = add_derived(
        service,
        "Hold Outline",
        "outline",
        "Outline with checklist.",
        &[checklist.as_str()],
    );
    let all = [pref.as_str(), checklist.as_str(), outline.as_str()];

    let internal = recall_with(store, INTERNAL_QUERY, &all, 5, now).await;
    assert_eq!(sorted_selected(&internal), sorted(&all));

    let revision = store.read_entry(&pref).unwrap().revision;
    service
        .set_recall_hold(&pref, revision, Some(0), now)
        .unwrap();
    let held = recall_with(store, INTERNAL_QUERY, &all, 5, now).await;
    assert!(held.selected.is_empty());
    assert_eq!(
        dropped_reason(&held, &checklist),
        Some(DropReason::OutsideScope)
    );
    assert_eq!(
        dropped_reason(&held, &outline),
        Some(DropReason::OutsideScope)
    );

    let revision = store.read_entry(&pref).unwrap().revision;
    service.set_recall_hold(&pref, revision, None, now).unwrap();
    let released = recall_with(store, INTERNAL_QUERY, &all, 5, now).await;
    assert_eq!(sorted_selected(&released), sorted(&all));

    // 来源被 forget 删除留下墓碑，之后引用该 id 的派生条目保守不附加。
    let ghost = add(service, "Ghost Source", "ghost", "Ghost source body.");
    service
        .forget(&ghost, "test removal", now, WriteSource::User)
        .unwrap();
    let ghost_checklist = add_derived(
        service,
        "Ghost Checklist",
        "ghost checklist",
        "Ghost checklist body.",
        &[ghost.as_str()],
    );
    let ghost_report =
        recall_with(store, UNLABELLED_QUERY, &[ghost_checklist.as_str()], 5, now).await;
    assert!(ghost_report.selected.is_empty());
    assert_eq!(
        dropped_reason(&ghost_report, &ghost_checklist),
        Some(DropReason::OutsideScope)
    );
}

#[tokio::test]
async fn restricted_derived_outline_does_not_take_the_only_slot_from_independent_outline() {
    let fixture = fixture(20);
    let service = &fixture.service;
    let store = service.store();
    let now = now_millis();
    let pref = add(
        service,
        "Budget Preference",
        "pref",
        "Use the blue cover for internal weekly reports.",
    );
    apply_scope(service, &pref, Some(audience_scope("internal")));
    let derived_outline = add_derived(
        service,
        "Weekly Outline Internal",
        "derived outline",
        "Derived outline body with checklist.",
        &[pref.as_str()],
    );
    let independent_outline = add(
        service,
        "Weekly Outline Independent",
        "independent outline",
        "Independent outline body.",
    );
    let ids = [derived_outline.as_str(), independent_outline.as_str()];

    let public = recall_with(store, PUBLIC_QUERY, &ids, 1, now).await;
    assert_eq!(selected_ids(&public), vec![independent_outline.as_str()]);
    assert!(
        selected_body(&public, &independent_outline)
            .is_some_and(|body| body.contains("Independent outline body"))
    );
    assert_eq!(
        dropped_reason(&public, &derived_outline),
        Some(DropReason::OutsideScope)
    );

    let unlabelled = recall_with(store, UNLABELLED_QUERY, &ids, 1, now).await;
    assert_eq!(
        selected_ids(&unlabelled),
        vec![independent_outline.as_str()]
    );
    assert_eq!(
        dropped_reason(&unlabelled, &derived_outline),
        Some(DropReason::OutsideScope)
    );

    let internal = recall_with(store, INTERNAL_QUERY, &ids, 1, now).await;
    assert_eq!(selected_ids(&internal), vec![derived_outline.as_str()]);
}

#[tokio::test]
async fn derived_entry_resolves_same_source_id_in_its_own_store_across_recall() {
    let dir = tempfile::tempdir().unwrap();
    let project_store = MemoryStore::open(
        ScopePaths::at_root(MemoryScope::Project, dir.path().join("project-memory")),
        MemoryConfig::default(),
    )
    .unwrap();
    let user_store = MemoryStore::open(
        ScopePaths::at_root(MemoryScope::User, dir.path().join("user-memory")),
        MemoryConfig::default(),
    )
    .unwrap();
    let project = MemoryService::trusted(project_store);
    let user = MemoryService::trusted(user_store);
    let project_source = add(
        &project,
        "Shared Preference",
        "pref",
        "Project copy: use the green cover.",
    );
    let user_source = add(
        &user,
        "Shared Preference",
        "pref",
        "User copy: use the blue cover.",
    );
    assert_eq!(project_source, "shared-preference");
    assert_eq!(user_source, project_source);
    apply_scope(&user, &user_source, Some(audience_scope("internal")));
    let checklist = add_derived(
        &user,
        "Weekly Checklist",
        "checklist",
        "Checklist: confirm the blue cover is set.",
        &[user_source.as_str()],
    );
    let project_manifest = project.store().scan_manifest().unwrap();
    let user_manifest = user.store().scan_manifest().unwrap();
    let mut entries = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for entry in project_manifest.entries {
        ids.insert(entry.id.clone());
        names.insert(entry.name.clone());
        entries.push(entry);
    }
    for entry in user_manifest.entries {
        if ids.contains(&entry.id) || names.contains(&entry.name) {
            continue;
        }
        ids.insert(entry.id.clone());
        names.insert(entry.name.clone());
        entries.push(entry);
    }
    let manifest = Manifest {
        entries,
        scanned_files: 0,
        read_files: 0,
        truncated: false,
        errors: Vec::new(),
    };
    let selector = PrioritySelector {
        priority: vec![checklist.clone(), project_source.clone()],
    };
    let public = RecallSession::new()
        .recall_from_manifest(
            manifest.clone(),
            PUBLIC_QUERY,
            Some(&selector),
            &recall_config(),
        )
        .await
        .unwrap();
    assert_eq!(selected_ids(&public), vec![project_source.as_str()]);
    assert_eq!(
        dropped_reason(&public, &checklist),
        Some(DropReason::OutsideScope)
    );
    assert!(
        selected_body(&public, &project_source).is_some_and(|body| body.contains("Project copy"))
    );

    let internal = RecallSession::new()
        .recall_from_manifest(manifest, INTERNAL_QUERY, Some(&selector), &recall_config())
        .await
        .unwrap();
    assert_eq!(
        sorted_selected(&internal),
        sorted(&[project_source.as_str(), checklist.as_str()])
    );
    assert_eq!(
        selected_applicability(&internal, &checklist),
        Some(&PreferenceUse::Entire)
    );
    assert!(
        selected_body(&internal, &project_source).is_some_and(|body| body.contains("Project copy"))
    );
    assert!(selected_body(&internal, &checklist).is_some_and(|body| body.contains("blue cover")));
}

#[tokio::test]
async fn expired_header_frees_a_bounded_candidate_slot_at_the_exclusive_end() {
    let fixture = fixture(200);
    let service = &fixture.service;
    let store = service.store();
    let end = now_millis() + 10_000;
    let long = add(
        service,
        "Zircon Workbook",
        "zircon editable workbook",
        "Keep the editable workbook.",
    );
    service
        .remember_with(
            MemoryEntryDraft::new(
                "Temporary PDF",
                "zircon editable workbook",
                MemoryType::User,
                "Use a PDF.",
            ),
            RememberOptions {
                metadata: MemoryWriteMetadata {
                    valid_until_ms: Some(end),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
    let template = store.read_entry(&long).unwrap();
    for index in 0..199 {
        let mut row = template.clone();
        row.id = format!("meeting-{index:03}");
        row.name = format!("Meeting {index:03}");
        row.description = "unrelated meeting".into();
        row.body = "Unrelated minutes.".into();
        fs::write(store.paths().entry_path(&row.id), row.to_file_bytes()).unwrap();
        set_mtime(store, &row.id, end + 1_000 + index as u64);
    }
    set_mtime(store, "temporary-pdf", end + 500);
    set_mtime(store, &long, end + 100);

    let before = store.scan_recall_at(at(end - 1)).unwrap();
    assert_eq!(before.manifest.read_files, 200);
    assert!(before.manifest.truncated);
    assert!(!before.manifest.entries.iter().any(|row| row.id == long));
    let at_end = store.scan_recall_at(at(end)).unwrap();
    assert_eq!(at_end.manifest.read_files, 201);
    assert!(!at_end.manifest.truncated);
    assert!(at_end.manifest.entries.iter().any(|row| row.id == long));
    let (report, after_ms) = baseline_recall(store, "zircon editable workbook", end).await;
    assert!(selected_ids(&report).contains(&long.as_str()));
    assert!(!selected_ids(&report).contains(&"temporary-pdf"));
    assert!(!report.message.unwrap().content.contains("Use a PDF."));
    let (historical, before_ms) = baseline_recall(store, "zircon editable workbook", end - 1).await;
    eprintln!("recall latency: before={before_ms:.2}ms at_end={after_ms:.2}ms");
    assert!(selected_ids(&historical).contains(&"temporary-pdf"));
}

#[tokio::test]
async fn recall_backfill_obeys_budget_and_rechecks_changed_candidates() {
    let fixture = fixture(2);
    let store = fixture.service.store();
    let now = now_millis();
    for index in 0..5 {
        let id = add(
            &fixture.service,
            &format!("Expired {index}"),
            "irrelevant",
            "old",
        );
        let mut entry = store.read_entry(&id).unwrap();
        entry.valid_until_ms = Some(now);
        fs::write(store.paths().entry_path(&id), entry.to_file_bytes()).unwrap();
        set_mtime(store, &id, now + 100 - index);
    }
    let scan = store.scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.manifest.read_files, 4);
    assert!(scan.manifest.truncated);
    assert_eq!(scan.inactive_paths.len(), 4);

    let fresh = self::fixture(2);
    let id = add(&fresh.service, "Zircon", "zircon", "before");
    let store = fresh.service.store();
    let scan = store.scan_recall_at(SystemTime::now()).unwrap();
    let mut changed = store.read_entry(&id).unwrap();
    changed.valid_until_ms = Some(now_millis());
    fs::write(store.paths().entry_path(&id), changed.to_file_bytes()).unwrap();
    set_mtime(store, &id, now + 10_000);
    let report = RecallSession::new()
        .recall_from_scan(scan, "zircon", None, &recall_config())
        .await
        .unwrap();
    assert!(report.selected.is_empty());
}

#[tokio::test]
async fn recall_scan_distinguishes_inactive_held_and_valid_headers() {
    let fixture = fixture(5);
    let store = fixture.service.store();
    let now = now_millis();
    for (index, kind) in ["expired", "future", "superseded", "held", "valid", "other"]
        .into_iter()
        .enumerate()
    {
        let id = add(&fixture.service, kind, kind, kind);
        let mut entry = store.read_entry(&id).unwrap();
        match kind {
            "expired" => entry.valid_until_ms = Some(now),
            "future" => entry.valid_from_ms = Some(now + 1),
            "superseded" => entry.superseded_by = Some("valid".into()),
            "held" => entry.withheld_until_ms = Some(0),
            _ => {}
        }
        fs::write(store.paths().entry_path(&id), entry.to_file_bytes()).unwrap();
        set_mtime(store, &id, now + 100 - index as u64);
    }
    let scan = store.scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.manifest.read_files, 6);
    assert!(!scan.manifest.truncated);
    assert_eq!(scan.inactive_paths.len(), 2);
    assert!(
        scan.manifest
            .entries
            .iter()
            .any(|entry| entry.id == "superseded")
    );
    assert!(!scan.manifest.entries.iter().any(|entry| entry.id == "held"));
    assert!(
        scan.manifest
            .entries
            .iter()
            .any(|entry| entry.id == "valid")
    );
    assert!(
        scan.manifest
            .entries
            .iter()
            .any(|entry| entry.id == "other")
    );

    for excluded in ["expired", "future", "superseded", "held"] {
        let (report, _) = baseline_recall(store, excluded, now).await;
        assert!(!selected_ids(&report).contains(&excluded));
    }
    let (report, _) = baseline_recall(store, "valid", now).await;
    assert!(selected_ids(&report).contains(&"valid"));

    let all_valid = self::fixture(2);
    for name in ["one", "two", "three"] {
        add(&all_valid.service, name, name, name);
    }
    let scan = all_valid.service.store().scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.manifest.read_files, 2);
    assert_eq!(scan.manifest.entries.len(), 2);
    assert!(scan.manifest.truncated);
}

#[tokio::test]
async fn expired_supplement_does_not_hide_a_validated_alias() {
    let fixture = fixture(2);
    let store = fixture.service.store();
    let now = now_millis();
    let kept_id = add(
        &fixture.service,
        "Annual Export",
        "workbook",
        "Keep the workbook.",
    );
    let archived_id = add(&fixture.service, "Zircon", "old name", "Keep the workbook.");
    let expired_id = add(&fixture.service, "Old Conflict", "old conflict", "obsolete");
    let filler = add(&fixture.service, "Filler", "unrelated", "unrelated");
    let mut archived = store.read_entry(&archived_id).unwrap();
    archived.superseded_by = Some(kept_id.clone());
    fs::write(
        store.paths().entry_path(&archived_id),
        archived.to_file_bytes(),
    )
    .unwrap();
    let mut kept = store.read_entry(&kept_id).unwrap();
    kept.aliases.push(kiana_memory::MemoryAlias {
        name: "Zircon".into(),
        source_id: archived_id.clone(),
        source_revision: archived.revision,
    });
    fs::write(store.paths().entry_path(&kept_id), kept.to_file_bytes()).unwrap();
    let mut expired = store.read_entry(&expired_id).unwrap();
    expired.name = "Zircon".into();
    expired.valid_until_ms = Some(now);
    fs::write(
        store.paths().entry_path(&expired_id),
        expired.to_file_bytes(),
    )
    .unwrap();
    for (id, offset) in [
        (&kept_id, 4),
        (&archived_id, 3),
        (&expired_id, 2),
        (&filler, 1),
    ] {
        set_mtime(store, id, now + offset);
    }
    let scan = store.scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.base_count, 2);
    assert_eq!(scan.manifest.read_files, 4);
    let (report, _) = baseline_recall(store, "zircon", now).await;
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, kept_id);
    assert_eq!(report.selected[0].matched_alias.as_deref(), Some("Zircon"));

    // If the conflicting entry changes after the scan, its old inactive header
    // cannot remove the conflict from alias validation.
    let scan = store.scan_recall_at(at(now)).unwrap();
    expired.valid_until_ms = None;
    fs::write(
        store.paths().entry_path(&expired_id),
        expired.to_file_bytes(),
    )
    .unwrap();
    set_mtime(store, &expired_id, now + 10_000);
    let changed = RecallSession::new()
        .recall_from_scan(scan, "zircon", None, &recall_config())
        .await
        .unwrap();
    assert!(changed.selected.iter().all(|row| row.id != kept_id));
}

#[tokio::test]
async fn malformed_validity_header_is_rechecked_instead_of_skipped() {
    let fixture = fixture(1);
    let store = fixture.service.store();
    let now = now_millis();
    let id = add(&fixture.service, "Zircon Invalid", "zircon invalid", "body");
    let path = store.paths().entry_path(&id);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replacen("\n---\n", "\nvalid_until_ms: broken\n---\n", 1),
    )
    .unwrap();
    let scan = store.scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.manifest.read_files, 1);
    assert!(scan.inactive_paths.is_empty());
    assert_eq!(scan.manifest.entries[0].id, id);
    let (report, _) = baseline_recall(store, "zircon invalid", now).await;
    assert!(report.selected.is_empty());
    assert!(
        report
            .dropped
            .iter()
            .any(|row| row.id == id && matches!(&row.reason, DropReason::Corrupt(_)))
    );
}

#[tokio::test]
async fn expired_record_changed_after_scan_is_reconsidered_on_next_recall() {
    let fixture = fixture(2);
    let store = fixture.service.store();
    let now = now_millis();
    let id = add(
        &fixture.service,
        "Zircon Reopened",
        "zircon reopened",
        "Now valid again.",
    );
    let mut entry = store.read_entry(&id).unwrap();
    entry.valid_until_ms = Some(now);
    fs::write(store.paths().entry_path(&id), entry.to_file_bytes()).unwrap();
    set_mtime(store, &id, now + 1);
    let scan = store.scan_recall_at(at(now)).unwrap();
    assert_eq!(scan.inactive_paths.len(), 1);
    entry.valid_until_ms = None;
    fs::write(store.paths().entry_path(&id), entry.to_file_bytes()).unwrap();
    set_mtime(store, &id, now + 10_000);
    let stale = RecallSession::new()
        .recall_from_scan(scan, "zircon reopened", None, &recall_config())
        .await
        .unwrap();
    assert!(stale.selected.is_empty());
    assert_eq!(dropped_reason(&stale, &id), Some(DropReason::MtimeChanged));
    let (fresh, _) = baseline_recall(store, "zircon reopened", now).await;
    assert_eq!(selected_ids(&fresh), vec![id.as_str()]);
}
