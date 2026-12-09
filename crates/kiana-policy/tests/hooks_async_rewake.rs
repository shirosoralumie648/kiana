#![cfg(unix)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_policy::hooks::{
    HookAuditOutcome, HookAuditRecord, HookAuditSink, HookEvent, HookInput, HookRegistry,
    HookRunner, HookRunnerConfig, HookSource, HookTurnState, HooksConfig,
};
use serde_json::json;
use tokio::sync::{mpsc, watch};

#[derive(Default)]
struct Audit(Mutex<Vec<HookAuditRecord>>);

impl HookAuditSink for Audit {
    fn record(&self, record: HookAuditRecord) {
        self.0.lock().unwrap().push(record);
    }
}

fn runner(
    cwd: &Path,
    command: &str,
    async_rewake: bool,
    timeout: u64,
) -> (HookRunner, Arc<Audit>, HookInput) {
    let mut registry = HookRegistry::new();
    let warnings = registry.add_source(
        HookSource::User,
        HooksConfig::from_value(&json!({
            "PreToolUse": [{"hooks": [{
                "type": "command", "command": command, "async": true,
                "asyncRewake": async_rewake, "timeout": timeout,
            }]}]
        })),
        true,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let audit = Arc::new(Audit::default());
    let runner = HookRunner::new(
        registry,
        HookRunnerConfig::new(cwd).with_audit(audit.clone()),
    )
    .unwrap();
    let input = HookInput::new(HookEvent::PreToolUse, "session", cwd.to_string_lossy())
        .with_tool_call("bash", json!({"command": "true"}))
        .with_tool_use_id("call-1");
    (runner, audit, input)
}

#[tokio::test]
async fn only_rewake_exit_two_produces_a_wakeup_key() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let cwd = tempfile::tempdir().unwrap();
        for (exit, enabled, expected) in [
            (0, true, HookAuditOutcome::Success),
            (1, true, HookAuditOutcome::Warning),
            (2, false, HookAuditOutcome::Blocked),
            (2, true, HookAuditOutcome::Blocked),
        ] {
            let command = format!("while [ ! -e release ]; do sleep .01; done; printf 'blocked by lint' >&2; exit {exit}");
            let (runner, audit, input) = runner(cwd.path(), &command, enabled, 5);
            let (completed, mut results) = mpsc::unbounded_channel();
            let release = cwd.path().join("release");
            let outcome = runner
                .run_event_with_async_completion(
                    &input,
                    &mut HookTurnState::new(),
                    std::future::pending,
                    move |record, key| completed.send((record, key)).unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::AsyncStarted);
            assert!(!outcome.is_denied());
            assert!(results.try_recv().is_err());
            std::fs::write(&release, "").unwrap();

            let (record, key) = results.recv().await.unwrap();
            assert_eq!(record.outcome, expected);
            assert_eq!(record.stderr, "blocked by lint");
            if exit == 2 && enabled {
                assert_eq!(key.unwrap().0.as_deref(), Some("call-1"));
            } else {
                assert!(key.is_none());
            }
            assert_eq!(audit.0.lock().unwrap().last().unwrap().outcome, expected);
            std::fs::remove_file(release).unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn timeout_does_not_wake() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let cwd = tempfile::tempdir().unwrap();
        let (runner, audit, input) = runner(cwd.path(), "exec sleep 30", true, 1);
        let (completed, mut results) = mpsc::unbounded_channel();
        runner
            .run_event_with_async_completion(
                &input,
                &mut HookTurnState::new(),
                std::future::pending,
                move |record, key| completed.send((record, key)).unwrap(),
            )
            .await
            .unwrap();
        let (record, key) = results.recv().await.unwrap();
        assert_eq!(record.outcome, HookAuditOutcome::Timeout);
        assert!(key.is_none());
        assert!(record.warnings[0].contains("timed out"));
        let records = audit.0.lock().unwrap();
        assert_eq!(records[1].outcome, HookAuditOutcome::Timeout);
        assert_eq!(records[1].warnings, record.warnings);
    })
    .await
    .unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shutdown_kills_process_group() {
    tokio::time::timeout(Duration::from_secs(10), async {
        for exit_path in ["drop", "cancel", "shutdown"] {
            let cwd = tempfile::tempdir().unwrap();
            let command =
                "sleep 30 & printf '%s %s\n' \"$$\" \"$!\" > pids.tmp; mv pids.tmp pids; wait";
            let (runner, _audit, input) = runner(cwd.path(), command, true, 5);
            let (completed, mut results) = mpsc::unbounded_channel();
            let (cancel, cancelled) = watch::channel(());
            runner
                .run_event_with_async_completion(
                    &input,
                    &mut HookTurnState::new(),
                    move || {
                        let mut cancelled = cancelled.clone();
                        async move {
                            let _ = cancelled.changed().await;
                        }
                    },
                    move |_, key| completed.send(key).unwrap(),
                )
                .await
                .unwrap();
            let pid_file = cwd.path().join("pids");
            let pids = loop {
                if let Ok(pids) = std::fs::read_to_string(&pid_file) {
                    break pids;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            let mut pids = pids.split_whitespace();
            let shell = format!("/proc/{}", pids.next().unwrap());
            let child = format!("/proc/{}/stat", pids.next().unwrap());
            let runner = match exit_path {
                "drop" => {
                    drop(runner);
                    None
                }
                "cancel" => {
                    cancel.send(()).unwrap();
                    Some(runner)
                }
                _ => {
                    tokio::join!(runner.shutdown(), runner.shutdown());
                    Some(runner)
                }
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                while Path::new(&shell).exists()
                    || std::fs::read_to_string(&child).is_ok_and(|stat| {
                        stat.rsplit_once(") ")
                            .is_some_and(|(_, rest)| !rest.starts_with("Z "))
                    })
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("hook process group was still running after shutdown");
            assert!(results.recv().await.is_none());
            drop(runner);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn async_concurrency_and_pending_queue_are_bounded() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let cwd = tempfile::tempdir().unwrap();
        let (runner, _audit, input) =
            runner(cwd.path(), r#": > "started-$$"; exec sleep 30"#, false, 30);
        let started_jobs = || {
            std::fs::read_dir(cwd.path())
                .unwrap()
                .map(Result::unwrap)
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("started-"))
                .count()
        };
        for _ in 0..8 {
            let outcome = runner.run_event(&input).await.unwrap();
            assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::AsyncStarted);
        }
        while started_jobs() < 8 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..32 {
            let outcome = runner.run_event(&input).await.unwrap();
            assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::AsyncStarted);
        }
        let overflow = runner.run_event(&input).await.unwrap();
        assert_eq!(overflow.runs[0].outcome, HookAuditOutcome::Warning);
        assert!(overflow.warnings[0].contains("queue is full"));
        runner.shutdown().await;
        assert_eq!(started_jobs(), 8);

        let after_shutdown = runner.run_event(&input).await.unwrap();
        assert_eq!(after_shutdown.runs[0].outcome, HookAuditOutcome::Warning);
        assert!(after_shutdown.warnings[0].contains("is shut down"));
    })
    .await
    .unwrap();
}
