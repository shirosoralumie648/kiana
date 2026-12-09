use std::time::Duration;

use serde_json::json;

use crate::hooks::event::HookEvent;

use super::{DEFAULT_COMMAND_TIMEOUT, DEFAULT_HTTP_TIMEOUT, HookHandlerConfig, HooksConfig};

#[test]
fn parses_command_and_http_handlers() {
    let load = HooksConfig::from_value(&json!({
        "PreToolUse": [{
            "matcher": "bash|write",
            "hooks": [
                {"type": "command", "command": "guard.sh", "timeout": 5, "async": true},
                {"type": "http", "url": "http://127.0.0.1:8080/hook",
                 "headers": {"Authorization": "Bearer $TOKEN"},
                 "allowedEnvVars": ["TOKEN"]}
            ]
        }]
    }));
    assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
    let groups = load.config.event_groups(HookEvent::PreToolUse);
    assert_eq!(groups.len(), 1);
    assert!(groups[0].matcher.as_ref().unwrap().matches(Some("bash")));
    assert_eq!(groups[0].hooks.len(), 2);
    match &groups[0].hooks[0] {
        HookHandlerConfig::Command(command) => {
            assert_eq!(command.command, "guard.sh");
            assert_eq!(command.timeout, Duration::from_secs(5));
            assert!(command.is_async);
        }
        other => panic!("unexpected handler: {other:?}"),
    }
    match &groups[0].hooks[1] {
        HookHandlerConfig::Http(http) => {
            assert_eq!(http.allowed_env_vars, vec!["TOKEN"]);
            assert_eq!(http.timeout, DEFAULT_HTTP_TIMEOUT);
        }
        other => panic!("unexpected handler: {other:?}"),
    }
}

#[test]
fn defaults_type_to_command_and_timeout_to_30s() {
    let load = HooksConfig::from_value(&json!({
        "Stop": [{"hooks": [{"command": "notify"}]}]
    }));
    assert!(load.diagnostics.is_empty());
    let group = &load.config.event_groups(HookEvent::Stop)[0];
    match &group.hooks[0] {
        HookHandlerConfig::Command(command) => {
            assert_eq!(command.timeout, DEFAULT_COMMAND_TIMEOUT);
            assert!(!command.is_async);
        }
        other => panic!("unexpected handler: {other:?}"),
    }
}

#[test]
fn bad_entries_are_skipped_with_diagnostics() {
    let load = HooksConfig::from_value(&json!({
        "NotAnEvent": [],
        "PreToolUse": [
            {"matcher": "([", "hooks": [{"command": "never"}]},
            {"matcher": 3, "hooks": [{"command": "never"}]},
            {"hooks": [{"type": "mystery"}, {"command": ""}, {"command": "ok"}]}
        ]
    }));
    assert_eq!(load.config.event_groups(HookEvent::PreToolUse).len(), 1);
    let group = &load.config.event_groups(HookEvent::PreToolUse)[0];
    assert_eq!(group.hooks.len(), 1);
    assert!(load.diagnostics.len() >= 4, "{:?}", load.diagnostics);
}

#[test]
fn http_url_is_validated_at_load_time() {
    for url in [
        "file:///etc/passwd",
        "http://169.254.169.254/latest",
        "http://10.0.0.1/hook",
    ] {
        let load = HooksConfig::from_value(&json!({
            "SessionStart": [{"hooks": [{"type": "http", "url": url}]}]
        }));
        assert!(
            load.config.event_groups(HookEvent::SessionStart).is_empty(),
            "{url} should be rejected"
        );
        assert!(!load.diagnostics.is_empty());
    }
}

#[test]
fn timeout_must_be_positive_and_bounded() {
    let load = HooksConfig::from_value(&json!({
        "Stop": [{"hooks": [
            {"command": "a", "timeout": 0},
            {"command": "b", "timeout": -1},
            {"command": "c", "timeout": 4000},
            {"command": "d", "timeout": "30"}
        ]}]
    }));
    assert!(load.config.event_groups(HookEvent::Stop).is_empty());
    // 4 条无效 handler + 1 条“组内没有有效 hook”。
    assert!(load.diagnostics.len() >= 4, "{:?}", load.diagnostics);
}

#[test]
fn from_settings_reads_hooks_key() {
    let load = HooksConfig::from_settings(&json!({
        "model": "x",
        "hooks": {"SessionEnd": [{"hooks": [{"command": "cleanup"}]}]}
    }));
    assert_eq!(load.config.event_groups(HookEvent::SessionEnd).len(), 1);
}
