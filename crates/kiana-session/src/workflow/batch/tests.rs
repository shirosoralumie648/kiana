use super::manifest::{BatchLimits, parse_csv_records};
use super::run::BatchStopReason;
use super::store::{BatchCitation, BatchItemStatus, BatchReceipt};
use super::worker::{BatchItem, BatchWorkOutput, BatchWorker, BatchWorkerError};
use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct MockState {
    calls: Vec<String>,
    active: usize,
    max_active: usize,
    fail_once: Vec<String>,
    failed_once: HashSet<String>,
    fail_always: Vec<String>,
    external_write: Vec<String>,
    pause_after: Option<usize>,
    control: Option<BatchControl>,
    cost_usd: f64,
    tokens: u64,
}

struct MockWorker {
    state: Rc<RefCell<MockState>>,
    slow_index: Option<usize>,
}

#[async_trait::async_trait(?Send)]
impl BatchWorker for MockWorker {
    async fn run(
        &self,
        item: &BatchItem,
        cancel: &CancellationToken,
    ) -> Result<BatchWorkOutput, BatchWorkerError> {
        if cancel.is_cancelled() {
            return Err(BatchWorkerError::new("execution cancelled"));
        }
        let (call_no, fail, external, control, pause_after, cost, tokens) = {
            let mut state = self.state.borrow_mut();
            state.calls.push(item.id.clone());
            state.active += 1;
            if state.active > state.max_active {
                state.max_active = state.active;
            }
            let call_no = state.calls.len();
            let fail_once =
                state.fail_once.contains(&item.id) && state.failed_once.insert(item.id.clone());
            let fail = fail_once || state.fail_always.contains(&item.id);
            let external = state.external_write.contains(&item.id);
            let control = state.control.clone();
            let pause_after = state.pause_after == Some(call_no);
            (
                call_no,
                fail,
                external,
                control,
                pause_after,
                state.cost_usd,
                state.tokens,
            )
        };
        let yields = if self.slow_index == Some(item.index) {
            20
        } else {
            2
        };
        for _ in 0..yields {
            tokio::task::yield_now().await;
        }
        if cancel.is_cancelled() {
            let mut state = self.state.borrow_mut();
            state.active -= 1;
            return Err(BatchWorkerError::new("execution cancelled"));
        }
        if let Some(control) = control
            && pause_after
        {
            control.pause();
        }
        let receipt = BatchReceipt {
            id: format!("mock-{}-{}", item.id, call_no),
            cost_usd: cost,
            tokens,
            external_write: external,
        };
        let mut state = self.state.borrow_mut();
        state.active -= 1;
        if external {
            return Err(BatchWorkerError {
                partial_accounting: None,
                no_dispatch: None,
                message: format!("external write failed for {}", item.id),
                receipt: Some(receipt),
                external_write: true,
                delivery_uncertain: false,
                citations: Vec::new(),
            });
        }
        if fail {
            return Err(BatchWorkerError {
                partial_accounting: None,
                no_dispatch: None,
                message: format!("mock failure for {}", item.id),
                receipt: Some(receipt),
                external_write: false,
                delivery_uncertain: false,
                citations: Vec::new(),
            });
        }
        Ok(BatchWorkOutput {
            result: json!(format!("result for {} from {}", item.id, item.source)),
            citations: vec![BatchCitation {
                source: item.source.clone(),
                location: format!("line {}", item.index),
                quote: Some(format!("quote {}", item.id)),
            }],
            receipt,
            observed_source_version: Some(item.source_version.clone()),
        })
    }
}

fn write_file(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, content).unwrap();
    path
}

fn manifest_rows(dir: &Path, name: &str, rows: &[(String, String, String)]) -> PathBuf {
    let mut text = String::from("id,source,task\n");
    for (id, source, task) in rows {
        text.push_str(&format!("{id},{source},{task}\n"));
    }
    write_file(dir, name, &text)
}

fn row(id: &str, source: &str, task: &str) -> (String, String, String) {
    (id.to_string(), source.to_string(), task.to_string())
}

fn mock_worker(state: &Rc<RefCell<MockState>>, slow_index: Option<usize>) -> Rc<dyn BatchWorker> {
    Rc::new(MockWorker {
        state: state.clone(),
        slow_index,
    })
}

#[tokio::test(flavor = "current_thread")]
async fn hundred_items_rerun_only_failed_and_export_input_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 1..=100 {
        let id = format!("doc-{i:03}");
        let source = format!("docs/{id}.txt");
        write_file(dir.path(), &source, &format!("content {id}"));
        rows.push(row(&id, &source, &format!("summarize {id}")));
    }
    let manifest = manifest_rows(dir.path(), "manifest.csv", &rows);
    let store = BatchStore::new(dir.path().join("store"));
    let limits = BatchLimits {
        concurrency: 4,
        ..BatchLimits::default()
    };
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    assert_eq!(spec.rows.len(), 100);
    let state = Rc::new(RefCell::new(MockState::default()));
    {
        let mut state = state.borrow_mut();
        state.fail_once.push("doc-051".into());
        state.cost_usd = 0.001;
        state.tokens = 10;
    }
    let control = BatchControl::new();
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, Some(1)),
        control,
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 100);
    assert_eq!(report.saved, 99);
    assert_eq!(report.failed, 1);
    assert_eq!(report.pending, 0);
    assert_eq!(report.stop, None);
    assert!(state.borrow().max_active <= 4);
    assert_eq!(state.borrow().calls.len(), 100);

    let spec2 = store.load_spec(&spec.batch_id).unwrap();
    let run2 = BatchRun::new(
        store.clone(),
        spec2.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report2 = run2.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(report2.dispatched, 1);
    assert_eq!(report2.saved, 100);
    assert_eq!(report2.failed, 0);
    assert_eq!(report2.pending, 0);
    let calls = state.borrow().calls.clone();
    assert_eq!(calls.len(), 101);
    for id in &calls {
        let expected = if id == "doc-051" { 2 } else { 1 };
        assert_eq!(
            calls.iter().filter(|candidate| *candidate == id).count(),
            expected
        );
    }
    let items = store.load_items(&spec2).unwrap();
    assert_eq!(items.len(), 100);
    assert!(
        items
            .iter()
            .all(|record| record.status == BatchItemStatus::Saved)
    );
    assert_eq!(items[50].attempts, 2);
    for (position, record) in items.iter().enumerate() {
        assert_eq!(record.attempts, if position == 50 { 2 } else { 1 });
    }
    let csv = store.export_csv(&spec.batch_id).unwrap();
    let parsed = parse_csv_records(&csv).unwrap();
    assert_eq!(parsed.len(), 101);
    assert_eq!(parsed[0][0], "index");
    assert_eq!(parsed[0][1], "id");
    for (i, line) in parsed.iter().enumerate().skip(1) {
        let expected_id = format!("doc-{i:03}");
        assert_eq!(line[0], i.to_string());
        assert_eq!(line[1], expected_id);
        assert_eq!(line[2], format!("docs/{expected_id}.txt"));
        assert_eq!(
            line[11],
            format!("result for {expected_id} from docs/{expected_id}.txt")
        );
        assert_eq!(line[12], format!("docs/{expected_id}.txt:line {i}"));
    }
}

