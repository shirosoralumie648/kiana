//! WP05-AC15：后台输出保留期与会话启动恢复。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_session::background::{
    BackgroundTaskJournal, BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskRecord,
    BackgroundTaskStatus, BackgroundTaskTerminal, MemoryTaskJournal, PruneReport,
    RecordingNotifier, TaskUsage, prune_expired,
};

const DAY: u64 = 86_400_000;
const RETENTION: u64 = 7 * DAY;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time after Unix epoch")
        .as_millis()
        .try_into()
        .expect("system time fits in u64 milliseconds")
}

fn manager(
    dir: &Path,
    journal: Arc<MemoryTaskJournal>,
    notifier: Arc<RecordingNotifier>,
) -> Arc<BackgroundTaskManager> {
    BackgroundTaskManager::new(BackgroundTaskOptions::new(
        dir.to_path_buf(),
        journal,
        notifier,
    ))
}

struct Fixture {
    dir: tempfile::TempDir,
    journal: Arc<MemoryTaskJournal>,
    notifier: Arc<RecordingNotifier>,
    manager: Arc<BackgroundTaskManager>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary output directory");
        let journal = Arc::new(MemoryTaskJournal::new());
        let notifier = Arc::new(RecordingNotifier::new());
        let manager = manager(dir.path(), journal.clone(), notifier.clone());
        Self {
            dir,
            journal,
            notifier,
            manager,
        }
    }

    async fn save(&self, spec: RecordSpec) -> BackgroundTaskRecord {
        let path = self.dir.path().join(format!("{}.output", spec.task_id));
        save_record(&self.journal, path, spec).await
    }
}

struct RecordSpec {
    task_id: &'static str,
    status: BackgroundTaskStatus,
    notified: bool,
    work_backed: bool,
    terminal: Option<u64>,
    updated_at_ms: u64,
    created_at_ms: u64,
    pid: Option<u32>,
    output: &'static [u8],
}

impl RecordSpec {
    fn new(
        task_id: &'static str,
        status: BackgroundTaskStatus,
        updated_at_ms: u64,
        output: &'static [u8],
    ) -> Self {
        Self {
            task_id,
            status,
            notified: status.is_terminal(),
            work_backed: false,
            terminal: status.is_terminal().then_some(updated_at_ms),
            updated_at_ms,
            created_at_ms: 1,
            pid: None,
            output,
        }
    }
}

async fn save_record(
    journal: &MemoryTaskJournal,
    path: PathBuf,
    spec: RecordSpec,
) -> BackgroundTaskRecord {
    tokio::fs::write(&path, spec.output)
        .await
        .expect("write task output");
    let record = BackgroundTaskRecord {
        version: 1,
        task_id: spec.task_id.to_owned(),
        parent_session_id: "parent".to_owned(),
        parent_turn_id: "turn-1".to_owned(),
        tool: "agent".to_owned(),
        description: None,
        status: spec.status,
        terminal_seq: u64::from(spec.status.is_terminal()),
        terminal: spec.terminal.map(|finished_at_ms| BackgroundTaskTerminal {
            status: spec.status,
            reason: None,
            exit_code: Some(0),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
            finished_at_ms,
        }),
        output_path: path.to_string_lossy().into_owned(),
        output_bytes: spec.output.len() as u64,
        output_truncated: false,
        notified: spec.notified,
        attempts: 1,
        created_at_ms: spec.created_at_ms,
        updated_at_ms: spec.updated_at_ms,
        pid: spec.pid,
        process_start_token: None,
        work_backed: spec.work_backed,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    };
    journal
        .save(record.clone())
        .await
        .expect("save task record");
    record
}

async fn assert_missing(record: &BackgroundTaskRecord) {
    let error = tokio::fs::read(&record.output_path)
        .await
        .expect_err("pruned output should be missing");
    assert_eq!(error.kind(), ErrorKind::NotFound, "{}", record.task_id);
}

async fn assert_retained(record: &BackgroundTaskRecord) {
    let output = tokio::fs::read(&record.output_path)
        .await
        .expect("retained output should be readable");
    assert_eq!(
        output.len() as u64,
        record.output_bytes,
        "{}",
        record.task_id
    );
}

