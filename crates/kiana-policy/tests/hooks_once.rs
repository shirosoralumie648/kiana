//! `once` 消费规则与 `statusMessage` 的记录传递。

use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_policy::hooks::{
    HookAuditOutcome, HookAuditRecord, HookAuditSink, HookDecision, HookEvent, HookInput,
    HookRegistry, HookRunner, HookRunnerConfig, HookSource, HooksConfig,
};
use serde_json::{Value, json};
use tempfile::TempDir;

#[derive(Default)]
struct RecordingAudit {
    records: Mutex<Vec<HookAuditRecord>>,
}

impl HookAuditSink for RecordingAudit {
    fn record(&self, record: HookAuditRecord) {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(record);
    }
}

impl RecordingAudit {
    fn snapshot(&self) -> Vec<HookAuditRecord> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

fn user_runner(hooks: &Value, config: HookRunnerConfig) -> HookRunner {
    let mut registry = HookRegistry::new();
    let diagnostics = registry.add_source(HookSource::User, HooksConfig::from_value(hooks), true);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
    HookRunner::new(registry, config).expect("runner builds")
}

fn pre_tool_input(root: &Path) -> HookInput {
    HookInput::new(HookEvent::PreToolUse, "session-1", root.to_string_lossy())
        .with_tool_call("bash", json!({"command": "ls"}))
}

#[tokio::test]
async fn once_success_removes_hook() {
    let temp = TempDir::new().unwrap();
    let hooks = json!({
        "PreToolUse": [{"hooks": [{"type": "command", "command": "exit 0", "once": true}]}]
    });
    let runner = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    let input = pre_tool_input(temp.path());

    let first = runner.run_event(&input).await.unwrap();
    assert_eq!(first.runs.len(), 1);
    assert_eq!(first.runs[0].outcome, HookAuditOutcome::Success);

    let second = runner.run_event(&input).await.unwrap();
    assert!(second.runs.is_empty());
    assert_eq!(runner.registry().len(), 1);
}

#[tokio::test]
async fn once_failure_keeps_hook() {
    let temp = TempDir::new().unwrap();
    let hooks = json!({
        "PreToolUse": [{"hooks": [{"type": "command", "command": "exit 2", "once": true}]}]
    });
    let runner = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    let input = pre_tool_input(temp.path());

    for _ in 0..2 {
        let outcome = runner.run_event(&input).await.unwrap();
        assert_eq!(outcome.runs.len(), 1);
        assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Blocked);
    }
}

#[tokio::test]
async fn once_json_deny_with_exit_zero_keeps_hook() {
    let temp = TempDir::new().unwrap();
    let input = pre_tool_input(temp.path());
    for output in [
        json!({"decision": "block"}),
        json!({"decision": "deny"}),
        json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny"}}),
    ] {
        let command = format!("printf '%s' '{output}'");
        let hooks = json!({
            "PreToolUse": [{"hooks": [{"type": "command", "command": command, "once": true}]}]
        });
        let audit = Arc::new(RecordingAudit::default());
        let config = HookRunnerConfig::new(temp.path()).with_audit(audit.clone());
        let runner = user_runner(&hooks, config);

        for _ in 0..2 {
            let outcome = runner.run_event(&input).await.unwrap();
            assert_eq!(outcome.decision, HookDecision::Deny);
            assert_eq!(outcome.runs.len(), 1);
            assert_eq!(outcome.runs[0].exit_code, Some(0));
            assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Blocked);
        }
        let records = audit.snapshot();
        assert_eq!(records.len(), 2);
        assert!(
            records
                .iter()
                .all(|record| record.outcome == HookAuditOutcome::Blocked)
        );
    }
}

