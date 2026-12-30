use super::*;

fn job(id: &str) -> CronJob {
    CronJob::new(id, "do work", ScheduleSpec::duration("1h"))
}

#[test]
fn memory_store_cas_advances_version_and_rejects_stale_writes() {
    let store = MemoryCronStore::new();
    let mut job = job("a");
    store.save_job(&job).expect("save");
    assert_eq!(store.get_job("a").expect("get").expect("some").version, 0);

    job.next_run_at = Some(100);
    assert!(store.compare_and_swap_job(0, &job).expect("cas"));
    let stored = store.get_job("a").expect("get").expect("some");
    assert_eq!(stored.version, 1);
    assert_eq!(stored.next_run_at, Some(100));

    job.next_run_at = Some(200);
    assert!(!store.compare_and_swap_job(0, &job).expect("stale"));
    assert_eq!(
        store.get_job("a").expect("get").expect("some").next_run_at,
        Some(100)
    );
}

#[test]
fn file_store_persists_across_instances_and_cas() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-cron-store-persist-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let job = job("daily");
    store.save_job(&job).expect("save");
    assert_eq!(store.list_jobs().expect("list").len(), 1);

    drop(store);
    let reopened = FileCronStore::new(dir.path()).expect("reopen");
    let mut stored = reopened.get_job("daily").expect("get").expect("some");
    assert_eq!(stored.prompt, "do work");
    stored.next_run_at = Some(42);
    assert!(reopened.compare_and_swap_job(0, &stored).expect("cas"));
    assert!(!reopened.compare_and_swap_job(0, &stored).expect("stale"));
    let stored = reopened.get_job("daily").expect("get").expect("some");
    assert_eq!(stored.version, 1);
    assert_eq!(stored.next_run_at, Some(42));
}

#[test]
fn file_store_rejects_path_like_ids() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-cron-store-safe-id-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut job = job("safe");
    job.id = "../escape".to_string();
    assert!(store.save_job(&job).is_err());
    assert!(store.get_job("../escape").is_err());
    let mut execution = CronExecution::claimed("../run", &job, 1, ProcessFingerprint::current(), 1);
    assert!(store.save_execution(&execution).is_err());
    execution.id = "run".to_string();
    assert!(store.save_execution(&execution).is_ok());
    assert!(store.get_execution("../run").is_err());
    assert!(store.claim_delivery("../run", "t", 1).is_err());
}

#[test]
fn file_store_rejects_invalid_one_shot_on_create_and_schedule_update_without_writing() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-cron-invalid-at-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let malformed = [
        "2026-11-07T09:30:00.garbageZ",
        "2026-11-07T09:30:00.Z",
        "2026-11-07T09:30.5Z",
    ];

    for (index, timestamp) in malformed.iter().enumerate() {
        let mut candidate = CronJob::new(
            format!("invalid-{index}"),
            "do work",
            ScheduleSpec::at(*timestamp),
        );
        let error = store.save_job(&candidate).expect_err("invalid create");
        assert!(error.to_string().contains(timestamp), "{error}");
        assert!(store.get_job(&candidate.id).expect("get").is_none());
        assert!(
            !dir.path()
                .join("jobs")
                .join(format!("{}.json", candidate.id))
                .exists()
        );

        candidate.schedule = ScheduleSpec::at("2026-11-07T09:30:00Z");
        store.save_job(&candidate).expect("create valid job");
        let mut update = store.get_job(&candidate.id).expect("get").expect("saved");
        update.schedule = ScheduleSpec::at(*timestamp);
        let version = update.version;
        let error = store
            .compare_and_swap_job(version, &update)
            .expect_err("invalid schedule update");
        assert!(error.to_string().contains(timestamp), "{error}");
        let unchanged = store.get_job(&candidate.id).expect("get").expect("saved");
        assert_eq!(unchanged.version, version);
        assert_eq!(unchanged.schedule, ScheduleSpec::at("2026-11-07T09:30:00Z"));
    }
}