#[test]
fn rejects_duplicate_ids_and_empty_manifests() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    let store = BatchStore::new(dir.path().join("store"));
    let duplicate = manifest_rows(
        dir.path(),
        "duplicate.csv",
        &[row("x", "a.txt", "first"), row("x", "a.txt", "second")],
    );
    let error = import_manifest(&store, &duplicate, BatchLimits::default()).unwrap_err();
    assert!(error.to_string().contains("duplicate"));
    let empty = write_file(dir.path(), "empty.csv", "id,source,task\n");
    let error = import_manifest(&store, &empty, BatchLimits::default()).unwrap_err();
    assert!(error.to_string().contains("empty"));
    let empty_json = write_file(dir.path(), "empty.json", "[]");
    let error = import_manifest(&store, &empty_json, BatchLimits::default()).unwrap_err();
    assert!(error.to_string().contains("empty"));
}

#[tokio::test(flavor = "current_thread")]
async fn duplicate_names_and_same_content_stay_separate() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a/doc.txt", "same content");
    write_file(dir.path(), "b/doc.txt", "same content");
    write_file(dir.path(), "x.txt", "shared content");
    write_file(dir.path(), "y.txt", "shared content");
    let rows = vec![
        row("r1", "a/doc.txt", "task same"),
        row("r2", "b/doc.txt", "task same"),
        row("r3", "x.txt", "task same"),
        row("r4", "y.txt", "task same"),
    ];
    let manifest = manifest_rows(dir.path(), "m.csv", &rows);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    assert_eq!(spec.rows.len(), 4);
    assert_ne!(spec.rows[0].source_path, spec.rows[1].source_path);
    assert_eq!(spec.rows[0].source_version, spec.rows[1].source_version);
    assert_eq!(spec.rows[0].input_version, spec.rows[1].input_version);
    assert_eq!(spec.rows[2].source_version, spec.rows[3].source_version);
    assert_eq!(spec.rows[2].input_version, spec.rows[3].input_version);
    assert_ne!(spec.rows[2].source, spec.rows[3].source);
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.saved, 4);
    let items = store.load_items(&spec).unwrap();
    for (manifest_row, record) in spec.rows.iter().zip(items.iter()) {
        assert_eq!(record.id, manifest_row.id);
        assert_eq!(record.source, manifest_row.source);
        assert_eq!(
            record.result,
            Some(json!(format!(
                "result for {} from {}",
                manifest_row.id, manifest_row.source
            )))
        );
        assert_eq!(record.citations.len(), 1);
        assert_eq!(record.citations[0].source, manifest_row.source);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn missing_file_is_previewed_and_not_dispatched() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "ok.txt", "ok");
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[
            row("ok", "ok.txt", "read"),
            row("gone", "missing.txt", "read"),
        ],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    assert!(!spec.rows[0].missing);
    assert!(spec.rows[1].missing);
    assert_eq!(spec.rows[1].source_version, "missing");
    let preview = format_preview(&spec);
    assert!(preview.contains("缺文件"));
    assert!(preview.contains("gone"));
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 1);
    assert_eq!(report.saved, 1);
    assert_eq!(report.failed, 1);
    assert_eq!(state.borrow().calls, vec!["ok".to_string()]);
    let items = store.load_items(&spec).unwrap();
    assert_eq!(items[1].status, BatchItemStatus::Failed);
    assert_eq!(items[1].attempts, 0);
    assert!(items[1].error.as_deref().unwrap_or("").contains("missing"));
    let csv = store.export_csv(&spec.batch_id).unwrap();
    assert_eq!(parse_csv_records(&csv).unwrap().len(), 3);
}

#[tokio::test(flavor = "current_thread")]
async fn recheck_marks_changed_inputs_for_review_and_keeps_old_citations() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "version one");
    write_file(dir.path(), "b.txt", "b content");
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[row("a", "a.txt", "task a"), row("b", "b.txt", "task b")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().saved, 2);
    let old_items = store.load_items(&spec).unwrap();
    let old_a_version = old_items[0].input_version.clone();
    write_file(dir.path(), "a.txt", "version two");
    let manifest2 = manifest_rows(
        dir.path(),
        "m2.csv",
        &[
            row("a", "a.txt", "task a"),
            row("b", "b.txt", "task b changed"),
        ],
    );
    let recheck = store.recheck(&spec, &manifest2).unwrap();
    assert_eq!(recheck.review.len(), 2);
    assert!(recheck.review.contains(&"a".to_string()));
    assert!(recheck.review.contains(&"b".to_string()));
    let review_text = format_recheck(&recheck);
    assert!(review_text.contains("需复核"));
    assert!(review_text.contains('a'));
    assert!(review_text.contains('b'));
    assert!(recheck.added.is_empty());
    assert_eq!(recheck.unchanged, 0);
    let spec2 = store.load_spec(&spec.batch_id).unwrap();
    let items2 = store.load_items(&spec2).unwrap();
    assert!(items2[0].needs_review);
    assert!(items2[1].needs_review);
    assert_eq!(
        items2[0].result_input_version.as_deref(),
        Some(old_a_version.as_str())
    );
    assert_eq!(items2[0].input_version, spec2.rows[0].input_version);
    assert_ne!(items2[0].input_version, old_a_version);
    assert_eq!(items2[0].result, old_items[0].result);
    assert_eq!(items2[0].citations, old_items[0].citations);
    let csv = store.export_csv(&spec.batch_id).unwrap();
    let parsed = parse_csv_records(&csv).unwrap();
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[1][9], "true");
    assert_eq!(parsed[1][10], old_a_version);
    assert_eq!(parsed[1][3], spec2.rows[0].input_version);
    assert_eq!(parsed[1][11], "result for a from a.txt");
    assert_eq!(parsed[1][12], "a.txt:line 1");

    write_file(dir.path(), "c.txt", "c content");
    let manifest3 = manifest_rows(
        dir.path(),
        "m3.csv",
        &[row("a", "a.txt", "task a"), row("c", "c.txt", "task c")],
    );
    let recheck3 = store.recheck(&spec2, &manifest3).unwrap();
    assert_eq!(recheck3.added, vec!["c".to_string()]);
    assert_eq!(recheck3.removed, vec!["b".to_string()]);
    assert_eq!(recheck3.unchanged, 0);
    assert_eq!(recheck3.review, vec!["a"]);
    let spec3 = store.load_spec(&spec.batch_id).unwrap();
    let csv3 = store.export_csv(&spec.batch_id).unwrap();
    let parsed3 = parse_csv_records(&csv3).unwrap();
    assert_eq!(parsed3.len(), 4);
    assert_eq!(parsed3[2][1], "b");
    assert_eq!(parsed3[2][18], "true");
    assert_eq!(parsed3[3][1], "c");
    assert_eq!(spec3.rows[2].index, 3);
    let stable = store.recheck(&spec3, &manifest3).unwrap();
    assert_eq!(stable.review, vec!["a"]);
    assert!(stable.added.is_empty());
    assert!(stable.removed.is_empty());
    assert_eq!(stable.unchanged, 1);
    assert!(format_recheck(&stable).contains("需复核"));
}

