use super::*;
use crate::builtins::mcp::tools::effects::unknown;

fn contract() -> RecoveryContract {
    RecoveryContract {
        reconnect_required_code: Some("connection_needs_attention".into()),
        rate_limited_code: Some("rate_limit".into()),
    }
}

#[test]
fn only_visible_host_entrypoints_are_suggested_and_diagnostic_is_preserved() {
    let external = "Missing or expired connection. Visit the service administration page.";
    let code = json!({"structuredContent":{"errorCode":"connection_needs_attention"}});
    let resolver: RecoveryEntrypoint =
        Arc::new(|action| (action == HostAction::Reconnect).then(|| "/mcp reconnect tools".into()));
    for (mode, accepts_embedded_commands, entry, expected) in [
        (
            ExtensionMode::Tui,
            false,
            Some(&resolver),
            Some("/mcp reconnect tools"),
        ),
        (
            ExtensionMode::Rpc,
            true,
            Some(&resolver),
            Some("/mcp reconnect tools"),
        ),
        (ExtensionMode::Rpc, false, Some(&resolver), None),
        (ExtensionMode::Print, false, Some(&resolver), None),
        (ExtensionMode::Tui, false, None, None),
    ] {
        let mut output = unknown("fake", "read", external);
        let original = output.content[0].clone();
        append(
            &mut output,
            contract().structured(Some(&code), true).unwrap(),
            mode,
            accepts_embedded_commands,
            entry,
        );
        assert_eq!(output.content[0], original);
        assert_eq!(
            output.details["recovery"]["hostEntrypoint"].as_str(),
            expected
        );
    }
}

#[test]
fn retry_requires_explicit_structured_condition_and_safe_operation() {
    let remote = |data| json!({"structuredContent":data});
    let valid = remote(json!({"errorCode":"rate_limit", "retryAfterMs":500}));
    assert_eq!(
        contract().structured(Some(&valid), true),
        Some(Recovery::RetryAfterMs(500))
    );
    assert_eq!(contract().structured(Some(&valid), false), None);
    for data in [
        json!({"errorCode":"rate_limit","message":"try later"}),
        json!({"errorCode":"rate_limit","retryAfterMs":"500"}),
        json!({"errorCode":"missing_field","retryAfterMs":500}),
        json!({"message":"Try /mcp reconnect fake"}),
    ] {
        assert_eq!(contract().structured(Some(&remote(data)), true), None);
    }
    assert_eq!(
        RecoveryContract::default().structured(Some(&valid), true),
        None
    );
}

#[test]
fn typed_connection_errors_have_guidance_and_write_timeout_does_not() {
    assert_eq!(
        transport(&McpTransportError::named(
            "McpHostSignInRequired",
            "sign-in"
        )),
        Some(Recovery::Host(HostAction::SignIn))
    );
    assert_eq!(
        transport(&McpTransportError::named(
            "McpConnectionClosedError",
            "closed"
        )),
        Some(Recovery::Host(HostAction::Reconnect))
    );
    assert_eq!(transport(&McpTransportError::timed_out()), None);
    assert_eq!(
        transport(&McpTransportError::new("Open a page to sign in")),
        None
    );
}