#[test]
fn legacy_invalid_one_shot_can_be_disabled_and_corrected() {
    let store = MemoryCronStore::new();
    let mut legacy = CronJob::new(
        "legacy-invalid",
        "do work",
        ScheduleSpec::at("2026-11-07T09:30:00.garbageZ"),
    );
    store.insert_legacy_job(&legacy);

    legacy.enabled = false;
    store.save_job(&legacy).expect("disable legacy task");
    let disabled = store.get_job(&legacy.id).expect("get").expect("saved");
    assert!(!disabled.enabled);

    legacy = disabled;
    legacy.enabled = true;
    let error = store
        .save_job(&legacy)
        .expect_err("reject invalid re-enable");
    assert!(error.to_string().contains("invalid fractional seconds"));
    let still_disabled = store.get_job(&legacy.id).expect("get").expect("saved");
    assert!(!still_disabled.enabled);
    assert_eq!(still_disabled.version, legacy.version);

    legacy = still_disabled;
    legacy.schedule = ScheduleSpec::at("2099-11-08T09:30:00.123Z");
    store.save_job(&legacy).expect("correct schedule");
    legacy = store.get_job(&legacy.id).expect("get").expect("saved");
    legacy.enabled = true;
    store.save_job(&legacy).expect("re-enable corrected task");
    let corrected = store.get_job(&legacy.id).expect("get").expect("saved");
    assert!(corrected.enabled);
    assert_eq!(
        corrected.next_run_at,
        Some(super::super::time::parse_iso8601("2099-11-08T09:30:00Z").expect("expected run time"))
    );
}

#[test]
fn reenabling_valid_pending_one_shot_keeps_existing_store_behavior() {
    let store = MemoryCronStore::new();
    let slot = super::super::time::parse_iso8601("2099-11-08T09:30:00Z").expect("slot");
    let mut pending = CronJob::new(
        "pending-one-shot",
        "do work",
        ScheduleSpec::at("2099-11-08T09:30:00Z"),
    );
    pending.enabled = false;
    pending.next_run_at = Some(slot);
    pending.pending_slot = Some(slot);
    pending.pending_owner = Some(ProcessFingerprint::current());
    store.save_job(&pending).expect("save pending job");

    pending.enabled = true;
    store
        .save_job(&pending)
        .expect("re-enable valid pending schedule");
    let saved = store.get_job(&pending.id).expect("get").expect("saved");
    assert!(saved.enabled);
    assert_eq!(saved.pending_slot, None);
    assert_eq!(saved.pending_owner, None);
    assert_eq!(saved.next_run_at, Some(slot));
}

#[test]
fn file_store_delivery_is_claimed_at_most_once() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-cron-store-delivery-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let job = job("a");
    store.save_job(&job).expect("save");
    let execution = CronExecution::claimed("run-1", &job, 10, ProcessFingerprint::current(), 100);
    store.save_execution(&execution).expect("save exec");
    let first = store
        .claim_delivery("run-1", "token", 101)
        .expect("claim")
        .expect("first");
    assert_eq!(first.claim_token, "token");
    assert!(
        store
            .claim_delivery("run-1", "other", 102)
            .expect("second")
            .is_none()
    );
    assert!(
        store
            .claim_delivery("missing", "x", 103)
            .expect("missing")
            .is_none()
    );
}

#[test]
fn process_fingerprint_detects_pid_reuse_via_start_time() {
    let current = ProcessFingerprint::current();
    assert!(current.is_alive());
    if current.start_time.is_some() {
        let reused = ProcessFingerprint {
            pid: current.pid,
            start_time: current.start_time.map(|value| value + 1),
        };
        assert!(!reused.is_alive(), "different start time must be dead");
    }
    assert!(!ProcessFingerprint::for_pid(999_999_999).is_alive());
}

#[test]
fn file_store_preserves_large_pending_owner_fingerprint_for_execution_fence() {
    let root = tempfile::tempdir().unwrap();
    let store = FileCronStore::new(root.path()).unwrap();
    let owner = ProcessFingerprint {
        pid: 1234,
        start_time: Some(133_800_000_000_000_003),
    };
    let mut job = job("fingerprint");
    job.pending_slot = Some(42);
    job.pending_owner = Some(owner.clone());
    store.save_job(&job).unwrap();
    let stored = store.get_job(&job.id).unwrap().unwrap();
    assert_eq!(stored.pending_owner.as_ref(), Some(&owner));
    let wrong_owner = ProcessFingerprint {
        start_time: Some(133_800_000_000_000_004),
        ..owner.clone()
    };
    let wrong = CronExecution::claimed("wrong", &stored, 42, wrong_owner, 42);
    assert!(!store.start_execution_if_current(&stored, &wrong).unwrap());
    let execution = CronExecution::claimed("run", &stored, 42, owner, 42);
    assert!(
        store
            .start_execution_if_current(&stored, &execution)
            .unwrap()
    );
}

