#![cfg(unix)]

use std::path::Path;

use kiana_policy::hooks::{
    HookAuditOutcome, HookDecision, HookEvent, HookInput, HookRegistry, HookRunner,
    HookRunnerConfig, HookSource, HookTurnState, HooksConfig, POLICY_SETTINGS_SOURCE,
};
use serde_json::{Value, json};
use tempfile::TempDir;

fn add_hooks(registry: &mut HookRegistry, source: HookSource, hooks: Value) {
    let diagnostics = registry.add_source(source, HooksConfig::from_value(&hooks), true);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

fn input_for_tool(root: &Path, tool: &str) -> HookInput {
    HookInput::new(HookEvent::PreToolUse, "enforcement", root.to_string_lossy())
        .with_tool_call(tool, json!({}))
}

fn enforcement_runner(root: &Path, source: HookSource, hook: Value) -> HookRunner {
    let mut registry = HookRegistry::new();
    add_hooks(
        &mut registry,
        source,
        json!({"PreToolUse": [{"hooks": [hook]}]}),
    );
    let mut config = HookRunnerConfig::new(root);
    config.max_denies_per_turn = 1;
    HookRunner::new(registry, config).unwrap()
}

#[tokio::test]
async fn managed_and_policy_denials_do_not_consume_or_follow_advisory_budget() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut registry = HookRegistry::new();
    for (source, tool) in [
        (HookSource::Managed, "write"),
        (HookSource::Policy, "edit"),
        (HookSource::User, "read"),
    ] {
        add_hooks(
            &mut registry,
            source,
            json!({"PreToolUse": [{"matcher": tool, "hooks": [{"command": "exit 2"}]}]}),
        );
    }
    let mut config = HookRunnerConfig::new(root);
    config.max_denies_per_turn = 1;
    let runner = HookRunner::new(registry, config).unwrap();
    let mut state = HookTurnState::at_depth(0);

    for (tool, expected, deny_count) in [
        ("write", HookDecision::Deny, 0),
        ("edit", HookDecision::Deny, 0),
        ("read", HookDecision::Deny, 1),
        ("read", HookDecision::Ask, 1),
        ("write", HookDecision::Deny, 1),
        ("write", HookDecision::Deny, 1),
        ("edit", HookDecision::Deny, 1),
        ("edit", HookDecision::Deny, 1),
    ] {
        let outcome = runner
            .run_event_with_state(&input_for_tool(root, tool), &mut state)
            .await
            .unwrap();
        assert_eq!(outcome.decision, expected, "{tool}: {outcome:?}");
        assert_eq!(outcome.deny_cap_reached, expected == HookDecision::Ask);
        assert_eq!(state.deny_count, deny_count);
    }
}

#[tokio::test]
async fn enforcing_command_failures_deny_at_the_advisory_cap() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut state = HookTurnState::at_depth(0);
    state.deny_count = 1;
    for (command, timeout, expected) in [
        ("exit 7", 3.0, HookAuditOutcome::Warning),
        ("kill -TERM \"$$\"", 3.0, HookAuditOutcome::Warning),
        ("exec sleep 5", 0.15, HookAuditOutcome::Timeout),
        ("printf '%s' '{'", 3.0, HookAuditOutcome::InvalidOutput),
        (
            r#"printf '{"systemMessage":"\377"}'"#,
            3.0,
            HookAuditOutcome::InvalidOutput,
        ),
    ] {
        let runner = enforcement_runner(
            root,
            HookSource::User,
            json!({"command": command, "timeout": timeout, "enforcement": "enforcing"}),
        );
        let outcome = runner
            .run_event_with_state(&input_for_tool(root, "read"), &mut state)
            .await
            .unwrap();
        assert_eq!(
            outcome.decision,
            HookDecision::Deny,
            "{command}: {outcome:?}"
        );
        assert_eq!(outcome.runs[0].outcome, expected, "{command}");
        assert!(!outcome.deny_cap_reached);
    }
}

#[tokio::test]
async fn enforcing_command_spawn_failure_denies() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("missing-project");
    let runner = enforcement_runner(
        &root,
        HookSource::Managed,
        json!({"command": "exit 0", "enforcement": "enforcing"}),
    );
    let outcome = runner
        .run_event(&input_for_tool(&root, "read"))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Deny);
    assert_eq!(outcome.runs[0].outcome, HookAuditOutcome::SpawnError);
}

#[tokio::test]
async fn command_on_failure_block_waits_for_an_async_configured_hook() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let runner = enforcement_runner(
        root,
        HookSource::Policy,
        json!({"command": "exit 7", "async": true, "on_failure": "block"}),
    );
    let outcome = runner
        .run_event(&input_for_tool(root, "read"))
        .await
        .unwrap();
    assert_eq!(outcome.decision, HookDecision::Deny);
    assert_eq!(outcome.runs[0].exit_code, Some(7));
    assert!(!outcome.runs[0].asynchronous);
}

#[tokio::test]
async fn explicit_policy_failure_denies_on_config_change() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut registry = HookRegistry::new();
    add_hooks(
        &mut registry,
        HookSource::Policy,
        json!({"ConfigChange": [{"hooks": [{"command": "exit 7", "onFailure": "block"}]}]}),
    );
    let runner = HookRunner::new(registry, HookRunnerConfig::new(root)).unwrap();
    let input = HookInput::new(
        HookEvent::ConfigChange,
        "enforcement",
        root.to_string_lossy(),
    )
    .with_source(POLICY_SETTINGS_SOURCE);
    let outcome = runner.run_event(&input).await.unwrap();
    assert_eq!(outcome.decision, HookDecision::Deny);
    assert_eq!(outcome.runs[0].exit_code, Some(7));
}
