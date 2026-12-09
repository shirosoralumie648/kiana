use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision, RuleSeverity, VirtualOperation,
    normalize_domain_host, parse_rule_spec,
};
use serde_json::{Value, json};

fn parse(spec: &str, decision: RuleDecision) -> PermissionRule {
    let parsed = parse_rule_spec(spec, decision);
    assert!(
        parsed.diagnostics.is_empty(),
        "{spec}: {:?}",
        parsed.diagnostics
    );
    parsed.rule.expect("valid domain rule")
}

#[test]
fn domain_rule_parse_match_and_shell() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    let fetch = |args: Value| PermissionRequest::from_tool_call("web_fetch", &args, root);
    let bash = |command: &str| {
        PermissionRequest::from_tool_call("bash", &json!({"command": command}), root)
    };

    let deny = parse("WebFetch(domain:example.com)", RuleDecision::Deny);
    assert!(matches!(
        &deny,
        PermissionRule::Domain { host, .. } if host == "example.com"
    ));
    for spec in ["WebFetch(domain:Example.COM:443)", "domain:EXAMPLE.com"] {
        assert_eq!(parse(spec, RuleDecision::Deny), deny);
    }

    for spec in [
        "WebFetch(domain:*.example.com)",
        "WebFetch(domain:https://example.com/x)",
        "WebFetch(domain:example.com/x)",
        "WebFetch(domain:a b)",
        "WebFetch(domain: )",
        "domain:*.example.com",
    ] {
        for (decision, disposition, severity) in [
            (
                RuleDecision::Deny,
                "downgraded-to-tool-wide",
                RuleSeverity::Error,
            ),
            (
                RuleDecision::Ask,
                "downgraded-to-tool-wide",
                RuleSeverity::Error,
            ),
            (RuleDecision::Allow, "dropped", RuleSeverity::Warning),
        ] {
            let expected = (decision != RuleDecision::Allow)
                .then(|| PermissionRule::tool("web_fetch", decision));
            let parsed = parse_rule_spec(spec, decision);
            assert_eq!(parsed.rule, expected, "{spec} ({decision:?})");
            assert_eq!(parsed.diagnostics.len(), 1, "{spec} ({decision:?})");
            let diagnostic = &parsed.diagnostics[0];
            assert_eq!(diagnostic.code, "invalid-domain", "{spec} ({decision:?})");
            assert_eq!(
                diagnostic.disposition.as_str(),
                disposition,
                "{spec} ({decision:?})"
            );
            assert_eq!(diagnostic.severity, severity, "{spec} ({decision:?})");
        }
    }

    let matching = fetch(json!({"url": "https://example.com/a"}));
    let subdomain = fetch(json!({"url": "https://sub.example.com"}));
    let mixed = fetch(json!({"urls": ["https://x.test", "https://example.com"]}));
    assert!(deny.matches(&matching));
    assert!(!deny.matches(&subdomain));
    assert!(deny.matches(&mixed));
    for (args, matches) in [
        (json!({"url": "https://EXAMPLE.com"}), true),
        (json!({"url": "https://other.example"}), false),
        (json!({"urls": [], "url": "https://example.com"}), true),
        (
            json!({"urls": ["https://x.test"], "url": "https://example.com"}),
            false,
        ),
    ] {
        let request = fetch(args);
        assert_eq!(deny.matches(&request), matches, "{}", request.args);
    }

    for (host, request_host) in [("例え.jp", "xn--r8jz45g.jp"), ("xn--r8jz45g.jp", "例え.jp")] {
        assert_eq!(normalize_domain_host(host).as_deref(), Ok("xn--r8jz45g.jp"));
        let rule = parse(&format!("WebFetch(domain:{host})"), RuleDecision::Deny);
        assert!(rule.matches(&fetch(json!({"url": format!("https://{request_host}/")}))));
    }

    for host in ["[::1]", "[::1]:8080", "::1", "0:0:0:0:0:0:0:1"] {
        assert_eq!(normalize_domain_host(host).as_deref(), Ok("::1"), "{host}");
    }
    assert!(normalize_domain_host("[::1").is_err());
    let ipv6_deny = parse("WebFetch(domain:[::1])", RuleDecision::Deny);
    assert!(ipv6_deny.matches(&fetch(json!({"url": "http://[::1]:8080/"}))));

    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root));
    let allow = parse("domain:example.com", RuleDecision::Allow);
    let curl = bash("curl https://example.com");
    assert_eq!(bash("curl https://Example.com/x").hosts, ["example.com"]);
    assert!(curl.network);
    let allowed_request = fetch(json!({"url": "https://example.com"}));
    engine.set_rules(vec![allow.clone()]);
    assert!(engine.evaluate(&allowed_request).is_allow());
    assert!(engine.evaluate(&subdomain).is_ask());
    assert!(engine.evaluate(&mixed).is_ask());
    assert!(engine.evaluate(&curl).is_ask());
    engine.set_rules(vec![deny]);
    assert!(engine.evaluate(&curl).is_deny());
    assert!(engine.evaluate(&bash("curl https://other.test")).is_ask());
    let ask = parse("domain:example.com", RuleDecision::Ask).with_reason("review domain");
    engine.set_rules(vec![ask]);
    assert!(matches!(
        engine.evaluate(&curl),
        PermissionDecision::Ask { reason, .. } if reason == "review domain"
    ));

    let deduped = fetch(json!({"urls": ["https://B.test", "https://b.test:8443/x"]}));
    assert_eq!(deduped.hosts, ["b.test"]);
    assert!(!deduped.analysis_incomplete);
    assert!(!deduped.network);
    let sorted = fetch(json!({"urls": ["https://B.test", "https://a.test", "https://b.test/x"]}));
    assert_eq!(sorted.hosts, ["a.test", "b.test"]);

    let allow_b = parse("domain:b.test", RuleDecision::Allow);
    let deny_b = parse("domain:b.test", RuleDecision::Deny);
    let tool_allow = PermissionRule::tool("web_fetch", RuleDecision::Allow);
    assert!(allow_b.matches(&deduped));
    assert!(tool_allow.matches(&deduped));
    for invalid in [
        json!("not a url"),
        json!(17),
        json!("mailto:user@example.com"),
        json!("https://*.example.com"),
    ] {
        let incomplete = fetch(json!({
            "urls": ["https://B.test", "https://b.test:8443/x", invalid]
        }));
        assert_eq!(incomplete.hosts, ["b.test"]);
        assert!(incomplete.analysis_incomplete);
        assert!(!allow.matches(&incomplete));
        assert!(!allow_b.matches(&incomplete));
        assert!(!tool_allow.matches(&incomplete));
        assert!(deny_b.matches(&incomplete));
    }
    let malformed = fetch(json!({"url": "not a url"}));
    assert!(malformed.hosts.is_empty());
    assert!(malformed.analysis_incomplete);
    assert!(!deny_b.matches(&malformed));
    let empty = fetch(json!({}));
    assert!(empty.hosts.is_empty());
    assert!(!empty.analysis_incomplete);
    assert!(!allow.matches(&empty));
    assert!(
        PermissionRequest::from_tool_call("web_search", &json!({"query": "example.com"}), root)
            .hosts
            .is_empty()
    );

    let wget = bash("wget http://[::1]/");
    assert_eq!(
        wget.shell
            .as_ref()
            .expect("shell analysis")
            .virtual_operations(root),
        [VirtualOperation::WebFetch {
            url: "http://[::1]/".into(),
            host: "::1".into()
        }]
    );
    assert_eq!(wget.hosts, ["::1"]);
    assert!(!wget.analysis_incomplete);
    assert!(ipv6_deny.matches(&wget));
    assert!(!deny_b.matches(&wget));

    let settings = json!({"rules": [
        {"domain": " EXAMPLE.COM.:443 ", "decision": "allow", "reason": "settings domain"},
        {"domain": "*.example.com", "decision": "allow"},
    ]});
    let settings_engine = PermissionEngine::from_settings_and_flags(
        root,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("valid settings domain rule");
    assert_eq!(
        settings_engine.policy().rules,
        [allow.with_reason("settings domain")]
    );
    assert_eq!(
        settings_engine.evaluate(&allowed_request),
        PermissionDecision::Allow {
            reason: "settings domain".into()
        }
    );
}