#[test]
fn script_paths_cannot_escape_managed_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("scripts");
    #[cfg(unix)]
    crate::cron::security_fs::ensure_private_directory(&dir.join("nested")).expect("nested");
    #[cfg(not(unix))]
    fs::create_dir_all(dir.join("nested")).expect("nested");
    crate::cron::security_fs::write_test_script(&dir.join("run.sh"), "#!/bin/sh\n").expect("write");
    let resolved = resolve_script_path(&dir, "run.sh").expect("valid");
    assert!(resolved.starts_with(fs::canonicalize(&dir).expect("canonical")));
    assert_eq!(
        resolve_script_path(&dir, "nested/missing.sh").expect("lexical"),
        fs::canonicalize(&dir)
            .expect("canonical script directory")
            .join("nested")
            .join("missing.sh")
    );
    assert!(resolve_script_path(&dir, "../escape.sh").is_err());
    assert!(resolve_script_path(&dir, "/etc/passwd").is_err());
}

#[test]
fn job_validation_rejects_bad_ids_and_relative_workdirs() {
    let mut job = job("a/b");
    assert!(job.validate(None).is_err());
    job.id = "a".to_string();
    job.prompt = "  ".to_string();
    assert!(job.validate(None).is_err());
    job.prompt = "work".to_string();
    job.workdir = Some("relative".to_string());
    assert!(job.validate(None).is_err());
    job.workdir = Some(std::env::temp_dir().to_string_lossy().into_owned());
    for source in [
        "/etc/passwd",
        "../../auth.json",
        "C:\\private.jsonl",
        "nested/session.jsonl",
    ] {
        job.context_from = vec![source.to_owned()];
        assert!(
            matches!(job.validate(None), Err(CronError::InvalidJob(_))),
            "{source}"
        );
    }
    job.context_from = vec!["session-123".into(), "managed-session.jsonl".into()];
    assert!(job.validate(None).is_ok());
}

fn parse_job(json: &str) -> CronJob {
    let value = kiana_json::parse(json).expect("json");
    serde_json::from_value(value).expect("cron job")
}