async fn dead_process_records(fixture: &Fixture, now: u64) -> [BackgroundTaskRecord; 3] {
    use BackgroundTaskStatus::{Queued, Running};

    let stale = now - 30 * DAY;
    let pid = Some(u32::MAX - 1);
    let g = fixture
        .save(RecordSpec {
            pid,
            ..RecordSpec::new("G", Queued, stale, b"queued")
        })
        .await;
    let h = fixture
        .save(RecordSpec {
            created_at_ms: 2,
            pid,
            ..RecordSpec::new("H", Running, stale, b"running")
        })
        .await;
    let i = fixture
        .save(RecordSpec {
            work_backed: true,
            created_at_ms: 3,
            pid,
            ..RecordSpec::new("I", Running, stale, b"work")
        })
        .await;
    [g, h, i]
}

#[tokio::test(flavor = "current_thread")]
async fn prune_matrix() {
    use BackgroundTaskStatus::{Completed, Running};

    let now = now_ms();
    let fixture = Fixture::new();
    let a = fixture
        .save(RecordSpec {
            updated_at_ms: now - DAY,
            ..RecordSpec::new("A", Completed, now - 8 * DAY, b"abc")
        })
        .await;
    let b = fixture
        .save(RecordSpec::new("B", Completed, now - 6 * DAY, b"safe"))
        .await;
    let c = fixture
        .save(RecordSpec::new("C", Running, now - 30 * DAY, b"running"))
        .await;
    let records = [a, b, c];
    let [a, b, c] = &records;
    assert_eq!(prune_expired(&records, now, RETENTION), [a]);
    assert_eq!(
        fixture.manager.prune_expired(now, RETENTION).await.unwrap(),
        PruneReport {
            removed: vec!["A".to_owned()],
            removed_bytes: 3,
            missing: vec![],
        }
    );
    assert_missing(a).await;
    assert_retained(b).await;
    assert_retained(c).await;

    let mut notified_running = c.clone();
    notified_running.notified = true;
    assert!(prune_expired(&[notified_running], now, RETENTION).is_empty());
    let mut boundary = a.clone();
    boundary.task_id = "boundary".to_owned();
    boundary.terminal.as_mut().unwrap().finished_at_ms = now - RETENTION;
    let mut epoch = a.clone();
    epoch.task_id = "epoch".to_owned();
    epoch.terminal.as_mut().unwrap().finished_at_ms = 0;
    let records = [epoch, boundary, a.clone()];
    assert_eq!(
        prune_expired(&records, now, RETENTION),
        [&records[0], &records[2]]
    );
    assert!(prune_expired(&records, DAY, RETENTION).is_empty());

    for spec in [
        RecordSpec {
            notified: false,
            ..RecordSpec::new("D", Completed, now - 30 * DAY, b"undelivered")
        },
        RecordSpec {
            work_backed: true,
            ..RecordSpec::new("E", Completed, now - 30 * DAY, b"work")
        },
    ] {
        let fixture = Fixture::new();
        let record = fixture.save(spec).await;
        assert!(prune_expired(std::slice::from_ref(&record), now, RETENTION).is_empty());
        assert_eq!(
            fixture.manager.prune_expired(now, RETENTION).await.unwrap(),
            PruneReport::default()
        );
        assert_retained(&record).await;
    }

    let fixture = Fixture::new();
    let f = fixture
        .save(RecordSpec {
            terminal: None,
            ..RecordSpec::new("F", Completed, now - 8 * DAY, b"fallback")
        })
        .await;
    assert_eq!(
        prune_expired(std::slice::from_ref(&f), now, RETENTION),
        [&f]
    );
    let actual_output = b"actual file length";
    tokio::fs::write(&f.output_path, actual_output)
        .await
        .unwrap();
    assert_eq!(
        fixture.manager.prune_expired(now, RETENTION).await.unwrap(),
        PruneReport {
            removed: vec!["F".to_owned()],
            removed_bytes: actual_output.len() as u64,
            missing: vec![],
        }
    );
    assert_missing(&f).await;

    let fixture = Fixture::new();
    let a = fixture
        .save(RecordSpec::new("A", Completed, now - 8 * DAY, b"abc"))
        .await;
    assert!(prune_expired(std::slice::from_ref(&a), now, 0).is_empty());
    assert_eq!(
        fixture.manager.prune_expired(now, 0).await.unwrap(),
        PruneReport::default()
    );
    assert_retained(&a).await;

    let fixture = Fixture::new();
    let missing = fixture
        .save(RecordSpec::new("M", Completed, now - 8 * DAY, b"missing"))
        .await;
    tokio::fs::remove_file(&missing.output_path).await.unwrap();
    assert_eq!(
        prune_expired(std::slice::from_ref(&missing), now, RETENTION),
        [&missing]
    );
    assert_eq!(
        fixture.manager.prune_expired(now, RETENTION).await.unwrap(),
        PruneReport {
            removed: vec![],
            removed_bytes: 0,
            missing: vec!["M".to_owned()],
        }
    );
}

