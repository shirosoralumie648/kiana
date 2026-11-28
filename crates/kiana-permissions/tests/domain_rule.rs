use kiana_permissions::{
    PermissionDecision, PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision, parse_cli_rule,
};
use serde_json::{Value, json};

fn request(args: Value) -> PermissionRequest {
    PermissionRequest::from_tool_call_with("web_fetch", &args, std::env::temp_dir(), false)
}

fn fetch(url: &str) -> PermissionRequest {
    request(json!({"url": url}))
}

fn engine(settings: Value) -> PermissionEngine {
    PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("settings enable permissions")
}

#[test]
fn domain_rule_structured_decisions_and_priority() {
    let rule = json!({"tool": "web_fetch", "domain": "EXAMPLE.com"});
    let target = fetch("https://example.com/path");
    for (decision, result) in [
        ("allow", RuleDecision::Allow),
        ("ask", RuleDecision::Ask),
        ("deny", RuleDecision::Deny),
    ] {
        let engine = engine(json!({"mode": "default", (decision): [rule.clone()]}));
        assert!(engine.rule_diagnostics().is_empty());
        assert_eq!(
            engine.policy().rules,
            [PermissionRule::domain("example.com", result)]
        );
        assert_eq!(
            match engine.evaluate(&target) {
                PermissionDecision::Allow { .. } => RuleDecision::Allow,
                PermissionDecision::Ask { .. } => RuleDecision::Ask,
                PermissionDecision::Deny { .. } => RuleDecision::Deny,
            },
            result
        );
    }

    assert!(
        engine(json!({"allow": [rule], "ask": [rule]}))
            .evaluate(&target)
            .is_ask()
    );
    assert!(
        engine(json!({"allow": [rule], "ask": [rule], "deny": [rule]}))
            .evaluate(&target)
            .is_deny()
    );
    assert!(
        engine(json!({"mode": "read-only", "allow": [rule], "deny": [rule]}))
            .evaluate(&target)
            .is_deny()
    );
    assert!(
        engine(json!({"mode": "default"}))
            .evaluate(&target)
            .is_ask()
    );
}

#[test]
fn domain_rule_cli_and_settings_share_the_domain_variant() {
    for (pattern, expected) in [
        ("EXAMPLE.com", "example.com"),
        ("*.EXAMPLE.com", "*.example.com"),
    ] {
        let structured = engine(json!({"rules": [
            {"tool": "WebFetch", "domain": pattern, "decision": "allow"}
        ]}));
        assert!(structured.rule_diagnostics().is_empty());
        let rule = &structured.policy().rules[0];
        assert!(matches!(rule, PermissionRule::Domain { host, .. } if host == expected));
        for spelling in ["WebFetch", "web_fetch"] {
            let spec = format!("{spelling}(domain:{pattern})");
            assert_eq!(
                parse_cli_rule(&spec, RuleDecision::Allow).as_ref(),
                Some(rule)
            );
            let text = engine(json!({"allow": [spec]}));
            assert!(text.rule_diagnostics().is_empty());
            assert_eq!(text.policy().rules.as_slice(), std::slice::from_ref(rule));
        }
        assert_eq!(
            engine(json!({"rules": [rule.to_settings_value()]}))
                .policy()
                .rules
                .as_slice(),
            std::slice::from_ref(rule)
        );
    }
}

#[test]
fn domain_rule_wildcard_requires_complete_subdomain_labels() {
    let engine = engine(json!({"allow": ["WebFetch(domain:*.example.com)"]}));
    for host in ["a.example.com", "A.B.Example.COM"] {
        assert!(
            engine
                .evaluate(&fetch(&format!("https://{host}/")))
                .is_allow(),
            "{host}"
        );
    }
    for host in [
        "example.com",
        "badexample.com",
        "example.com.evil.test",
        ".example.com",
    ] {
        assert!(
            engine
                .evaluate(&fetch(&format!("https://{host}/")))
                .is_ask(),
            "{host}"
        );
    }
    let urls = ["https://a.example.com", "https://b.example.com"];
    assert!(engine.evaluate(&request(json!({"urls": urls}))).is_allow());
    let mixed = request(json!({"urls": [urls[0], "https://example.org"]}));
    assert!(engine.evaluate(&mixed).is_ask());
    let incomplete = request(json!({"urls": [urls[0], "invalid URL"]}));
    assert!(engine.evaluate(&incomplete).is_ask());
    engine.add_rules([PermissionRule::domain("a.example.com", RuleDecision::Deny)]);
    assert!(engine.evaluate(&request(json!({"urls": urls}))).is_deny());
    assert!(engine.evaluate(&mixed).is_deny());
    assert!(engine.evaluate(&incomplete).is_deny());
}

#[test]
fn domain_rule_content_supplies_a_host_without_url_arguments() {
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, std::env::temp_dir())
            .with_rule(PermissionRule::domain("example.com", RuleDecision::Allow)),
    );
    assert!(
        engine
            .evaluate(&request(json!("domain:Example.com")))
            .is_allow()
    );
    assert!(
        engine
            .evaluate(&request(json!({"content": "domain:example.com"})))
            .is_allow()
    );
    for args in [
        json!("domain:*.example.com"),
        json!("domain:https://example.com"),
        json!({"content": "domain:example.com", "url": "https://other.test"}),
        json!({"content": "domain:example.com", "url": "invalid URL"}),
    ] {
        assert!(engine.evaluate(&request(args)).is_ask());
    }
    let search = PermissionRequest::from_tool_call(
        "web_search",
        &json!({"query": "example", "content": "domain:example.com"}),
        std::env::temp_dir(),
    );
    assert!(engine.evaluate(&search).is_ask());
}

#[test]
fn domain_rule_invalid_patterns_are_diagnosed_and_denied() {
    for host in [
        "",
        "https://example.com",
        "example.com/a",
        "example.com?q=1",
        "example.com#part",
        "[example.com]",
        "*",
        "*example.com",
        "example.*",
        "*.*.example.com",
        "*.example.com.",
        "example.com.",
        "a..example.com",
        " example.com",
        "example.com ",
        "exam\u{0000}ple.com",
        "example.com\t",
    ] {
        let text = format!("WebFetch(domain:{host})");
        for (list, decision) in [
            ("allow", RuleDecision::Allow),
            ("ask", RuleDecision::Ask),
            ("deny", RuleDecision::Deny),
        ] {
            assert!(parse_cli_rule(&text, decision).is_none(), "{text}");
            for rule in [json!(text), json!({"tool": "web_fetch", "domain": host})] {
                let mut settings = json!({"mode": "bypass", "allow": ["web_fetch"]});
                let items = settings
                    .as_object_mut()
                    .unwrap()
                    .entry(list.to_owned())
                    .or_insert(json!([]));
                items.as_array_mut().unwrap().push(rule);
                let engine = engine(settings);
                let diagnostics = engine.rule_diagnostics();
                assert_eq!(diagnostics.len(), 1, "{text}: {diagnostics:?}");
                assert_eq!(diagnostics[0].code, "invalid-domain", "{text}");
                assert!(!diagnostics[0].message.is_empty());
                assert!(
                    engine.evaluate(&fetch("https://example.com")).is_deny(),
                    "{text} in {list}"
                );
            }
        }
    }
}