#[test]
fn legacy_job_and_execution_json_default_new_fields() {
    let legacy = parse_job(r#"{"id":"old","prompt":"p","schedule":{"duration":"10m"}}"#);
    assert!(legacy.enabled);
    assert_eq!(legacy.timezone, "UTC");
    assert_eq!(legacy.deadline, None);
    assert_eq!(legacy.max_runs, None);
    assert_eq!(legacy.run_count, 0);
    assert_eq!(legacy.consecutive_failures, 0);
    assert_eq!(legacy.status, CronJobStatus::Active);
    assert_eq!(legacy.status_reason, None);
    assert_eq!(legacy.last_error, None);
    assert!(!legacy.stop_notified);

    let execution: CronExecution = serde_json::from_value(
        kiana_json::parse(
            r#"{"id":"old-run","jobId":"old","slot":10,"status":"completed","owner":{"pid":1},"claimedAt":10}"#,
        )
        .expect("json"),
    )
    .expect("cron execution");
    assert_eq!(execution.status, ExecutionStatus::Completed);
    assert_eq!(execution.outcome, None);
    assert_eq!(execution.reason, None);
}

#[test]
fn deadline_accepts_seconds_and_iso8601_and_max_runs_must_be_positive() {
    let seconds =
        parse_job(r#"{"id":"a","prompt":"p","schedule":{"duration":"10m"},"deadline":1700000000}"#);
    assert_eq!(seconds.deadline, Some(1_700_000_000));

    let text = parse_job(
        r#"{"id":"b","prompt":"p","schedule":{"duration":"10m"},"deadline":"2026-12-31T00:00:00Z"}"#,
    );
    assert_eq!(
        text.deadline,
        Some(super::super::time::parse_iso8601("2026-12-31T00:00:00Z").expect("time"))
    );

    let mut zero = job("zero");
    zero.max_runs = Some(0);
    let error = zero.validate(None).expect_err("max_runs=0 must fail");
    assert!(
        matches!(&error, CronError::InvalidJob(message) if message.contains("max_runs")),
        "{error:?}"
    );
}

#[test]
fn job_state_fields_round_trip_through_json() {
    let mut job = job("stateful");
    job.deadline = Some(1_700_000_000);
    job.max_runs = Some(5);
    job.run_count = 2;
    job.consecutive_failures = 1;
    job.status = CronJobStatus::Paused;
    job.status_reason = Some(CronJobReason::ConsecutiveFailures);
    job.last_error = Some("boom".to_string());
    job.stop_notified = true;
    let value = serde_json::to_value(&job).expect("serialize");
    let restored: CronJob = serde_json::from_value(value).expect("deserialize");
    assert_eq!(restored, job);
}

fn assert_declined_update_is_discarded(store: &impl CronStore) {
    let job = job("discard");
    let execution =
        CronExecution::claimed("discard-run", &job, 1, ProcessFingerprint::current(), 1);
    store.save_execution(&execution).expect("save");
    let result: Option<()> = store
        .update_execution(&execution.id, |current| {
            current.status = ExecutionStatus::Cancelled;
            None
        })
        .expect("update");
    assert!(result.is_none());
    assert_eq!(
        store.get_execution(&execution.id).expect("get"),
        Some(execution)
    );
}

#[test]
fn declined_execution_update_is_discarded_by_both_stores() {
    assert_declined_update_is_discarded(&MemoryCronStore::new());
    let dir = tempfile::tempdir().expect("tempdir");
    assert_declined_update_is_discarded(&FileCronStore::new(dir.path()).expect("file store"));
}

#[test]
fn first_save_and_reenable_persist_a_fresh_schedule_and_reject_stale_versions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first = FileCronStore::new(dir.path()).expect("first");
    let second = FileCronStore::new(dir.path()).expect("second");
    let mut created = job("first-slot");
    created.enabled = false;
    first.save_job(&created).expect("save disabled");
    let stale = second.get_job(&created.id).expect("get").expect("exists");
    let mut enabled = stale.clone();
    enabled.enabled = true;
    let before = now_secs();
    first.save_job(&enabled).expect("enable");
    let after = now_secs();
    let saved = second.get_job(&created.id).expect("get").expect("exists");
    assert_eq!(saved.version, stale.version + 1);
    assert!(
        saved
            .next_run_at
            .is_some_and(|next| next >= before + 3600 && next <= after + 3600)
    );
    assert!(second.save_job(&stale).is_err());
    assert_eq!(first.get_job(&created.id).expect("get"), Some(saved));
}

#[test]
fn first_save_initializes_new_enabled_job_without_replacing_explicit_slot() {
    let store = MemoryCronStore::new();
    let created = job("new");
    let before = now_secs();
    store.save_job(&created).expect("save");
    let after = now_secs();
    let saved = store.get_job("new").expect("get").expect("exists");
    assert!(
        saved
            .next_run_at
            .is_some_and(|next| next >= before + 3600 && next <= after + 3600)
    );
    let mut explicit = job("explicit");
    explicit.next_run_at = Some(42);
    store.save_job(&explicit).expect("save explicit");
    assert_eq!(
        store
            .get_job("explicit")
            .expect("get")
            .expect("exists")
            .next_run_at,
        Some(42)
    );
}

#[test]
fn cas_reenable_recomputes_from_enable_time_and_rejects_stale_writer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first = FileCronStore::new(dir.path()).expect("first");
    let second = FileCronStore::new(dir.path()).expect("second");
    let mut paused = CronJob::new("paused", "prompt", ScheduleSpec::cron("0 9 * * 1-5"));
    paused.enabled = false;
    paused.next_run_at =
        Some(super::super::time::parse_iso8601("2026-11-06T09:00:00Z").expect("old"));
    first.save_job_at(&paused, 0).expect("save");
    let stale = second.get_job("paused").expect("get").expect("exists");
    let mut resumed = stale.clone();
    resumed.enabled = true;
    let enabled_at =
        super::super::time::parse_iso8601("2026-11-09T09:00:10Z").expect("enable time");
    assert!(
        first
            .compare_and_swap_job_at(stale.version, &resumed, enabled_at)
            .expect("enable")
    );
    let saved = second.get_job("paused").expect("get").expect("exists");
    assert_eq!(
        saved.next_run_at,
        Some(super::super::time::parse_iso8601("2026-11-10T09:00:00Z").expect("next"))
    );
    assert!(
        !second
            .compare_and_swap_job_at(stale.version, &stale, enabled_at)
            .expect("stale")
    );
    assert_eq!(first.get_job("paused").expect("get"), Some(saved));
}