#[tokio::test(flavor = "current_thread")]
async fn pause_stops_dispatching_new_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 1..=5 {
        let id = format!("p{i}");
        write_file(dir.path(), &format!("{id}.txt"), "x");
        rows.push(row(&id, &format!("{id}.txt"), "read"));
    }
    let manifest = manifest_rows(dir.path(), "m.csv", &rows);
    let store = BatchStore::new(dir.path().join("store"));
    let limits = BatchLimits {
        concurrency: 1,
        ..BatchLimits::default()
    };
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let control = BatchControl::new();
    {
        let mut state = state.borrow_mut();
        state.pause_after = Some(1);
        state.control = Some(control.clone());
    }
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        control,
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 1);
    assert_eq!(report.saved, 1);
    assert_eq!(report.pending, 4);
    assert_eq!(report.stop, Some(BatchStopReason::Paused));
    assert_eq!(state.borrow().calls.len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn budget_exhaustion_stops_new_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 1..=5 {
        let id = format!("b{i}");
        write_file(dir.path(), &format!("{id}.txt"), "x");
        rows.push(row(&id, &format!("{id}.txt"), "read"));
    }
    let manifest = manifest_rows(dir.path(), "m.csv", &rows);
    let store = BatchStore::new(dir.path().join("store"));
    let limits = BatchLimits {
        concurrency: 1,
        max_cost_usd: Some(0.02),
        max_tokens: None,
    };
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    {
        let mut state = state.borrow_mut();
        state.cost_usd = 0.01;
        state.tokens = 1;
    }
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 2);
    assert_eq!(report.saved, 2);
    assert_eq!(report.pending, 3);
    assert_eq!(report.stop, Some(BatchStopReason::BudgetExhausted));
    assert_eq!(state.borrow().calls.len(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn token_budget_exhaustion_stops_new_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 1..=3 {
        let id = format!("t{i}");
        write_file(dir.path(), &format!("{id}.txt"), "x");
        rows.push(row(&id, &format!("{id}.txt"), "read"));
    }
    let manifest = manifest_rows(dir.path(), "m.csv", &rows);
    let store = BatchStore::new(dir.path().join("store"));
    let limits = BatchLimits {
        concurrency: 1,
        max_cost_usd: None,
        max_tokens: Some(5),
    };
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    state.borrow_mut().tokens = 3;
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 2);
    assert_eq!(report.saved, 2);
    assert_eq!(report.pending, 1);
    assert_eq!(report.stop, Some(BatchStopReason::BudgetExhausted));
}

#[tokio::test(flavor = "current_thread")]
async fn durable_pause_flag_blocks_dispatch_until_resumed() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[row("a", "a.txt", "read"), row("b", "b.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    store.set_paused(&spec.batch_id, true).unwrap();
    assert!(store.is_paused(&spec.batch_id).unwrap());
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.dispatched, 0);
    assert_eq!(report.pending, 2);
    assert_eq!(report.stop, Some(BatchStopReason::Paused));
    assert!(state.borrow().calls.is_empty());
    store.set_paused(&spec.batch_id, false).unwrap();
    let run2 = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report2 = run2.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report2.dispatched, 2);
    assert_eq!(report2.saved, 2);
    assert_eq!(report2.stop, None);
}

