//! 停用记忆后的有界补读与截断报告。

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use filetime::FileTime;
use kiana_memory::{
    Manifest, MemoryConfig, MemoryEntryDraft, MemoryScope, MemorySelector, MemoryService,
    MemoryStore, MemoryType, RecallCandidate, RecallConfig, RecallReport, RecallSession,
    ScopePaths, WriteBatch, WriteSource, now_millis, slugify,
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