#[test]
fn confirmed_legacy_local_rebuilds_only_reviewed_version_and_preserves_ledger() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut legacy = CronJob::new("legacy", "prompt", ScheduleSpec::cron("30 7 * * 1"));
    legacy.timezone = "Local".into();
    legacy.next_run_at = Some(100);
    store.save_job_at(&legacy, 0).expect("save");
    let mut completed =
        CronExecution::claimed("done", &legacy, 50, ProcessFingerprint::current(), 50);
    completed.status = ExecutionStatus::Completed;
    let mut missed =
        CronExecution::claimed("missed", &legacy, 20, ProcessFingerprint::current(), 20);
    missed.status = ExecutionStatus::Missed;
    store.save_execution(&completed).expect("save completed");
    store.save_execution(&missed).expect("save missed");
    let reviewed = store.get_job("legacy").expect("get").expect("job");
    let mut changed = reviewed.clone();
    changed.prompt = "changed after review".into();
    assert!(
        store
            .compare_and_swap_job(reviewed.version, &changed)
            .expect("edit")
    );
    assert!(
        !store
            .confirm_legacy_local_schedule("legacy", reviewed.version)
            .expect("stale")
    );
    let current = store.get_job("legacy").expect("get").expect("job");
    assert_eq!(current.next_run_at, Some(100));
    let before = now_secs();
    assert!(
        store
            .confirm_legacy_local_schedule("legacy", current.version)
            .expect("confirm")
    );
    let restored = store.get_job("legacy").expect("get").expect("job");
    assert!(restored.next_run_at.expect("next") > before);
    assert_eq!(
        restored
            .local_schedule
            .as_ref()
            .map(|snapshot| snapshot.version),
        Some(1)
    );
    assert_eq!(store.get_execution("done").expect("get"), Some(completed));
    assert_eq!(store.get_execution("missed").expect("get"), Some(missed));
    assert!(
        store
            .confirm_legacy_local_schedule("legacy", restored.version)
            .is_err()
    );
}

#[test]
fn confirmed_legacy_local_rejects_pending_and_active_execution() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut pending = CronJob::new("pending", "prompt", ScheduleSpec::cron("30 7 * * 1"));
    pending.timezone = "Local".into();
    pending.next_run_at = Some(100);
    pending.pending_slot = Some(50);
    store.save_job_at(&pending, 0).expect("save pending");
    let pending = store.get_job("pending").expect("get").expect("pending");
    assert_eq!(pending.pending_slot, Some(50));
    assert!(
        store
            .confirm_legacy_local_schedule("pending", pending.version)
            .is_err()
    );
    assert_eq!(store.get_job("pending").expect("get"), Some(pending));
    let mut active = CronJob::new("active", "prompt", ScheduleSpec::cron("30 7 * * 1"));
    active.timezone = "Local".into();
    active.next_run_at = Some(100);
    store.save_job_at(&active, 0).expect("save active");
    let active = store.get_job("active").expect("get").expect("active");
    let execution =
        CronExecution::claimed("running", &active, 50, ProcessFingerprint::current(), 50);
    store.save_execution(&execution).expect("save execution");
    assert!(
        store
            .confirm_legacy_local_schedule("active", active.version)
            .is_err()
    );
    assert_eq!(store.get_job("active").expect("get"), Some(active));
    assert_eq!(
        store.get_execution("running").expect("get"),
        Some(execution)
    );
}

#[test]
fn schedule_history_reopens_and_rejects_conflict() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-cron-history-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut job = CronJob::new("daily", "work", ScheduleSpec::cron("0 9 * * 1-5"));
    store.save_job_at(&job, 1_700_000_000).expect("initial");
    job = store.get_job("daily").expect("read").expect("job");
    job.enabled = false;
    assert!(
        store
            .compare_and_swap_job_at(0, &job, 1_700_000_001)
            .expect("pause")
    );
    let mut stale = job.clone();
    stale.schedule = ScheduleSpec::cron("0 10 * * 1-5");
    assert!(
        !store
            .compare_and_swap_job_at(0, &stale, 1_700_000_002)
            .expect("conflict")
    );
    drop(store);
    let reopened = FileCronStore::new(dir.path()).expect("reopen");
    let history = reopened
        .get_job("daily")
        .expect("read")
        .expect("job")
        .schedule_history
        .expect("history");
    assert_eq!(history.revisions.len(), 2);
    assert!(history.revisions[0].enabled);
    assert!(!history.revisions[1].enabled);
    assert_eq!(history.revisions[1].job_version, 1);
}

#[test]
fn schedule_history_reports_the_rule_that_applied_before_edit() {
    const MONDAY: i64 = 1_699_833_600;
    const SATURDAY: i64 = MONDAY + 5 * 86_400;
    for (expression, enabled, expected_hour, expected_count) in [
        ("0 9 * * 1-5", false, 9, 0),
        ("0 9 * * 1-5", true, 9, 5),
        ("0 10 * * 1-5", true, 10, 5),
    ] {
        let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-history-week-");
        let store = FileCronStore::new(dir.path()).expect("store");
        let mut job = CronJob::new("daily", "work", ScheduleSpec::cron(expression));
        job.enabled = enabled;
        store.save_job_at(&job, MONDAY - 1).expect("save");
        let mut edited = store.get_job("daily").expect("get").expect("job");
        edited.enabled = true;
        edited.schedule = ScheduleSpec::cron("0 10 * * 1-5");
        assert!(
            store
                .compare_and_swap_job_at(0, &edited, SATURDAY)
                .expect("update")
        );
        drop(store);
        let (job, executions) =
            FileCronStore::read_history_snapshot(dir.path(), "daily").expect("snapshot");
        let job = job.expect("job");
        let before = serde_json::to_value(&job).expect("serialize");
        let intervals =
            query_history(&job, &executions, MONDAY, SATURDAY, 2_000_000_000).expect("query");
        assert_eq!(intervals.len(), 1);
        assert!(intervals[0].reliable);
        assert_eq!(intervals[0].slots.len(), expected_count);
        for (slot, records) in &intervals[0].slots {
            assert_eq!((slot - MONDAY) % 86_400, expected_hour * 3600);
            assert!(records.is_empty(), "absence is not an explanation");
        }
        assert_eq!(before, serde_json::to_value(&job).expect("unchanged"));
    }
}