#[tokio::test(flavor = "current_thread")]
async fn failed_external_write_receipt_is_reconciled_not_replayed() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    let manifest = manifest_rows(dir.path(), "m.csv", &[row("a", "a.txt", "read")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut items = store.load_items(&spec).unwrap();
    items[0].status = BatchItemStatus::Failed;
    items[0].attempts = 1;
    items[0].receipt = Some(BatchReceipt {
        id: "r-a".into(),
        cost_usd: 0.01,
        tokens: 2,
        external_write: true,
    });
    store.save_item(&spec.batch_id, &items[0]).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(report.dispatched, 0);
    assert_eq!(report.recovered_reconciliation, 1);
    assert!(state.borrow().calls.is_empty());
    let after = store.load_items(&spec).unwrap();
    assert_eq!(after[0].status, BatchItemStatus::NeedsReconciliation);
}

#[tokio::test(flavor = "current_thread")]
async fn received_but_unconfirmed_checks_receipt_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[row("a", "a.txt", "read"), row("b", "b.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut items = store.load_items(&spec).unwrap();
    items[0].status = BatchItemStatus::Received;
    items[0].attempts = 1;
    items[0].result = Some(json!("ok a"));
    items[0].receipt = Some(BatchReceipt {
        id: "r-a".into(),
        cost_usd: 0.01,
        tokens: 5,
        external_write: false,
    });
    items[0].attempt_cost_usd = 0.01;
    items[0].attempt_tokens = 5;
    items[0].cost_usd = 0.01;
    items[0].tokens = 5;
    store.save_item(&spec.batch_id, &items[0]).unwrap();
    items[1].status = BatchItemStatus::Received;
    items[1].attempts = 1;
    items[1].result = Some(json!("ok b"));
    items[1].receipt = Some(BatchReceipt {
        id: "r-b".into(),
        cost_usd: 0.01,
        tokens: 5,
        external_write: false,
    });
    items[1].attempt_cost_usd = 0.5;
    items[1].attempt_tokens = 5;
    items[1].cost_usd = 0.5;
    items[1].tokens = 5;
    store.save_item(&spec.batch_id, &items[1]).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(report.dispatched, 0);
    assert_eq!(report.recovered_saved, 1);
    assert_eq!(report.recovered_reconciliation, 1);
    assert_eq!(state.borrow().calls.len(), 0);
    let after = store.load_items(&spec).unwrap();
    assert_eq!(after[0].status, BatchItemStatus::Saved);
    assert_eq!(after[1].status, BatchItemStatus::NeedsReconciliation);
    let run2 = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report2 = run2.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(report2.dispatched, 0);
    assert_eq!(state.borrow().calls.len(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_dispatch_and_external_write_are_not_replayed() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    write_file(dir.path(), "c.txt", "c");
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[
            row("a", "a.txt", "read"),
            row("b", "b.txt", "read"),
            row("c", "c.txt", "read"),
        ],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut items = store.load_items(&spec).unwrap();
    items[0].status = BatchItemStatus::Running;
    items[0].attempts = 1;
    store.save_item(&spec.batch_id, &items[0]).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let blocked = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(blocked.recovered_reconciliation, 1);
    assert_eq!(blocked.stop, Some(BatchStopReason::AccountingUncertain));
    assert_eq!(blocked.dispatched, 0);
    assert_eq!(blocked.pending, 2);
    assert!(state.borrow().calls.is_empty());
    assert_eq!(
        store.load_items(&spec).unwrap()[0].status,
        BatchItemStatus::NeedsReconciliation
    );
    let blocked_again = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(
        blocked_again.stop,
        Some(BatchStopReason::AccountingUncertain)
    );
    assert_eq!(blocked_again.dispatched, 0);
    let failed_only = run.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(failed_only.dispatched, 0);
    assert!(state.borrow().calls.is_empty());

    // A separate clean batch exercises external-write handling without inventing
    // a receipt or clearing the unsettled accounting in the interrupted batch.
    let manifest = manifest_rows(
        dir.path(),
        "external.csv",
        &[row("b", "b.txt", "read"), row("c", "c.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("external-store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    state.borrow_mut().external_write.push("b".into());
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(report.recovered_reconciliation, 0);
    assert_eq!(report.dispatched, 2);
    assert_eq!(report.saved, 1);
    assert_eq!(report.needs_reconciliation, 1);
    let calls = state.borrow().calls.clone();
    assert_eq!(calls.len(), 2);
    assert!(calls.contains(&"b".to_string()));
    assert!(calls.contains(&"c".to_string()));
    let after = store.load_items(&spec).unwrap();
    assert_eq!(after[0].status, BatchItemStatus::NeedsReconciliation);
    assert_eq!(after[1].status, BatchItemStatus::Saved);
    assert!(after[0].receipt.as_ref().unwrap().external_write);
    let run2 = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report2 = run2.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(report2.dispatched, 0);
    assert_eq!(state.borrow().calls.len(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn preview_and_status_texts_show_ids_sources_tasks_and_state() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    let manifest = manifest_rows(dir.path(), "m.csv", &[row("a", "a.txt", "summarize a")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let preview = format_preview(&spec);
    assert!(preview.contains("a.txt"));
    assert!(preview.contains("summarize a"));
    assert!(preview.contains(&spec.rows[0].input_version));
    let before = format_status(&store, &spec.batch_id).unwrap();
    assert!(before.contains("pending"));
    assert!(before.contains("attempts=0"));
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    let report = run.execute(RunMode::Pending).await.unwrap();
    let text = format_run_report(&report);
    assert!(text.contains("完成"));
    assert!(text.contains("已保存 1"));
    let after = format_status(&store, &spec.batch_id).unwrap();
    assert!(after.contains("saved"));
    assert!(after.contains("attempts=1"));
}

#[test]
fn json_manifest_imports_rows_and_options_parse() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    let manifest = write_file(
        dir.path(),
        "m.json",
        r#"[{"id":"j1","source":"a.txt","task":"read a"}]"#,
    );
    let store = BatchStore::new(dir.path().join("store"));
    let limits = parse_limits(&[
        "--concurrency",
        "2",
        "--max-cost",
        "1.5",
        "--max-tokens",
        "100",
    ])
    .unwrap();
    assert_eq!(limits.concurrency, 2);
    assert_eq!(limits.max_cost_usd, Some(1.5));
    assert_eq!(limits.max_tokens, Some(100));
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    assert_eq!(spec.rows.len(), 1);
    assert_eq!(spec.rows[0].id, "j1");
    assert_eq!(spec.rows[0].task, "read a");
    assert!(!spec.rows[0].missing);
    let options = parse_run_options(&["--only-failed", "--role", "reviewer"]).unwrap();
    assert!(options.only_failed);
    assert_eq!(options.role, "reviewer");
    assert!(parse_limits(&["--concurrency", "0"]).is_err());
    assert!(parse_limits(&["--bogus"]).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn a_source_changed_after_import_waits_for_a_recheck() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["same.txt", "edited.txt", "gone.txt"] {
        write_file(dir.path(), name, "as imported");
    }
    let manifest = manifest_rows(
        dir.path(),
        "m.csv",
        &[
            row("same", "same.txt", "read"),
            row("edited", "edited.txt", "read"),
            row("gone", "gone.txt", "read"),
        ],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    write_file(dir.path(), "edited.txt", "a newer text");
    std::fs::remove_file(dir.path().join("gone.txt")).unwrap();

    let state = Rc::new(RefCell::new(MockState::default()));
    let run = |spec: &super::manifest::BatchSpec| {
        BatchRun::new(
            store.clone(),
            spec.clone(),
            mock_worker(&state, None),
            BatchControl::new(),
        )
    };
    let report = run(&spec).execute(RunMode::Pending).await.unwrap();
    assert_eq!(state.borrow().calls, ["same"]);
    assert_eq!(
        (report.dispatched, report.outdated, report.pending),
        (1, 2, 2)
    );
    assert!(format_run_report(&report).contains("2 项的材料在导入后改过"));
    let status = format_status(&store, &spec.batch_id).unwrap();
    assert!(
        status.contains("材料在导入后改过或读不到了：edited.txt"),
        "{status}"
    );

    // The recheck records the new versions; only then may the item run.
    write_file(dir.path(), "gone.txt", "as imported");
    store.recheck(&spec, &manifest).unwrap();
    let status = format_status(&store, &spec.batch_id).unwrap();
    assert!(!status.contains("读不到了：edited.txt"), "{status}");
    let spec = store.load_spec(&spec.batch_id).unwrap();
    let report = run(&spec).execute(RunMode::Pending).await.unwrap();
    assert_eq!(state.borrow().calls, ["same", "edited", "gone"]);
    assert_eq!((report.outdated, report.saved), (0, 3));
}

#[test]
fn a_batch_has_one_run_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let store = BatchStore::new(dir.path());
    let claim = store.claim("one").unwrap();
    assert!(store.is_running("one"));
    assert!(store.claim("one").is_none());
    assert!(store.claim("two").is_some());
    drop(claim);
    assert!(!store.is_running("one"));
    assert!(store.claim("one").is_some());
}

struct NullWorker;

#[async_trait::async_trait(?Send)]
impl BatchWorker for NullWorker {
    async fn run(
        &self,
        item: &BatchItem,
        _: &CancellationToken,
    ) -> Result<BatchWorkOutput, BatchWorkerError> {
        Ok(BatchWorkOutput {
            result: json!(null),
            citations: vec![BatchCitation {
                source: item.source.clone(),
                location: "line 1".into(),
                quote: None,
            }],
            receipt: BatchReceipt {
                id: "null-receipt".into(),
                cost_usd: 0.25,
                tokens: 4,
                external_write: false,
            },
            observed_source_version: Some(item.source_version.clone()),
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_null_survives_reopen_export_and_reruns() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "find")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        Rc::new(NullWorker),
        BatchControl::new(),
    );
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().saved, 1);
    let reopened = store.load_spec(&spec.batch_id).unwrap();
    let item = &store.load_items(&reopened).unwrap()[0];
    assert_eq!(item.result, Some(json!(null)));
    assert_eq!(item.citations.len(), 1);
    assert_eq!(item.receipt.as_ref().unwrap().id, "null-receipt");
    assert_eq!(item.cost_usd, 0.25);
    let csv = store.export_csv(&spec.batch_id).unwrap();
    let rows = parse_csv_records(&csv).unwrap();
    assert_eq!(rows[1][11], "null");
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().dispatched, 0);
    assert_eq!(
        run.execute(RunMode::FailedOnly).await.unwrap().dispatched,
        0
    );
}

#[test]
fn legacy_ambiguous_result_requires_review_without_losing_evidence() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "find")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    item.status = BatchItemStatus::Saved;
    item.citations.push(BatchCitation {
        source: "a.txt".into(),
        location: "line 1".into(),
        quote: None,
    });
    item.cost_usd = 0.25;
    item.attempt_cost_usd = 0.25;
    item.tokens = 4;
    item.attempt_tokens = 4;
    item.result_input_version = Some(item.input_version.clone());
    item.receipt = Some(BatchReceipt {
        id: "old".into(),
        cost_usd: 0.25,
        tokens: 4,
        external_write: false,
    });
    let mut value = serde_json::to_value(item).unwrap();
    value["format_version"] = json!(1);
    value.as_object_mut().unwrap().remove("result_is_null");
    let path = dir
        .path()
        .join("store")
        .join(&spec.batch_id)
        .join("items")
        .join("1.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, kiana_json::stringify_native_pretty(&value, 2)).unwrap();
    let item = &store.load_items(&spec).unwrap()[0];
    assert_eq!(item.status, BatchItemStatus::NeedsReconciliation);
    assert!(item.needs_review);
    assert_eq!(item.citations.len(), 1);
    assert_eq!(item.receipt.as_ref().unwrap().id, "old");
    assert_eq!(item.cost_usd, 0.25);
    store
        .review_delivery(&spec.batch_id, 1, "old", "null")
        .unwrap();
    let item = &store.load_items(&spec).unwrap()[0];
    assert_eq!(item.status, BatchItemStatus::Saved);
    assert_eq!(item.result, Some(json!(null)));
    assert!(item.needs_review);
    assert!(item.source_review_pending);
    assert_eq!(item.result_input_version, None);
    assert_eq!(
        item.claimed_result_input_version.as_deref(),
        Some(spec.rows[0].input_version.as_str())
    );
}

#[test]
fn ordinary_values_keep_their_identity_in_item_records() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "find")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    for value in [json!(false), json!(0), json!(""), json!({"answer": "yes"})] {
        item.result = Some(value.clone());
        store.save_item(&spec.batch_id, &item).unwrap();
        assert_eq!(store.load_items(&spec).unwrap()[0].result, Some(value));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn review_legacy_missing_retries_only_one_and_keeps_evidence() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    write_file(dir.path(), "b.txt", "other");
    let manifest = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("a", "a.txt", "find"), row("b", "b.txt", "find")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut items = store.load_items(&spec).unwrap();
    items[0].status = BatchItemStatus::Saved;
    items[0].cost_usd = 0.25;
    items[0].attempt_cost_usd = 0.25;
    items[0].tokens = 4;
    items[0].attempt_tokens = 4;
    items[0].receipt = Some(BatchReceipt {
        id: "old".into(),
        cost_usd: 0.25,
        tokens: 4,
        external_write: false,
    });
    items[0].citations.push(BatchCitation {
        source: "a.txt".into(),
        location: "line 1".into(),
        quote: None,
    });
    items[1].status = BatchItemStatus::Failed;
    store.save_item(&spec.batch_id, &items[1]).unwrap();
    let mut old = serde_json::to_value(&items[0]).unwrap();
    old["format_version"] = json!(1);
    old.as_object_mut().unwrap().remove("result_is_null");
    old.as_object_mut().unwrap().remove("prior_attempts");
    let old_text = kiana_json::stringify_native_pretty(&old, 2);
    let path = dir
        .path()
        .join("store")
        .join(&spec.batch_id)
        .join("items")
        .join("1.json");
    std::fs::write(&path, &old_text).unwrap();
    assert!(
        store
            .review_delivery(&spec.batch_id, 1, "wrong", "missing")
            .is_err()
    );
    store
        .review_delivery(&spec.batch_id, 1, "old", "missing")
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(path.with_extension("v1.json")).unwrap(),
        old_text
    );
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    assert_eq!(
        run.execute(RunMode::FailedIndex(1))
            .await
            .unwrap()
            .dispatched,
        1
    );
    assert_eq!(state.borrow().calls, vec!["a"]);
    let records = store.load_items(&spec).unwrap();
    assert_eq!(
        records[0].prior_attempts[0].receipt.as_ref().unwrap().id,
        "old"
    );
    assert_eq!(records[0].prior_attempts[0].citations[0].location, "line 1");
    assert_eq!(records[0].cost_usd, 0.25);
    assert_eq!(records[1].status, BatchItemStatus::Failed);
}

#[test]
fn batch_claim_respects_existing_file_lock() {
    let dir = tempfile::tempdir().unwrap();
    let store = BatchStore::new(dir.path());
    let lock =
        kiana_core::file_lock::FileLock::try_acquire_exclusive(dir.path().join("one/batch.lock"))
            .unwrap()
            .unwrap();
    assert!(store.claim("one").is_none());
    drop(lock);
    assert!(store.claim("one").is_some());
}

#[test]
fn damaged_saved_v2_record_is_not_silently_accepted() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "find")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    item.status = BatchItemStatus::Saved;
    store.save_item(&spec.batch_id, &item).unwrap();
    assert!(store.load_items(&spec).is_err());
}

struct ChangedDuringReadWorker {
    accepted: RefCell<Option<tokio::sync::oneshot::Sender<()>>>,
    proceed: RefCell<Option<tokio::sync::oneshot::Receiver<()>>>,
    read_done: RefCell<Option<tokio::sync::oneshot::Sender<()>>>,
    finish: RefCell<Option<tokio::sync::oneshot::Receiver<()>>>,
}

#[async_trait::async_trait(?Send)]
impl BatchWorker for ChangedDuringReadWorker {
    async fn run(
        &self,
        item: &BatchItem,
        _: &CancellationToken,
    ) -> Result<BatchWorkOutput, BatchWorkerError> {
        use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
        use kiana_tools::read::ReadOperations;
        let proceed = self.proceed.borrow_mut().take().unwrap();
        let finish = self.finish.borrow_mut().take().unwrap();
        self.accepted.borrow_mut().take().unwrap().send(()).unwrap();
        proceed.await.unwrap();
        let evidence = std::sync::Arc::new(crate::fleet::batch_read::ReadEvidence::new(
            item.source_path.clone(),
        ));
        let backend = crate::fleet::batch_read::BatchReadOperations {
            evidence: evidence.clone(),
        };
        let bytes = crate::fleet::batch_read::with_call_id(
            "read-1".into(),
            backend.read_file(&item.source_path),
        )
        .await
        .unwrap();
        let answer = String::from_utf8(bytes).unwrap();
        let content = vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: answer.clone(),
            text_signature: None,
        })];
        evidence.tool_output("read-1", content.clone(), false);
        evidence.sent_task(true);
        evidence.simulate_host_adapter();
        evidence.sent_result("read-1", "read", &content, false);
        evidence.openai_payload(
            &json!({"input": [
                {"role": "user", "content": [{"type": "input_text", "text": "task"}]},
                {"type": "function_call_output", "call_id": "read-1", "output": answer}
            ]}),
            "task",
        );
        self.read_done
            .borrow_mut()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        finish.await.unwrap();
        Ok(BatchWorkOutput {
            result: json!(answer),
            citations: vec![BatchCitation {
                source: item.source.clone(),
                location: "line 1".into(),
                quote: None,
            }],
            receipt: BatchReceipt {
                id: "changed".into(),
                cost_usd: 0.25,
                tokens: 4,
                external_write: false,
            },
            observed_source_version: evidence.version(),
        })
    }
}

async fn changed_source_records_actual_version(restore: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = write_file(dir.path(), "a.txt", "RED-10");
    let manifest = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("a", "a.txt", "first line")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let (proceed_tx, proceed_rx) = tokio::sync::oneshot::channel();
    let (read_tx, read_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
    let worker = Rc::new(ChangedDuringReadWorker {
        accepted: RefCell::new(Some(accepted_tx)),
        proceed: RefCell::new(Some(proceed_rx)),
        read_done: RefCell::new(Some(read_tx)),
        finish: RefCell::new(Some(finish_rx)),
    });
    let run = BatchRun::new(store.clone(), spec.clone(), worker, BatchControl::new());
    let change = async {
        accepted_rx.await.unwrap();
        std::fs::write(&path, "BLUE-25").unwrap();
        proceed_tx.send(()).unwrap();
        read_rx.await.unwrap();
        if restore {
            std::fs::write(&path, "RED-10").unwrap();
        }
        finish_tx.send(()).unwrap();
    };
    let (report, ()) = tokio::join!(run.execute(RunMode::Pending), change);
    assert_eq!(report.unwrap().dispatched, 1);
    let item = &store.load_items(&spec).unwrap()[0];
    assert_eq!(item.result, Some(json!("BLUE-25")));
    assert!(item.needs_review);
    assert_eq!(
        item.result_source_version.as_deref(),
        Some(crate::subagent::result::sha256_hex(b"BLUE-25").as_str())
    );
    assert_ne!(
        item.result_input_version.as_deref(),
        Some(spec.rows[0].input_version.as_str())
    );
    assert_eq!(item.cost_usd, 0.25);
    assert_eq!(item.citations.len(), 1);
    let csv = parse_csv_records(&store.export_csv(&spec.batch_id).unwrap()).unwrap();
    let review = csv[0]
        .iter()
        .position(|column| column == "needs_review")
        .unwrap();
    let version = csv[0]
        .iter()
        .position(|column| column == "result_input_version")
        .unwrap();
    assert_eq!(csv[1][review], "true");
    assert_ne!(csv[1][version], spec.rows[0].input_version);
    assert_eq!(store.recheck(&spec, &manifest).unwrap().review, vec!["a"]);
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().dispatched, 0);
    assert_eq!(
        run.execute(RunMode::FailedOnly).await.unwrap().dispatched,
        0
    );
    if !restore {
        return;
    }
    store
        .retry_reviewed_source(&spec.batch_id, 1, "changed")
        .unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let retry = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    assert_eq!(
        retry
            .execute(RunMode::FailedIndex(1))
            .await
            .unwrap()
            .dispatched,
        1
    );
    let item = &store.load_items(&spec).unwrap()[0];
    let prior = &item.prior_attempts[0];
    assert_eq!(prior.result, Some(json!("BLUE-25")));
    assert_eq!(
        prior.result_source_path.as_deref(),
        Some(spec.rows[0].source_path.as_str())
    );
    assert_eq!(
        prior.result_source_version.as_deref(),
        Some(crate::subagent::result::sha256_hex(b"BLUE-25").as_str())
    );
    assert_eq!(prior.receipt.as_ref().unwrap().id, "changed");
    assert_eq!(prior.citations.len(), 1);
    assert_eq!(item.cost_usd, 0.25);
}

#[tokio::test(flavor = "current_thread")]
async fn read_changed_source_and_kept_changed_records_actual_version() {
    changed_source_records_actual_version(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn read_changed_then_restored_source_records_actual_version() {
    changed_source_records_actual_version(true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn same_name_paths_keep_original_result_source_after_recheck() {
    let dir = tempfile::tempdir().unwrap();
    let old_path = write_file(dir.path(), "first/a.txt", "same");
    write_file(dir.path(), "second/a.txt", "same");
    let original = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("doc", "first/a.txt", "find")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &original, BatchLimits::default()).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().saved, 1);
    let updated = manifest_rows(
        dir.path(),
        "updated.csv",
        &[row("doc", "second/a.txt", "find")],
    );
    assert_eq!(store.recheck(&spec, &updated).unwrap().review, vec!["doc"]);
    std::fs::remove_file(&old_path).unwrap();
    let reopened = store.load_spec(&spec.batch_id).unwrap();
    let item = &store.load_items(&reopened).unwrap()[0];
    assert!(item.needs_review);
    assert_eq!(
        item.result_source_path.as_deref(),
        Some(spec.rows[0].source_path.as_str())
    );
    assert_ne!(item.source_path, spec.rows[0].source_path);
    let csv = parse_csv_records(&store.export_csv(&spec.batch_id).unwrap()).unwrap();
    assert_eq!(csv[0].len(), csv[1].len());
    let source = csv[0]
        .iter()
        .position(|column| column == "result_source_path")
        .unwrap();
    let availability = csv[0]
        .iter()
        .position(|column| column == "result_evidence")
        .unwrap();
    assert_eq!(csv[1][source], spec.rows[0].source_path);
    assert_eq!(csv[1][availability], "no_snapshot");
}

async fn source_review_preserves_independent_reason(review_first: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = write_file(dir.path(), "a.txt", "old");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "find")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    run.execute(RunMode::Pending).await.unwrap();
    let mut old = store.load_items(&spec).unwrap().remove(0);
    old.needs_review = true;
    old.review_reason = Some("独立账目待核对".into());
    let mut value = serde_json::to_value(old).unwrap();
    value["format_version"] = json!(2);
    let item_path = dir
        .path()
        .join("store")
        .join(&spec.batch_id)
        .join("items/1.json");
    std::fs::write(item_path, kiana_json::stringify_native_pretty(&value, 2)).unwrap();
    if review_first {
        store
            .retry_reviewed_source(&spec.batch_id, 1, "mock-a-1")
            .unwrap();
    }
    std::fs::write(&path, "new").unwrap();
    assert_eq!(store.recheck(&spec, &manifest).unwrap().review, vec!["a"]);
    store
        .retry_reviewed_source(&spec.batch_id, 1, "mock-a-1")
        .unwrap();
    let updated = store.load_spec(&spec.batch_id).unwrap();
    let item = &store.load_items(&updated).unwrap()[0];
    assert!(item.needs_review);
    assert_eq!(item.review_reason.as_deref(), Some("独立账目待核对"));
    let run = BatchRun::new(
        store.clone(),
        updated,
        mock_worker(&state, None),
        BatchControl::new(),
    );
    assert_eq!(
        run.execute(RunMode::FailedIndex(1))
            .await
            .unwrap()
            .dispatched,
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn source_review_after_recheck_preserves_other_reason() {
    source_review_preserves_independent_reason(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn source_review_before_recheck_preserves_other_reason() {
    source_review_preserves_independent_reason(true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn unsettled_accounting_stops_dispatch_and_survives_reopen() {
    struct Unsettled(Rc<RefCell<usize>>);
    #[async_trait::async_trait(?Send)]
    impl BatchWorker for Unsettled {
        async fn run(
            &self,
            _: &BatchItem,
            _: &CancellationToken,
        ) -> Result<BatchWorkOutput, BatchWorkerError> {
            *self.0.borrow_mut() += 1;
            Err(BatchWorkerError {
                partial_accounting: None,
                no_dispatch: None,
                message: "agent still running; partial cost 0.01".into(),
                receipt: None,
                external_write: false,
                delivery_uncertain: true,
                citations: Vec::new(),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    let manifest = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("a", "a.txt", "read"), row("b", "b.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(
        &store,
        &manifest,
        BatchLimits {
            concurrency: 1,
            ..BatchLimits::default()
        },
    )
    .unwrap();
    let calls = Rc::new(RefCell::new(0));
    let worker: Rc<dyn BatchWorker> = Rc::new(Unsettled(calls.clone()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        worker.clone(),
        BatchControl::new(),
    );
    let first = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(first.stop, Some(BatchStopReason::AccountingUncertain));
    assert_eq!(*calls.borrow(), 1);
    let reopened = BatchRun::new(store, spec, worker, BatchControl::new());
    let second = reopened.execute(RunMode::Pending).await.unwrap();
    assert_eq!(second.stop, Some(BatchStopReason::AccountingUncertain));
    assert_eq!(*calls.borrow(), 1);
}

fn invoice(cost_usd: f64, tokens: u64) -> VerifiedBill<'static> {
    VerifiedBill {
        cost_usd,
        tokens,
        source: "invoice",
    }
}

#[test]
fn manual_accounting_requires_current_trusted_observation_and_preserves_it() {
    use super::store::BatchPartialAccounting;
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "read")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    item.status = BatchItemStatus::NeedsReconciliation;
    item.attempts = 2;
    item.error = Some("agent 42; partial 0.3".into());
    item.needs_review = true;
    item.review_reason = Some("执行者没有交付结果，请人工核对".into());
    store.save_item(&spec.batch_id, &item).unwrap();
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(0.5, 9))
            .is_err()
    );
    item.partial_accounting = Some(BatchPartialAccounting {
        attempt: 2,
        agent_id: "42".into(),
        cost_usd: 0.3,
        tokens: 8,
        observation: "agent 42; partial 0.3".into(),
    });
    store.save_item(&spec.batch_id, &item).unwrap();
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 1, "42", invoice(0.5, 9))
            .is_err()
    );
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(0.2, 9))
            .is_err()
    );
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(0.5, 7))
            .is_err()
    );
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(f64::NAN, 9))
            .is_err()
    );
    store
        .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(0.5, 9))
        .unwrap();
    assert!(
        store
            .settle_accounting(&spec.batch_id, 1, 2, "42", invoice(0.5, 9))
            .is_err()
    );
    let item = store.load_items(&spec).unwrap().remove(0);
    assert_eq!(item.cost_usd, 0.5);
    assert_eq!(item.error.as_deref(), Some("agent 42; partial 0.3"));
    assert!(item.receipt.is_none());
    assert_eq!(item.manual_settlement.unwrap().observed.cost_usd, 0.3);
    assert!(
        store
            .review_delivery(&spec.batch_id, 1, "none", "missing")
            .is_err()
    );
    assert!(
        store
            .review_manual_delivery(&spec.batch_id, 1, 1, "none", "missing")
            .is_err()
    );
    store
        .review_manual_delivery(&spec.batch_id, 1, 2, "none", "missing")
        .unwrap();
    assert_eq!(
        store.load_items(&spec).unwrap()[0].status,
        BatchItemStatus::Failed
    );
}

#[tokio::test(flavor = "current_thread")]
async fn corrupted_manual_settlement_blocks_reviewed_retry_after_reopen() {
    use super::store::BatchPartialAccounting;
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "source");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "read")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    item.status = BatchItemStatus::NeedsReconciliation;
    item.attempts = 1;
    item.needs_review = true;
    item.review_reason = Some("执行者没有交付结果，请人工核对".into());
    item.partial_accounting = Some(BatchPartialAccounting {
        attempt: 1,
        agent_id: "42".into(),
        cost_usd: 0.3,
        tokens: 8,
        observation: "partial observation".into(),
    });
    store.save_item(&spec.batch_id, &item).unwrap();
    store
        .settle_accounting(&spec.batch_id, 1, 1, "42", invoice(0.5, 9))
        .unwrap();
    store
        .review_manual_delivery(&spec.batch_id, 1, 1, "none", "missing")
        .unwrap();
    let item = store.load_items(&spec).unwrap().remove(0);
    assert_eq!(item.status, BatchItemStatus::Failed);
    for delete_both in [false, true] {
        let mut damaged = item.clone();
        if delete_both {
            damaged.partial_accounting = None;
            damaged.manual_settlement = None;
        } else {
            damaged
                .manual_settlement
                .as_mut()
                .unwrap()
                .stopped_confirmed = false;
        }
        store.save_item(&spec.batch_id, &damaged).unwrap();
        let state = Rc::new(RefCell::new(MockState::default()));
        let run = BatchRun::new(
            store.clone(),
            spec.clone(),
            mock_worker(&state, None),
            BatchControl::new(),
        );
        let report = run.execute(RunMode::FailedIndex(1)).await.unwrap();
        assert_eq!(report.stop, Some(BatchStopReason::AccountingUncertain));
        assert_eq!(report.dispatched, 0);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn pre_dispatch_failure_can_retry_after_configuration_repair() {
    use super::store::BatchNoDispatchSource;
    struct ConfigWorker(Rc<std::cell::Cell<bool>>);
    #[async_trait::async_trait(?Send)]
    impl BatchWorker for ConfigWorker {
        async fn run(
            &self,
            item: &BatchItem,
            _: &CancellationToken,
        ) -> Result<BatchWorkOutput, BatchWorkerError> {
            if !self.0.get() {
                return Err(BatchWorkerError::before_dispatch(
                    "invalid configuration",
                    BatchNoDispatchSource::FleetAdmission,
                ));
            }
            Ok(BatchWorkOutput {
                result: json!("ok"),
                citations: Vec::new(),
                receipt: BatchReceipt {
                    id: format!("receipt-{}", item.id),
                    cost_usd: 0.0,
                    tokens: 0,
                    external_write: false,
                },
                observed_source_version: Some(item.source_version.clone()),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    let manifest = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("a", "a.txt", "read"), row("b", "b.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(
        &store,
        &manifest,
        BatchLimits {
            concurrency: 1,
            ..BatchLimits::default()
        },
    )
    .unwrap();
    let repaired = Rc::new(std::cell::Cell::new(false));
    let worker: Rc<dyn BatchWorker> = Rc::new(ConfigWorker(repaired.clone()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        worker.clone(),
        BatchControl::new(),
    );
    let first = run.execute(RunMode::Pending).await.unwrap();
    assert_eq!(first.dispatched, 2);
    let failed = store.load_items(&spec).unwrap();
    assert!(
        failed
            .iter()
            .all(|item| item.status == BatchItemStatus::Failed
                && item.no_dispatch.is_some()
                && item.receipt.is_none())
    );
    repaired.set(true);
    let one = run.execute(RunMode::FailedIndex(1)).await.unwrap();
    assert_eq!(one.dispatched, 1);
    let other = run.execute(RunMode::FailedOnly).await.unwrap();
    assert_eq!(other.dispatched, 1);
    let items = store.load_items(&spec).unwrap();
    assert!(
        items
            .iter()
            .all(|item| item.status == BatchItemStatus::Saved
                && item.prior_attempts[0].no_dispatch.is_some())
    );
}

#[tokio::test(flavor = "current_thread")]
async fn absent_or_stale_no_dispatch_proof_stops_retry_and_other_dispatch() {
    use super::store::{BatchNoDispatchProof, BatchNoDispatchSource};
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    write_file(dir.path(), "b.txt", "b");
    let manifest = manifest_rows(
        dir.path(),
        "manifest.csv",
        &[row("a", "a.txt", "read"), row("b", "b.txt", "read")],
    );
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let mut item = store.load_items(&spec).unwrap().remove(0);
    item.status = BatchItemStatus::Failed;
    item.attempts = 2;
    let state = Rc::new(RefCell::new(MockState::default()));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        mock_worker(&state, None),
        BatchControl::new(),
    );
    for proof in [
        None,
        Some(BatchNoDispatchProof {
            attempt: 1,
            source: BatchNoDispatchSource::RequestPreparation,
            reason: "invalid config".into(),
            cost_usd: 0.0,
            tokens: 0,
        }),
    ] {
        item.no_dispatch = proof;
        store.save_item(&spec.batch_id, &item).unwrap();
        for mode in [RunMode::FailedIndex(1), RunMode::Pending] {
            let report = run.execute(mode).await.unwrap();
            assert_eq!(report.stop, Some(BatchStopReason::AccountingUncertain));
            assert_eq!(report.dispatched, 0);
        }
    }
    assert!(state.borrow().calls.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_cancellation_can_be_retried_after_reopen() {
    struct PreflightWorker(Rc<std::cell::Cell<bool>>);
    #[async_trait::async_trait(?Send)]
    impl BatchWorker for PreflightWorker {
        async fn run(
            &self,
            item: &BatchItem,
            _: &CancellationToken,
        ) -> Result<BatchWorkOutput, BatchWorkerError> {
            let cancel = CancellationToken::new();
            if self.0.replace(false) {
                cancel.cancel();
            }
            if let Some(error) = super::fleet_worker::preflight(&cancel, true) {
                return Err(error);
            }
            Ok(BatchWorkOutput {
                result: json!("ok"),
                citations: Vec::new(),
                receipt: BatchReceipt {
                    id: "retry".into(),
                    cost_usd: 0.0,
                    tokens: 0,
                    external_write: false,
                },
                observed_source_version: Some(item.source_version.clone()),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "a.txt", "a");
    let manifest = manifest_rows(dir.path(), "manifest.csv", &[row("a", "a.txt", "read")]);
    let store = BatchStore::new(dir.path().join("store"));
    let spec = import_manifest(&store, &manifest, BatchLimits::default()).unwrap();
    let worker: Rc<dyn BatchWorker> = Rc::new(PreflightWorker(Rc::new(std::cell::Cell::new(true))));
    let run = BatchRun::new(
        store.clone(),
        spec.clone(),
        worker.clone(),
        BatchControl::new(),
    );
    assert_eq!(run.execute(RunMode::Pending).await.unwrap().dispatched, 1);
    let item = store.load_items(&spec).unwrap().remove(0);
    assert_eq!(item.status, BatchItemStatus::Failed);
    assert_eq!(
        item.no_dispatch.unwrap().source,
        super::store::BatchNoDispatchSource::InitialCancellation
    );
    let reopened = BatchRun::new(store.clone(), spec.clone(), worker, BatchControl::new());
    assert_eq!(
        reopened
            .execute(RunMode::FailedIndex(1))
            .await
            .unwrap()
            .dispatched,
        1
    );
    let item = store.load_items(&spec).unwrap().remove(0);
    assert_eq!(item.status, BatchItemStatus::Saved);
    assert_eq!(
        item.prior_attempts[0].no_dispatch.as_ref().unwrap().source,
        super::store::BatchNoDispatchSource::InitialCancellation
    );
}

#[test]
fn stored_hundred_items_select_failed_and_hold_uncertain_without_models() {
    use super::run::{BatchRunReport, dispatch_gate, recover_records, select_candidates};

    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for i in 1..=100 {
        let source = format!("{i}.txt");
        write_file(dir.path(), &source, &format!("source {i}"));
        rows.push(row(&format!("doc-{i}"), &source, "read"));
    }
    let manifest = manifest_rows(dir.path(), "manifest.csv", &rows);
    let path = dir.path().join("store");
    let store = BatchStore::new(&path);
    let limits = BatchLimits {
        max_tokens: Some(99),
        ..BatchLimits::default()
    };
    let spec = import_manifest(&store, &manifest, limits).unwrap();
    let mut records = store.load_items(&spec).unwrap();
    for record in &mut records {
        record.attempts = 1;
        if record.index == 51 {
            record.status = BatchItemStatus::Failed;
            record.error = Some("source unavailable".into());
            record.receipt = Some(BatchReceipt {
                id: "failed-51".into(),
                cost_usd: 0.0,
                tokens: 0,
                external_write: false,
            });
        } else {
            record.status = BatchItemStatus::Saved;
            record.result = Some(json!(format!("result {}", record.index)));
            record.tokens = 1;
        }
        store.save_item(&spec.batch_id, record).unwrap();
    }
    let batch_id = spec.batch_id.clone();
    drop(store);
    let store = BatchStore::new(&path);
    let spec = store.load_spec(&batch_id).unwrap();
    let mut records = store.load_items(&spec).unwrap();
    assert_eq!(
        select_candidates(&spec, &records, RunMode::FailedOnly),
        vec![50]
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| r.status == BatchItemStatus::Saved)
            .count(),
        99
    );
    let csv = store.export_csv(&batch_id).unwrap();
    let lines = parse_csv_records(&csv).unwrap();
    assert_eq!(lines.len(), 101);
    for (position, line) in lines.iter().enumerate().skip(1) {
        assert_eq!(line[1], format!("doc-{position}"));
    }
    let control = BatchControl::new();
    store.set_paused(&batch_id, true).unwrap();
    assert_eq!(
        dispatch_gate(&control, &store, &spec, &records).unwrap(),
        Some(BatchStopReason::Paused)
    );
    store.set_paused(&batch_id, false).unwrap();
    assert_eq!(
        dispatch_gate(&control, &store, &spec, &records).unwrap(),
        Some(BatchStopReason::BudgetExhausted)
    );

    records[0].status = BatchItemStatus::Running;
    records[1].status = BatchItemStatus::Received;
    records[1].receipt = None;
    records[2].status = BatchItemStatus::Failed;
    records[2].receipt = Some(BatchReceipt {
        id: "external".into(),
        cost_usd: 0.0,
        tokens: 0,
        external_write: true,
    });
    for record in &records[..3] {
        store.save_item(&batch_id, record).unwrap();
    }
    drop(store);
    let store = BatchStore::new(&path);
    let mut records = store.load_items(&spec).unwrap();
    let mut report = BatchRunReport::empty(&batch_id);
    recover_records(&store, &spec, &mut records, &mut report).unwrap();
    assert_eq!(report.recovered_reconciliation, 3);
    assert_eq!(
        dispatch_gate(&control, &store, &spec, &records).unwrap(),
        Some(BatchStopReason::AccountingUncertain)
    );
    assert!(
        records[..3]
            .iter()
            .all(|record| record.status == BatchItemStatus::NeedsReconciliation)
    );
    assert_eq!(
        select_candidates(&spec, &records, RunMode::FailedOnly),
        vec![50]
    );
    drop(store);
    let store = BatchStore::new(&path);
    let reopened = store.load_items(&spec).unwrap();
    assert!(
        reopened[..3]
            .iter()
            .all(|record| record.status == BatchItemStatus::NeedsReconciliation)
    );
    assert_eq!(
        select_candidates(&spec, &reopened, RunMode::FailedOnly),
        vec![50]
    );
}
