use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_policy::hooks::{
    HookAuditOutcome, HookAuditRecord, HookAuditSink, HookDecision, HookEvent, HookInput,
    HookRegistry, HookRunner, HookRunnerConfig, HookSource, HookTurnState, HooksConfig,
    PromptHookError, PromptHookExecutor, PromptHookFuture, PromptHookRequest, PromptHookResponse,
    PromptHookStatus,
};
use serde_json::{Value, json};
use tempfile::TempDir;

type Evaluate = fn() -> PromptHookFuture<'static>;

struct Executor {
    evaluate: Evaluate,
    requests: Mutex<Vec<PromptHookRequest>>,
    statuses: Mutex<Vec<Option<String>>>,
}

impl Executor {
    fn new(evaluate: Evaluate) -> Arc<Self> {
        Arc::new(Self {
            evaluate,
            requests: Mutex::default(),
            statuses: Mutex::default(),
        })
    }
}

impl PromptHookExecutor for Executor {
    fn execute(
        &self,
        request: PromptHookRequest,
    ) -> Result<(String, PromptHookFuture<'_>), PromptHookError> {
        self.requests.lock().unwrap().push(request);
        Ok(("selected-model".to_owned(), (self.evaluate)()))
    }

    fn status(&self, _event: HookEvent, status: PromptHookStatus<'_>) {
        let status = match status {
            PromptHookStatus::Started(message) => Some(message.unwrap_or_default().to_owned()),
            PromptHookStatus::Finished => None,
        };
        self.statuses.lock().unwrap().push(status);
    }
}

#[derive(Default)]
struct Audit(Mutex<Vec<HookAuditRecord>>);

impl HookAuditSink for Audit {
    fn record(&self, record: HookAuditRecord) {
        self.0.lock().unwrap().push(record);
    }
}

fn setup(temp: &TempDir, hook: Value, executor: Option<Arc<Executor>>) -> (HookRunner, Arc<Audit>) {
    setup_for_event(temp, HookEvent::PreToolUse, hook, executor)
}

fn setup_for_event(
    temp: &TempDir,
    event: HookEvent,
    hook: Value,
    executor: Option<Arc<Executor>>,
) -> (HookRunner, Arc<Audit>) {
    let config = json!({(event.as_str()): [{"hooks": [hook]}]});
    let mut registry = HookRegistry::new();
    let diagnostics = registry.add_source(HookSource::User, HooksConfig::from_value(&config), true);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let audit = Arc::new(Audit::default());
    let runner = HookRunner::new(
        registry,
        HookRunnerConfig::new(temp.path()).with_audit(audit.clone()),
    )
    .unwrap();
    if let Some(executor) = executor {
        let executor: Arc<dyn PromptHookExecutor> = executor;
        runner.set_prompt_executor(&executor);
    }
    (runner, audit)
}

fn input(temp: &TempDir, command: &str) -> HookInput {
    HookInput::new(
        HookEvent::PreToolUse,
        "session",
        temp.path().to_string_lossy(),
    )
    .with_tool_call("bash", json!({"command": command}))
}

fn response(text: &str) -> Result<PromptHookResponse, PromptHookError> {
    Ok(PromptHookResponse {
        model: "actual-model".to_owned(),
        text: text.to_owned(),
    })
}