#[test]
fn schedule_history_marks_legacy_local_and_clock_regression_unknown() {
    let mut legacy = job("legacy");
    assert!(!query_history(&legacy, &[], 1, 100, 100).expect("legacy")[0].reliable);
    legacy.timezone = "Local".into();
    let created = prepare_saved_job(&legacy, None, 10).expect("create");
    assert!(!query_history(&created, &[], 10, 20, 20).expect("local")[0].reliable);
    let mut modified = created.clone();
    modified.timezone = "UTC".into();
    let mut rolled_back = prepare_saved_job(&modified, Some(&created), 5).expect("update");
    assert!(history::confirm_revisions(&mut rolled_back, 5));
    let segments = query_history(&rolled_back, &[], 5, 15, 15).expect("query");
    assert!(!segments[0].reliable);
    assert_eq!(segments[0].end, 10);
    assert!(!segments[1].reliable);
    assert!(segments[2].reliable);
}

#[test]
fn unconfirmed_commit_stays_unknown_after_reopen_and_recovers_on_next_write() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-history-confirm-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let original = CronJob::new("daily", "work", ScheduleSpec::cron("0 9 * * 1-5"));
    let committed = prepare_saved_job(&original, None, 10).expect("first phase");
    assert_eq!(
        committed
            .schedule_history
            .as_ref()
            .expect("history")
            .revisions[0]
            .confirmed_at,
        None
    );
    let records =
        kiana_core::storage::record_store::JsonRecordStore::new(dir.path()).expect("records");
    records
        .put("jobs", "daily", &committed)
        .expect("simulate commit before confirmation fails");
    drop(store);
    let reopened = FileCronStore::new(dir.path()).expect("reopen");
    let loaded = reopened.get_job("daily").expect("read").expect("job");
    assert!(!query_history(&loaded, &[], 10, 25, 25).expect("query")[0].reliable);
    assert!(
        reopened
            .compare_and_swap_job_at(0, &loaded, 20)
            .expect("next write")
    );
    let recovered = reopened.get_job("daily").expect("read").expect("job");
    let segments = query_history(&recovered, &[], 10, 25, 25).expect("query");
    assert_eq!(
        (segments[0].start, segments[0].end, segments[0].reliable),
        (10, 21, false)
    );
    assert_eq!(
        (segments[1].start, segments[1].end, segments[1].reliable),
        (21, 25, true)
    );
}

#[test]
fn missing_revision_is_unknown_and_cannot_be_silently_overwritten() {
    let mut job = job("missing-history");
    let mut created = prepare_saved_job(&job, None, 10).expect("create");
    assert!(history::confirm_revisions(&mut created, 10));
    job = created.clone();
    job.enabled = false;
    let mut updated = prepare_saved_job(&job, Some(&created), 20).expect("update");
    let history = updated.schedule_history.as_mut().expect("history");
    history.revisions.remove(0);
    let result = query_history(&updated, &[], 10, 30, 30).expect("query");
    assert_eq!(result.len(), 1);
    assert!(!result[0].reliable);
    assert!(prepare_saved_job(&updated, Some(&updated), 30).is_none());
}