#[tokio::test(flavor = "current_thread")]
async fn background_prune_rejects_external_paths_and_continues_after_errors() {
    use BackgroundTaskStatus::Completed;

    let now = now_ms();
    let stale = now - 8 * DAY;
    let fixture = Fixture::new();
    let external = tempfile::tempdir().expect("external directory");
    let outside = save_record(
        &fixture.journal,
        external.path().join("external.output"),
        RecordSpec::new("A-outside", Completed, stale, b"external output"),
    )
    .await;
    let directory = fixture
        .save(RecordSpec::new(
            "B-directory",
            Completed,
            stale,
            b"replaced",
        ))
        .await;
    tokio::fs::remove_file(&directory.output_path)
        .await
        .unwrap();
    tokio::fs::create_dir(&directory.output_path).await.unwrap();
    let interior = fixture
        .save(RecordSpec::new("Z-inside", Completed, stale, b"delete"))
        .await;

    #[cfg(unix)]
    let linked = {
        let link = fixture.dir.path().join("escape");
        std::os::unix::fs::symlink(external.path(), &link).expect("link external directory");
        save_record(
            &fixture.journal,
            link.join("linked.output"),
            RecordSpec::new("C-linked", Completed, stale, b"linked output"),
        )
        .await
    };
    #[cfg(unix)]
    let symlink = {
        let record = fixture
            .save(RecordSpec::new("D-symlink", Completed, stale, b"replaced"))
            .await;
        tokio::fs::remove_file(&record.output_path).await.unwrap();
        std::os::unix::fs::symlink(&outside.output_path, &record.output_path)
            .expect("link external file");
        record
    };

    let report = fixture.manager.prune_expired(now, RETENTION).await.unwrap();
    assert_eq!(
        report.removed.as_slice(),
        std::slice::from_ref(&interior.task_id)
    );
    assert_eq!(report.removed_bytes, 6);
    assert!(report.missing.is_empty());
    assert_retained(&outside).await;
    assert!(Path::new(&directory.output_path).is_dir());
    assert_missing(&interior).await;
    #[cfg(unix)]
    assert_retained(&linked).await;
    #[cfg(unix)]
    assert!(Path::new(&symlink.output_path).is_symlink());
    let error = fixture.manager.last_error().expect("prune error recorded");
    assert!(error.contains("Failed to prune background output"));
}