#[tokio::test]
async fn prompt_hook_renders_arguments_and_parses_ok_false() {
    let temp = TempDir::new().unwrap();
    let deny = Executor::new(|| {
        Box::pin(async { response("```json\n{\"ok\":false,\"reason\":\"no changes\"}\n```") })
    });
    let (runner, audit) = setup(
        &temp,
        json!({
            "type": "prompt", "prompt": "Check: $ARGUMENTS\nAgain: $ARGUMENTS",
            "model": "configured-model", "if": "Bash(echo:*)", "statusMessage": "Checking", "once": true
        }),
        Some(deny.clone()),
    );
    let matched = input(&temp, "echo hello");
    let skipped = runner.run_event(&input(&temp, "pwd")).await.unwrap();
    assert!(skipped.runs.is_empty());
    for _ in 0..2 {
        let outcome = runner.run_event(&matched).await.unwrap();
        assert_eq!(outcome.decision, HookDecision::Deny);
        assert_eq!(outcome.blocking_error(), Some("no changes"));
    }
    let input_json = matched.to_json_string();
    let request = PromptHookRequest {
        prompt: format!("Check: {input_json}\nAgain: {input_json}"),
        model: Some("configured-model".to_owned()),
    };
    assert_eq!(
        deny.requests.lock().unwrap().as_slice(),
        [request.clone(), request]
    );
    assert_eq!(
        deny.statuses.lock().unwrap().as_slice(),
        [
            Some("Checking".to_owned()),
            None,
            Some("Checking".to_owned()),
            None
        ]
    );
    {
        let records = audit.0.lock().unwrap();
        assert_eq!(records.len(), 2);
        assert!(
            records
                .iter()
                .all(|record| record.handler.to_string() == "prompt:actual-model"
                    && record.outcome == HookAuditOutcome::Blocked)
        );
    }

    let allow = Executor::new(|| Box::pin(async { response(r#"{"ok":true}"#) }));
    let (runner, _) = setup(
        &temp,
        json!({"type": "prompt", "prompt": "Check", "once": true}),
        Some(allow.clone()),
    );
    assert_eq!(
        runner.run_event(&matched).await.unwrap().decision,
        HookDecision::Passthrough
    );
    assert!(runner.run_event(&matched).await.unwrap().runs.is_empty());
    assert_eq!(
        allow.requests.lock().unwrap().as_slice(),
        [PromptHookRequest {
            prompt: format!("Check\n\n{input_json}"),
            model: None,
        }]
    );
}

#[tokio::test]
async fn prompt_decision_respects_each_events_permissions_and_feedback() {
    let temp = TempDir::new().unwrap();
    let positive = Executor::new(|| Box::pin(async { response(r#"{"ok":true}"#) }));
    let negative = Executor::new(|| {
        Box::pin(async { response(r#"{"ok":false,"reason":"review suggested"}"#) })
    });
    for (event, positive_decision, negative_decision) in [
        (
            HookEvent::PermissionRequest,
            HookDecision::Allow,
            HookDecision::Deny,
        ),
        (
            HookEvent::PostToolUse,
            HookDecision::Passthrough,
            HookDecision::Passthrough,
        ),
        (
            HookEvent::SessionStart,
            HookDecision::Passthrough,
            HookDecision::Passthrough,
        ),
        (
            HookEvent::Notification,
            HookDecision::Passthrough,
            HookDecision::Passthrough,
        ),
    ] {
        let input = HookInput::new(event, "session", temp.path().to_string_lossy())
            .with_tool_call("bash", json!({"command": "echo hello"}));
        let hook = json!({"type": "prompt", "prompt": "Check"});
        let (runner, _) = setup_for_event(&temp, event, hook.clone(), Some(positive.clone()));
        let checked = runner.run_event(&input).await.unwrap();
        assert_eq!(checked.decision, positive_decision, "{event}");
        let (runner, _) = setup_for_event(&temp, event, hook, Some(negative.clone()));
        let declined = runner.run_event(&input).await.unwrap();
        assert_eq!(declined.decision, negative_decision, "{event}");
        if event.blocks_on_exit_two() {
            assert_eq!(declined.blocking_error(), Some("review suggested"));
            assert_eq!(declined.runs[0].outcome, HookAuditOutcome::Blocked);
        } else if event.feedback_on_exit_two() {
            assert_eq!(declined.model_feedback, ["review suggested"]);
        } else {
            assert!(declined.warnings[0].contains("review suggested"));
            assert_eq!(declined.runs[0].outcome, HookAuditOutcome::Warning);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn enforcing_prompt_blocks_when_evaluation_cannot_complete() {
    let temp = TempDir::new().unwrap();
    let input = input(&temp, "echo hello");
    let cases: [(Option<Evaluate>, &str); 4] = [
        (None, "no prompt hook executor"),
        (Some(|| Box::pin(pending())), "timed out"),
        (Some(|| Box::pin(async { response("{") })), "invalid JSON"),
        (
            Some(|| {
                Box::pin(async { Err(PromptHookError::Request("model unavailable".to_owned())) })
            }),
            "model unavailable",
        ),
    ];
    for (evaluate, error) in cases {
        let (runner, _) = setup(
            &temp,
            json!({"type": "prompt", "prompt": "Check", "enforcement": "enforcing", "timeout": 1}),
            evaluate.map(Executor::new),
        );
        let mut state = HookTurnState::new();
        for _ in 0..10 {
            let outcome = runner
                .run_event_with_state(&input, &mut state)
                .await
                .unwrap();
            assert_eq!(outcome.decision, HookDecision::Deny);
            assert!(outcome.blocking_error().unwrap().contains(error));
            assert!(!outcome.deny_cap_reached);
        }
    }
}

#[tokio::test]
async fn invalid_prompt_json_is_non_blocking() {
    let cases: [(Option<Evaluate>, &str); 6] = [
        (
            Some(|| Box::pin(async { response("plain text") })),
            "invalid JSON",
        ),
        (
            Some(|| Box::pin(async { response(r#"{"reason":"missing"}"#) })),
            "boolean `ok`",
        ),
        (
            Some(|| Box::pin(async { response(r#"{"ok":"true"}"#) })),
            "boolean `ok`",
        ),
        (
            Some(|| {
                Box::pin(async {
                    response("```json\n{\"ok\":true}\n```\n```json\n{\"ok\":false}\n```")
                })
            }),
            "invalid JSON",
        ),
        (
            Some(|| Box::pin(async { Err(PromptHookError::Request("provider error".to_owned())) })),
            "provider error",
        ),
        (None, "no prompt hook executor"),
    ];
    let temp = TempDir::new().unwrap();
    let input = input(&temp, "echo hello");
    for (evaluate, warning) in cases {
        let (runner, audit) = setup(
            &temp,
            json!({"type": "prompt", "prompt": "Check"}),
            evaluate.map(Executor::new),
        );
        let outcome = runner.run_event(&input).await.unwrap();
        assert_eq!(outcome.decision, HookDecision::Passthrough);
        assert!(outcome.continue_execution);
        assert_eq!(outcome.warnings.len(), 1);
        assert!(
            outcome.warnings[0].contains(warning),
            "{:?}",
            outcome.warnings
        );
        let records = audit.0.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].outcome, HookAuditOutcome::Warning);
        assert_eq!(records[0].warnings, outcome.warnings);
    }
}

#[tokio::test(start_paused = true)]
async fn prompt_hook_timeout_is_non_blocking() {
    let temp = TempDir::new().unwrap();
    let executor = Executor::new(|| Box::pin(pending()));
    let (runner, audit) = setup(
        &temp,
        json!({
            "type": "prompt", "prompt": "Check", "timeout": 1, "statusMessage": "Checking"
        }),
        Some(executor.clone()),
    );
    let input = input(&temp, "echo hello");
    let timed_out = tokio::time::timeout(Duration::from_secs(10), runner.run_event(&input))
        .await
        .unwrap()
        .unwrap();
    let cancelled = runner
        .run_event_with_async_completion(
            &input,
            &mut HookTurnState::new(),
            || tokio::time::sleep(Duration::from_millis(20)),
            |_, _| {},
        )
        .await
        .unwrap();
    assert!(timed_out.warnings[0].contains("timed out after 1s"));
    assert!(cancelled.warnings[0].contains("cancelled"));
    assert_eq!(
        executor.statuses.lock().unwrap().as_slice(),
        [
            Some("Checking".to_owned()),
            None,
            Some("Checking".to_owned()),
            None
        ]
    );
    let records = audit.0.lock().unwrap();
    assert_eq!(records.len(), 2);
    for (record, outcome) in records.iter().zip([timed_out, cancelled]) {
        assert_eq!(outcome.decision, HookDecision::Passthrough);
        assert!(outcome.continue_execution);
        assert_eq!(record.handler.to_string(), "prompt:selected-model");
        assert_eq!(record.outcome, HookAuditOutcome::Warning);
        assert_eq!(record.warnings, outcome.warnings);
    }
}