#[test]
fn changed_current_job_invalidates_retained_history_until_new_write() {
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-history-external-");
    let store = FileCronStore::new(dir.path()).expect("store");
    let original = CronJob::new("daily", "work", ScheduleSpec::cron("0 9 * * 1-5"));
    store.save_job_at(&original, 10).expect("save");
    let mut external = store.get_job("daily").expect("read").expect("job");
    let mut version_only = external.clone();
    version_only.version += 1;
    assert!(!query_history(&version_only, &[], 10, 40, 40).expect("version mismatch")[0].reliable);
    external.schedule = ScheduleSpec::cron("0 10 * * 1-5");
    let records =
        kiana_core::storage::record_store::JsonRecordStore::new(dir.path()).expect("records");
    records
        .put("jobs", "daily", &external)
        .expect("external writer preserves history");
    drop(store);
    let reopened = FileCronStore::new(dir.path()).expect("reopen");
    let changed = reopened.get_job("daily").expect("read").expect("job");
    assert!(!query_history(&changed, &[], 10, 40, 40).expect("query")[0].reliable);
    assert!(
        reopened
            .compare_and_swap_job_at(0, &changed, 30)
            .expect("next write")
    );
    let recovered = reopened.get_job("daily").expect("read").expect("job");
    let segments = query_history(&recovered, &[], 10, 40, 40).expect("query");
    assert!(!segments[0].reliable);
    assert_eq!(segments[0].end, 30);
    assert!(!segments[1].reliable);
    assert_eq!(segments[1].end, 31);
    assert!(segments[2].reliable);
}

#[test]
fn frequent_next_slots_are_bounded_and_reopen_reports_old_coverage_unknown() {
    let mut original = job("frequent");
    original.next_run_at = Some(10);
    let mut saved = prepare_saved_job(&original, None, 1).expect("create");
    assert!(history::confirm_revisions(&mut saved, 1));
    let history = saved.schedule_history.as_mut().expect("history");
    let template = history.revisions[0].clone();
    history.revisions = (0..history::MAX_HISTORY_REVISIONS)
        .map(|i| {
            let mut revision = template.clone();
            revision.sequence = i as u64;
            revision.effective_at = i as i64 + 1;
            revision.confirmed_at = Some(revision.effective_at);
            revision
        })
        .collect();
    history.next_sequence = history::MAX_HISTORY_REVISIONS as u64;
    history.last_observed_at = Some(history::MAX_HISTORY_REVISIONS as i64);
    let store = MemoryCronStore::new();
    store.insert_legacy_job(&saved);
    for i in 0..64 {
        let mut next = store.get_job("frequent").expect("read").expect("job");
        next.next_run_at = Some(100 + i);
        assert!(
            store
                .compare_and_swap_job(next.version, &next)
                .expect("tick")
        );
    }
    let retained = store.get_job("frequent").expect("read").expect("job");
    let history = retained.schedule_history.as_ref().expect("history");
    assert_eq!(history.revisions.len(), history::MAX_HISTORY_REVISIONS);
    assert_eq!(history.base_sequence, 64);
    assert_eq!(history.revisions[0].effective_at, 65);
    let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-history-bound-");
    let file_store = FileCronStore::new(dir.path()).expect("file store");
    let records =
        kiana_core::storage::record_store::JsonRecordStore::new(dir.path()).expect("records");
    records
        .put("jobs", "frequent", &retained)
        .expect("persist retained job");
    drop(file_store);
    let reopened = FileCronStore::new(dir.path()).expect("reopen");
    let loaded = reopened.get_job("frequent").expect("read").expect("job");
    let intervals = query_history(&loaded, &[], 1, 65, now_secs()).expect("query");
    assert_eq!(intervals.len(), 1);
    assert!(!intervals[0].reliable);
}

#[test]
fn explicit_grid_policy_anchors_future_and_rejects_stale_pending_or_relative() {
    let store = MemoryCronStore::new();
    let old = parse_job(
        r#"{"id":"old-grid","prompt":"p","schedule":{"cron":"0 9 * * *"},"nextRunAt":100}"#,
    );
    store.insert_legacy_job(&old);
    let now = super::super::time::parse_iso8601("2026-11-03T10:00:00Z").unwrap();
    assert!(
        super::catch_up::configure(
            &store,
            "old-grid",
            old.version,
            CatchUpMode::Skip,
            None,
            now
        )
        .unwrap()
    );
    let configured = store.get_job("old-grid").unwrap().unwrap();
    let expected = super::super::time::parse_iso8601("2026-11-04T09:00:00Z").unwrap();
    assert_eq!(configured.next_run_at, Some(expected));
    assert_eq!(
        configured.catch_up.as_ref().unwrap().next_original,
        Some(expected)
    );
    assert!(
        !super::catch_up::configure(
            &store,
            "old-grid",
            old.version,
            CatchUpMode::Skip,
            None,
            now
        )
        .unwrap()
    );
    let mut pending = configured.clone();
    pending.pending_slot = pending.next_run_at;
    store.insert_legacy_job(&pending);
    assert!(
        super::catch_up::configure(
            &store,
            "old-grid",
            pending.version,
            CatchUpMode::Skip,
            None,
            now
        )
        .is_err()
    );
    let relative = job("relative");
    store.insert_legacy_job(&relative);
    assert!(
        super::catch_up::configure(
            &store,
            "relative",
            relative.version,
            CatchUpMode::Skip,
            None,
            now
        )
        .is_err()
    );
}