#[tokio::test]
async fn once_is_not_persisted() {
    let temp = TempDir::new().unwrap();
    let hooks = json!({
        "PreToolUse": [{"hooks": [{"type": "command", "command": "exit 0", "once": true}]}]
    });
    let first = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    let input = pre_tool_input(temp.path());

    assert_eq!(first.run_event(&input).await.unwrap().runs.len(), 1);
    assert!(first.run_event(&input).await.unwrap().runs.is_empty());

    let second = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    assert_eq!(second.run_event(&input).await.unwrap().runs.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn async_once_retries_after_failure_and_consumes_after_success() {
    use std::{future::pending, time::Duration};

    use kiana_policy::hooks::HookTurnState;
    use tokio::sync::mpsc;

    let temp = TempDir::new().unwrap();
    let hooks = json!({"PreToolUse": [{"hooks": [{
        "type": "command", "async": true, "once": true, "timeout": 5,
        "command": "if [ ! -e attempted ]; then touch attempted; while [ ! -e release ]; do sleep .01; done; exit 1; fi"
    }]}]});
    let runner = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    let input = pre_tool_input(temp.path());
    let (completed, mut results) = mpsc::unbounded_channel();

    tokio::time::timeout(Duration::from_secs(10), async {
        for expected in [HookAuditOutcome::Warning, HookAuditOutcome::Success] {
            let outcome = runner
                .run_event_with_async_completion(&input, &mut HookTurnState::new(), pending, {
                    let completed = completed.clone();
                    move |record, _| completed.send(record.outcome).unwrap()
                })
                .await
                .unwrap();
            assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::AsyncStarted);
            if expected == HookAuditOutcome::Warning {
                assert!(runner.run_event(&input).await.unwrap().runs.is_empty());
                std::fs::write(temp.path().join("release"), "").unwrap();
            }
            assert_eq!(results.recv().await, Some(expected));
        }
        assert!(runner.run_event(&input).await.unwrap().runs.is_empty());
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn async_once_json_denial_does_not_consume_or_rewake() {
    use std::{future::pending, time::Duration};

    use kiana_policy::hooks::HookTurnState;
    use tokio::sync::mpsc;

    let temp = TempDir::new().unwrap();
    let hooks = json!({"PreToolUse": [{"hooks": [{
        "type": "command", "asyncRewake": true, "once": true,
        "command": r#"printf '%s' '{"decision":"block"}'"#,
    }]}]});
    let runner = user_runner(&hooks, HookRunnerConfig::new(temp.path()));
    let input = pre_tool_input(temp.path());
    let (completed, mut results) = mpsc::unbounded_channel();

    for _ in 0..2 {
        let outcome = runner
            .run_event_with_async_completion(&input, &mut HookTurnState::new(), pending, {
                let completed = completed.clone();
                move |record, key| completed.send((record.outcome, key)).unwrap()
            })
            .await
            .unwrap();
        assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::AsyncStarted);
        assert_eq!(outcome.decision, HookDecision::Passthrough);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), results.recv())
                .await
                .unwrap(),
            Some((HookAuditOutcome::Blocked, None))
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_enforcing_once_waits_and_retries_after_failure() {
    use std::time::Duration;

    let temp = TempDir::new().unwrap();
    let hooks = json!({"PreToolUse": [{"hooks": [{
        "type": "command", "enforcement": "enforcing", "once": true, "timeout": 5,
        "command": "if [ ! -e attempted ]; then touch attempted; while [ ! -e release ]; do sleep .01; done; exit 1; fi; printf '{}'"
    }]}]});
    let runner = Arc::new(user_runner(&hooks, HookRunnerConfig::new(temp.path())));
    let input = pre_tool_input(temp.path());
    let first = tokio::spawn({
        let runner = Arc::clone(&runner);
        let input = input.clone();
        async move { runner.run_event(&input).await.unwrap() }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !temp.path().join("attempted").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let second = runner.run_event(&input);
    tokio::pin!(second);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut second)
            .await
            .is_err()
    );
    std::fs::write(temp.path().join("release"), "").unwrap();
    assert_eq!(first.await.unwrap().decision, HookDecision::Deny);
    let outcome = second.await.unwrap();
    assert_eq!(outcome.decision, HookDecision::Passthrough);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::Success);
    assert!(runner.run_event(&input).await.unwrap().runs.is_empty());
}

#[tokio::test]
async fn status_message_reaches_run_and_audit_records() {
    let temp = TempDir::new().unwrap();
    let input = pre_tool_input(temp.path());
    let cases = [
        (
            json!({"type": "command", "command": "exit 0", "statusMessage": "running linters"}),
            Some("running linters"),
        ),
        (json!({"type": "command", "command": "exit 0"}), None),
    ];

    for (hook, status_message) in cases {
        let audit = Arc::new(RecordingAudit::default());
        let mut config = HookRunnerConfig::new(temp.path());
        config.audit = audit.clone();
        let hooks = json!({"PreToolUse": [{"hooks": [hook]}]});
        let runner = user_runner(&hooks, config);

        let outcome = runner.run_event(&input).await.unwrap();
        assert_eq!(outcome.runs.len(), 1);
        assert_eq!(outcome.runs[0].status_message.as_deref(), status_message);

        let records = audit.snapshot();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status_message.as_deref(), status_message);
    }
}
