use serde_json::json;

use super::{HookOutcome, HookRegistry, HookRunner, HookRunnerConfig, HookTurnState};
use crate::hooks::audit::HookAuditOutcome;
use crate::hooks::command::CappedOutput;
use crate::hooks::config::{HookHandlerConfig, HooksConfig};
use crate::hooks::event::{HookDecision, HookEvent, HookSource};
use crate::hooks::http::HttpRun;
use crate::hooks::input::HookInput;

#[test]
fn matching_one_handler_through_multiple_tool_aliases_registers_one_run() {
    for event in [
        HookEvent::PreToolUse,
        HookEvent::PostToolUse,
        HookEvent::PostToolUseFailure,
        HookEvent::PermissionDenied,
        HookEvent::PermissionRequest,
    ] {
        for matcher in ["Glob|Find", "^(Glob|Find)$"] {
            let load = HooksConfig::from_value(&json!({
                (event.as_str()): [{"matcher": matcher, "hooks": [{"command": "exit 0"}]}],
            }));
            let mut registry = HookRegistry::new();
            assert!(registry.add_source(HookSource::User, load, true).is_empty());

            let input = HookInput::new(event, "session", ".").with_tool_call("find", json!({}));
            assert_eq!(
                registry.matching_hooks(&input).len(),
                1,
                "{event}: {matcher}"
            );
        }
    }
}

#[test]
fn enforcing_http_results_preserve_the_failure_cause_and_status_message() {
    let config = HooksConfig::from_value_strict(&json!({"PreToolUse": [{"hooks": [{
        "type": "http",
        "url": "https://policy.example.com/check",
        "enforcement": "enforcing",
        "statusMessage": "Checking policy"
    }]}]}))
    .unwrap();
    let event = HookEvent::PreToolUse;
    let HookHandlerConfig::Http(hook) = &config.event_groups(event)[0].hooks[0] else {
        panic!("expected HTTP handler");
    };
    let runner = HookRunner::new(HookRegistry::new(), HookRunnerConfig::new(".")).unwrap();
    for (status, text, timed_out, expected, decision) in [
        (
            Some(204),
            "",
            false,
            HookAuditOutcome::Success,
            HookDecision::Passthrough,
        ),
        (
            Some(200),
            "{",
            false,
            HookAuditOutcome::InvalidOutput,
            HookDecision::Deny,
        ),
        (
            Some(200),
            " ",
            false,
            HookAuditOutcome::InvalidOutput,
            HookDecision::Deny,
        ),
        (
            Some(503),
            "",
            false,
            HookAuditOutcome::Warning,
            HookDecision::Deny,
        ),
        (
            None,
            "",
            true,
            HookAuditOutcome::Timeout,
            HookDecision::Deny,
        ),
    ] {
        let mut outcome = HookOutcome::new(event);
        let mut state = HookTurnState::new();
        let run = HttpRun {
            status,
            body: CappedOutput {
                text: text.to_owned(),
                total_bytes: text.len(),
                ..CappedOutput::default()
            },
            json: None,
            timed_out,
            error: None,
            warnings: Vec::new(),
            duration: Default::default(),
        };
        let record = runner.apply_http_run(
            &mut outcome,
            &mut state,
            HookSource::Policy,
            hook,
            run,
            &mut None,
            &mut None,
        );
        assert_eq!(outcome.decision, decision, "{status:?} {text:?}");
        assert_eq!(record.outcome, expected);
        assert_eq!(record.status_message.as_deref(), Some("Checking policy"));
    }
}