#[test]
fn unknown_grid_format_is_not_rewritten_on_reschedule_or_reenable() {
    let store = MemoryCronStore::new();
    let mut task = job("future-policy");
    task.schedule = ScheduleSpec::cron("0 9 * * *");
    task.next_run_at = Some(123);
    task.catch_up = Some(CatchUpV1 {
        version: 2,
        schedule: task.schedule.clone(),
        timezone: task.timezone.clone(),
        mode: CatchUpMode::Skip,
        reason: None,
        next_original: Some(123),
        pending_original: None,
        pending_catch_up: false,
        extra: Default::default(),
    });
    store.insert_legacy_job(&task);
    let mut changed = task.clone();
    changed.schedule = ScheduleSpec::cron("0 10 * * *");
    assert!(!store.compare_and_swap_job(task.version, &changed).unwrap());
    assert_eq!(store.get_job(&task.id).unwrap().unwrap(), task);
    let mut disabled = task.clone();
    disabled.enabled = false;
    assert!(store.compare_and_swap_job(task.version, &disabled).unwrap());
    let disabled = store.get_job(&task.id).unwrap().unwrap();
    let mut enabled = disabled.clone();
    enabled.enabled = true;
    assert!(
        !store
            .compare_and_swap_job(disabled.version, &enabled)
            .unwrap()
    );
    assert_eq!(store.get_job(&task.id).unwrap().unwrap(), disabled);
}

#[test]
fn disabling_unknown_grid_format_preserves_mode_and_extra_fields_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileCronStore::new(dir.path()).unwrap();
    let path = dir.path().join("jobs/future.json");
    std::fs::write(&path, r#"{"id":"future","prompt":"p","schedule":{"cron":"0 9 * * *"},"nextRunAt":123,"catchUp":{"version":2,"schedule":{"cron":"0 9 * * *"},"timezone":"UTC","mode":"future-mode","nextOriginal":123,"pendingOriginal":null,"futureField":{"value":42}}}"#).unwrap();
    let mut task = store.get_job("future").unwrap().unwrap();
    task.enabled = false;
    assert!(store.compare_and_swap_job(task.version, &task).unwrap());
    let value = kiana_json::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(value["catchUp"]["mode"], "future-mode");
    assert_eq!(value["catchUp"]["futureField"]["value"], 42);
    let reopened = FileCronStore::new(dir.path())
        .unwrap()
        .get_job("future")
        .unwrap()
        .unwrap();
    assert!(!reopened.enabled);
    assert!(
        matches!(reopened.catch_up.unwrap().mode, CatchUpMode::Unknown(ref name) if name == "future-mode")
    );
}

#[test]
fn changing_grid_to_relative_or_one_shot_clears_grid_policy() {
    for schedule in [
        ScheduleSpec::duration("1h"),
        ScheduleSpec::at("2099-01-01T09:00:00Z"),
    ] {
        let store = MemoryCronStore::new();
        let mut task = job("grid-to-other");
        task.schedule = ScheduleSpec::cron("0 9 * * *");
        task.next_run_at = Some(123);
        task.catch_up = Some(CatchUpV1 {
            version: 1,
            schedule: task.schedule.clone(),
            timezone: task.timezone.clone(),
            mode: CatchUpMode::Skip,
            reason: None,
            next_original: Some(123),
            pending_original: None,
            pending_catch_up: false,
            extra: Default::default(),
        });
        store.insert_legacy_job(&task);
        let mut changed = task.clone();
        changed.schedule = schedule.clone();
        assert!(store.compare_and_swap_job(task.version, &changed).unwrap());
        let saved = store.get_job(&task.id).unwrap().unwrap();
        assert_eq!(saved.schedule, schedule);
        assert!(saved.catch_up.is_none());
        assert!(saved.next_run_at.is_some());
    }
}

#[test]
fn context_evidence_is_optional_for_legacy_and_preserves_future_versions() {
    let execution =
        CronExecution::claimed("run", &job("daily"), 42, ProcessFingerprint::current(), 42);
    let mut legacy = serde_json::to_value(&execution).unwrap();
    assert!(legacy.get("contextEvidence").is_none());
    let restored: CronExecution = serde_json::from_value(legacy.clone()).unwrap();
    assert!(restored.context_evidence.is_none());
    legacy["contextEvidence"] =
        serde_json::json!({"version": 2, "report": {"futureStatus": [1, 2]}});
    let future: CronExecution = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(future).unwrap()["contextEvidence"],
        legacy["contextEvidence"]
    );
}
