use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kiana-cron-store-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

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
    let dir = temp_dir("persist");
    let store = FileCronStore::new(&dir).expect("store");
    let job = job("daily");
    store.save_job(&job).expect("save");
    assert_eq!(store.list_jobs().expect("list").len(), 1);

    drop(store);
    let reopened = FileCronStore::new(&dir).expect("reopen");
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
    let dir = temp_dir("safe-id");
    let store = FileCronStore::new(&dir).expect("store");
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
fn file_store_delivery_is_claimed_at_most_once() {
    let dir = temp_dir("delivery");
    let store = FileCronStore::new(&dir).expect("store");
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