#[tokio::test(flavor = "current_thread")]
async fn prune_keeps_non_terminal_and_work_backed() {
    use BackgroundTaskStatus::{Completed, Running};

    let now = now_ms();
    let stale = now - 30 * DAY;
    let fixture = Fixture::new();
    let c = fixture
        .save(RecordSpec::new("C", Running, stale, b"running"))
        .await;
    let d = fixture
        .save(RecordSpec {
            notified: false,
            ..RecordSpec::new("D", Completed, stale, b"undelivered")
        })
        .await;
    let e = fixture
        .save(RecordSpec {
            work_backed: true,
            ..RecordSpec::new("E", Completed, stale, b"work")
        })
        .await;

    assert_eq!(
        fixture
            .manager
            .prune_expired(now + 30 * DAY, RETENTION)
            .await
            .unwrap(),
        PruneReport::default()
    );
    for record in [c, d, e] {
        assert_retained(&record).await;
        assert_eq!(
            fixture.manager.task(&record.task_id).await.unwrap(),
            Some(record)
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dead_process_records_are_terminalized_then_retained() {
    use BackgroundTaskStatus::{Completed, Interrupted, Running};

    let now = now_ms();
    let fixture = Fixture::new();
    let [g, h, i] = dead_process_records(&fixture, now).await;
    let before_sweep = now_ms();
    let (mut sweep, prune) = fixture
        .manager
        .sweep_and_prune(Some("parent"), RETENTION)
        .await
        .unwrap();
    let after_sweep = now_ms();

    sweep.terminalized.sort();
    assert_eq!(sweep.terminalized, ["G", "H"]);
    assert_eq!(sweep.skipped_work_backed, ["I"]);
    assert_eq!(prune, PruneReport::default());
    let notifications = fixture.notifier.notifications();
    let mut notified_ids: Vec<_> = notifications
        .iter()
        .map(|notification| notification.task_id.as_str())
        .collect();
    notified_ids.sort_unstable();
    assert_eq!(notified_ids, ["G", "H"]);

    for (record, reason) in [(&g, "never_started"), (&h, "process_lost")] {
        let loaded = fixture
            .manager
            .task(&record.task_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.status, Interrupted);
        assert!(loaded.notified);
        let terminal = loaded.terminal.as_ref().unwrap();
        assert_eq!(terminal.status, Interrupted);
        assert_eq!(terminal.reason.as_deref(), Some(reason));
        assert!((before_sweep..=after_sweep).contains(&terminal.finished_at_ms));
        assert_retained(record).await;
    }
    let running = fixture.manager.task("I").await.unwrap().unwrap();
    assert_eq!(running.status, Running);
    assert!(!running.notified);
    assert_eq!(running, i);
    assert_retained(&i).await;

    assert_eq!(
        fixture
            .manager
            .prune_expired(now + 8 * DAY, RETENTION)
            .await
            .unwrap(),
        PruneReport {
            removed: vec!["G".to_owned(), "H".to_owned()],
            removed_bytes: g.output_bytes + h.output_bytes,
            missing: vec![],
        }
    );
    assert_missing(&g).await;
    assert_missing(&h).await;
    assert_eq!(fixture.manager.task("I").await.unwrap().as_ref(), Some(&i));
    assert_retained(&i).await;

    // 过期终态先补投递，再在同一次启动清理中删除，验证组合入口的执行顺序。
    let fixture = Fixture::new();
    let stale = now - 30 * DAY;
    let d = fixture
        .save(RecordSpec {
            notified: false,
            ..RecordSpec::new("D", Completed, stale, b"undelivered")
        })
        .await;
    let a = fixture
        .save(RecordSpec {
            created_at_ms: 2,
            ..RecordSpec::new("A", Completed, stale, b"abc")
        })
        .await;
    let f = fixture
        .save(RecordSpec::new("F", Completed, stale, b"defg"))
        .await;
    let (sweep, prune) = fixture
        .manager
        .sweep_and_prune(Some("parent"), RETENTION)
        .await
        .unwrap();
    assert_eq!(sweep.renotified, ["D"]);
    let notifications = fixture.notifier.notifications();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].task_id, "D");
    assert!(fixture.manager.task("D").await.unwrap().unwrap().notified);
    assert_eq!(
        prune,
        PruneReport {
            removed: vec!["D".to_owned(), "F".to_owned(), "A".to_owned()],
            removed_bytes: d.output_bytes + f.output_bytes + a.output_bytes,
            missing: vec![],
        }
    );
    assert_missing(&d).await;
    assert_missing(&f).await;
    assert_missing(&a).await;
    assert_eq!(
        fixture.manager.prune_expired(now, RETENTION).await.unwrap(),
        PruneReport {
            removed: vec![],
            removed_bytes: 0,
            missing: vec!["D".to_owned(), "F".to_owned(), "A".to_owned()],
        }
    );
}

#[tokio::test(flavor = "current_thread")]
async fn prune_alone_never_removes_non_terminal_output() {
    let now = now_ms();
    let fixture = Fixture::new();
    let records = dead_process_records(&fixture, now).await;

    assert_eq!(
        fixture
            .manager
            .prune_expired(now + 30 * DAY, RETENTION)
            .await
            .unwrap(),
        PruneReport::default()
    );
    for record in records {
        assert_retained(&record).await;
        assert_eq!(
            fixture.manager.task(&record.task_id).await.unwrap(),
            Some(record)
        );
    }
    assert!(fixture.notifier.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn record_survives_prune_and_output_path_is_gone() {
    let now = now_ms();
    let fixture = Fixture::new();
    let a = fixture
        .save(RecordSpec::new(
            "A",
            BackgroundTaskStatus::Completed,
            now - 8 * DAY,
            b"1234567",
        ))
        .await;
    let before = fixture.manager.list("parent").await.unwrap();
    assert_eq!(before, [a]);
    assert_eq!(before[0].output_bytes, 7);
    assert!(!before[0].output_truncated);

    let prune = fixture.manager.prune_expired(now, RETENTION).await.unwrap();
    assert_eq!(prune.removed, ["A"]);
    let after = fixture.manager.list("parent").await.unwrap();
    assert_eq!(after, before);
    assert_eq!(
        fixture.manager.task("A").await.unwrap().as_ref(),
        after.first()
    );
    assert_missing(&after[0]).await;
}
