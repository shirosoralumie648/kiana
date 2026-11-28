use std::path::Path;

use kiana_permissions::path_glob::parse_glob;
use kiana_permissions::{
    ActionKind, PermissionEngine, PermissionFlags, PermissionRequest, PermissionRule, RuleDecision,
    RuleDiagnostic, RuleDisposition, RuleSeverity, parse_rule_spec,
};
use serde_json::{Value, json};

#[test]
fn raw_is_truncated() {
    let source = format!("!{}", "汉🙂".repeat(110));
    let spec = format!("Read({source})");
    let parsed = parse_rule_spec(&spec, RuleDecision::Deny);
    assert_eq!(parsed.diagnostics.len(), 1);
    let diagnostic = parse_glob(&source, vec![ActionKind::Read]).expect_err("invalid glob");
    for (raw, original) in [
        (&parsed.diagnostics[0].raw, spec),
        (&diagnostic.raw, source),
    ] {
        assert_eq!(raw.chars().count(), 200);
        assert_eq!(raw, &original.chars().take(200).collect::<String>());
    }
}

fn engine_with(settings: Value, cwd: &Path) -> PermissionEngine {
    PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &PermissionFlags::default())
        .expect("permission engine")
}

fn file_request(tool: &str, cwd: &Path, target: &Path) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"path": target.to_string_lossy()}), cwd)
}

fn assert_diagnostic(
    diagnostic: &RuleDiagnostic,
    key_path: &str,
    code: &str,
    severity: RuleSeverity,
    disposition: RuleDisposition,
) {
    assert_eq!(diagnostic.key_path, key_path);
    assert_eq!(diagnostic.code, code);
    assert_eq!(diagnostic.severity, severity);
    assert_eq!(diagnostic.disposition, disposition);
}

#[test]
fn path_glob_without_read_or_write_actions_reports_a_warning() {
    let workspace = tempfile::tempdir().expect("workspace");
    let spec = "glob:actions=execute,mcp,other:secrets/**";
    let parsed = parse_rule_spec(spec, RuleDecision::Deny);
    assert!(parsed.rule.is_some());
    assert_eq!(parsed.diagnostics.len(), 1);
    assert_diagnostic(
        &parsed.diagnostics[0],
        "",
        "glob-without-path-actions",
        RuleSeverity::Warning,
        RuleDisposition::Accepted,
    );

    let engine = engine_with(
        json!({
            "deny": [
                spec,
                {"glob": "secrets/**", "actions": ["mcp"], "decision": "deny"}
            ]
        }),
        workspace.path(),
    );
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    for (diagnostic, key) in diagnostics
        .iter()
        .zip(["permissions.deny.0", "permissions.deny.1"])
    {
        assert_diagnostic(
            diagnostic,
            key,
            "glob-without-path-actions",
            RuleSeverity::Warning,
            RuleDisposition::Accepted,
        );
    }

    let request = PermissionRequest::from_tool_call(
        "bash",
        &json!({"command": "cat \"$FILE\""}),
        workspace.path(),
    );
    assert!(request.analysis_incomplete);
    assert!(engine.evaluate(&request).is_ask());
}

#[test]
fn diagnostics_have_key_path_code_and_disposition() {
    let workspace = tempfile::tempdir().expect("workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let raw = "Bash(git *";
    let engine = engine_with(json!({"deny": [raw]}), &cwd);

    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    let diagnostic = &diagnostics[0];
    assert_diagnostic(
        diagnostic,
        "permissions.deny.0",
        "unbalanced-bracket",
        RuleSeverity::Error,
        RuleDisposition::DowngradedToToolWide,
    );
    assert!(diagnostic.raw.contains(raw));
    assert!(diagnostic.raw.chars().count() <= 200);
    assert_eq!(
        format!("{diagnostic}"),
        format!("permissions.deny.0: {}", diagnostic.message)
    );
    assert_eq!(
        diagnostic.summary(),
        format!(
            "permissions.deny.0: unbalanced-bracket: {}",
            diagnostic.message
        )
    );
    let cli = parse_rule_spec(raw, RuleDecision::Deny);
    assert_eq!(
        cli.diagnostics[0].summary(),
        format!("unbalanced-bracket: {}", diagnostic.message)
    );
    assert_eq!(diagnostics, engine.rule_diagnostics());
}

#[test]
fn invalid_deny_ask_downgrade_to_action_tool_wide() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let target = outside
        .path()
        .canonicalize()
        .expect("canonical outside")
        .join("x");
    let engine = engine_with(
        json!({
            "mode": "workspace",
            "deny": ["Read(**/[)", "WebFetch(domain:*)"],
            "ask": ["Bash(git *"],
        }),
        &cwd,
    );

    for tool in ["read", "ls", "grep", "find"] {
        let decision = engine.evaluate(&file_request(tool, &cwd, &target));
        assert!(decision.is_deny(), "{tool}: {decision:?}");
    }
    assert!(
        !engine
            .evaluate(&file_request("write", &cwd, &target))
            .is_deny()
    );
    assert!(
        engine
            .evaluate(&PermissionRequest::from_tool_call(
                "bash",
                &json!({"command": "echo hello"}),
                &cwd,
            ))
            .is_ask()
    );
    assert!(
        engine
            .evaluate(&PermissionRequest::from_tool_call(
                "web_fetch",
                &json!({"url": "https://example.com"}),
                &cwd,
            ))
            .is_deny()
    );

    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
    for (diagnostic, (key, code)) in diagnostics.iter().zip([
        ("permissions.deny.1", "invalid-domain"),
        ("permissions.ask.0", "unbalanced-bracket"),
        ("permissions.deny.0", "invalid-glob"),
    ]) {
        assert_diagnostic(
            diagnostic,
            key,
            code,
            RuleSeverity::Error,
            RuleDisposition::DowngradedToToolWide,
        );
        assert_eq!(diagnostic.disposition.as_str(), "downgraded-to-tool-wide");
    }
}

#[test]
fn invalid_allow_is_dropped_and_never_grants() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let outside = outside.path().canonicalize().expect("canonical outside");
    let engine = engine_with(
        json!({
            "mode": "workspace",
            "allow": ["Read(**/[)", "Edit(./secret/**", "WebFetch(domain:*)"],
        }),
        &cwd,
    );

    // 相对写入请求在工作区外解析，便于观察规则是否错误放行。
    for request in [
        file_request("write", &outside, Path::new("./secret/x")),
        file_request("read", &cwd, &outside.join("x")),
        PermissionRequest::from_tool_call(
            "web_fetch",
            &json!({"url": "https://example.com"}),
            &cwd,
        ),
    ] {
        let decision = engine.evaluate(&request);
        assert!(!decision.is_allow(), "{}: {decision:?}", request.tool_name);
        assert!(
            !engine
                .policy()
                .rules
                .iter()
                .any(|rule| { rule.decision() == RuleDecision::Allow && rule.matches(&request) })
        );
    }
    assert!(!engine.policy().rules.iter().any(|rule| {
        matches!(rule, PermissionRule::Tool { pattern, decision: RuleDecision::Allow, .. } if pattern == "*")
    }));

    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
    for (diagnostic, (key, code)) in diagnostics.iter().zip([
        ("permissions.allow.1", "unbalanced-bracket"),
        ("permissions.allow.2", "invalid-domain"),
        ("permissions.allow.0", "invalid-glob"),
    ]) {
        assert_diagnostic(
            diagnostic,
            key,
            code,
            RuleSeverity::Warning,
            RuleDisposition::Dropped,
        );
    }
}

#[test]
fn entry_type_and_decision_errors() {
    let workspace = tempfile::tempdir().expect("workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let bash = PermissionRequest::from_tool_call("bash", &json!({"command": "echo hello"}), &cwd);
    let read = file_request("read", &cwd, &cwd.join("x"));

    let engine = engine_with(json!({"mode": "bypass", "deny": [42, null]}), &cwd);
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:#?}");
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        assert_diagnostic(
            diagnostic,
            &format!("permissions.deny.{index}"),
            "invalid-entry-type",
            RuleSeverity::Error,
            RuleDisposition::DowngradedToGlobal,
        );
    }
    for request in [&bash, &read] {
        assert!(engine.evaluate(request).is_deny());
    }

    let engine = engine_with(json!({"mode": "bypass", "ask": [{}]}), &cwd);
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_diagnostic(
        &diagnostics[0],
        "permissions.ask.0",
        "invalid-entry-type",
        RuleSeverity::Error,
        RuleDisposition::DowngradedToGlobal,
    );
    for request in [&bash, &read] {
        assert!(engine.evaluate(request).is_ask());
    }

    let engine = engine_with(json!({"mode": "bypass", "allow": [true]}), &cwd);
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_diagnostic(
        &diagnostics[0],
        "permissions.allow.0",
        "invalid-entry-type",
        RuleSeverity::Warning,
        RuleDisposition::Dropped,
    );
    assert!(engine.policy().rules.is_empty());

    let engine = engine_with(
        json!({"mode": "bypass", "rules": ["Bash"], "deny": ["Read"]}),
        &cwd,
    );
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_diagnostic(
        &diagnostics[0],
        "permissions.rules.0",
        "invalid-entry-type",
        RuleSeverity::Error,
        RuleDisposition::Dropped,
    );
    assert!(engine.evaluate(&bash).is_allow());
    assert!(engine.evaluate(&read).is_deny());
    let engine = engine_with(json!({"mode": "bypass", "rules": []}), &cwd);
    assert!(engine.rule_diagnostics().is_empty());

    for entry in [
        json!({"tool": "bash", "decision": "allow"}),
        json!({"tool": "bash"}),
    ] {
        let engine = engine_with(json!({"mode": "bypass", "deny": [entry]}), &cwd);
        let diagnostics = engine.rule_diagnostics();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].key_path, "permissions.deny.0");
        assert_eq!(diagnostics[0].code, "invalid-rule-decision");
        assert!(engine.evaluate(&bash).is_deny());
    }

    let engine = engine_with(json!({"mode": "bypass", "rules": [{"tool": "bash"}]}), &cwd);
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert_diagnostic(
        &diagnostics[0],
        "permissions.rules.0",
        "invalid-rule-decision",
        RuleSeverity::Error,
        RuleDisposition::Dropped,
    );
    assert!(engine.policy().rules.is_empty());
}

#[test]
fn object_shape_errors_without_tool_are_dropped() {
    let workspace = tempfile::tempdir().expect("workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let engine = engine_with(
        json!({"mode": "bypass", "deny": [
            {"glob": "src/**", "actions": "read", "decision": "deny"},
            {"glob": "src/**", "actions": ["read", "unknown"], "decision": "deny"},
            {"domain": ["example.com"], "decision": "deny"},
        ]}),
        &cwd,
    );

    assert!(engine.policy().rules.is_empty());
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        assert_diagnostic(
            diagnostic,
            &format!("permissions.deny.{index}"),
            "invalid-entry-type",
            RuleSeverity::Error,
            RuleDisposition::Dropped,
        );
        assert!(!diagnostic.raw.is_empty());
        assert!(diagnostic.raw.chars().count() <= 200);
    }
}

#[test]
fn every_invalid_rule_produces_a_diagnostic() {
    use RuleDecision::{Allow, Ask, Deny};
    use RuleDisposition::{Accepted, DowngradedToGlobal, DowngradedToToolWide, Dropped};

    let workspace = tempfile::tempdir().expect("workspace");
    let cwd = workspace
        .path()
        .canonicalize()
        .expect("canonical workspace");
    let mut cases = vec![
        ("allow", json!("Bash"), Accepted),
        ("deny", json!("Bash"), Accepted),
        ("ask", json!("Bash"), Accepted),
        ("deny", json!("Bash(git *"), DowngradedToToolWide),
        ("ask", json!("Bash(git *"), DowngradedToToolWide),
        ("deny", json!("WebFetch(domain:*)"), DowngradedToToolWide),
        ("allow", json!("Edit(./secret/**"), Dropped),
        ("allow", json!("WebFetch(domain:*)"), Dropped),
        ("allow", json!(true), Dropped),
        ("deny", json!(42), DowngradedToGlobal),
        ("deny", Value::Null, DowngradedToGlobal),
        ("ask", json!({}), DowngradedToGlobal),
        ("ask", json!(["Bash"]), DowngradedToGlobal),
        ("rules", json!("Bash"), Dropped),
        ("rules", json!(42), Dropped),
        ("rules", Value::Null, Dropped),
        ("rules", json!(true), Dropped),
        ("rules", json!(["Bash"]), Dropped),
        ("rules", json!({"tool": "bash"}), Dropped),
        (
            "rules",
            json!({"argv": [], "decision": "deny", "tool": "bash"}),
            DowngradedToToolWide,
        ),
        (
            "rules",
            json!({"glob": "src/**", "decision": "deny"}),
            Dropped,
        ),
        (
            "rules",
            json!({"glob": "src/**", "actions": "read", "decision": "deny"}),
            Dropped,
        ),
        (
            "rules",
            json!({"glob": "src/**", "actions": ["read", "unknown"], "decision": "deny"}),
            Dropped,
        ),
        (
            "rules",
            json!({"domain": ["example.com"], "decision": "deny"}),
            Dropped,
        ),
        (
            "rules",
            json!({"domain": "*", "decision": "ask"}),
            DowngradedToToolWide,
        ),
        (
            "rules",
            json!({"command": " ", "decision": "deny"}),
            DowngradedToToolWide,
        ),
        ("rules", json!({"path": 42, "decision": "allow"}), Dropped),
        (
            "rules",
            json!({"pattern": true, "decision": "ask"}),
            Dropped,
        ),
        (
            "rules",
            json!({"tool": "bash", "decision": "deny", "approved": true}),
            DowngradedToToolWide,
        ),
        ("allow", json!("   "), Dropped),
        ("deny", json!("   "), DowngradedToGlobal),
        ("ask", json!("   "), DowngradedToGlobal),
        ("deny", json!("tool:"), DowngradedToGlobal),
    ];

    let long_glob = "x".repeat(1025);
    let deep_glob = "x/".repeat(64) + "x";
    for glob in [
        "!src/**", "#src", "src/../x", r"src\x", "", &long_glob, &deep_glob,
    ] {
        for (key, decision, disposition) in [
            ("allow", Allow, Dropped),
            ("deny", Deny, DowngradedToToolWide),
            ("ask", Ask, DowngradedToToolWide),
        ] {
            cases.push((
                "rules",
                json!({"glob": glob, "actions": ["read"], "decision": key}),
                disposition,
            ));
            // 空括号是合法工具规则，显式 glob 前缀才能表达缺少模式。
            let spec = if glob.is_empty() {
                "glob:actions=read:".to_owned()
            } else {
                format!("Read({glob})")
            };
            let expected = if glob.is_empty() {
                Dropped
            } else {
                disposition
            };
            let parsed = parse_rule_spec(&spec, decision);
            assert_eq!(parsed.diagnostics.len(), 1, "{decision:?}: {spec:?}");
            assert_eq!(parsed.diagnostics[0].disposition, expected);
            assert_eq!(parsed.rule.is_some(), expected != Dropped);
            cases.push((key, json!(spec), expected));
        }
    }

    let mut classified = [0; 4];
    let mut retained = 0;
    // 这组守恒只统计解析。AC14/AC15 单独验证编译失败，其中 Allow 会保留惰性规则。
    for (key, entry, expected) in &cases {
        let engine = engine_with(json!({(*key): [entry]}), &cwd);
        let diagnostics = engine.rule_diagnostics();
        let disposition = match diagnostics.as_slice() {
            [] => Accepted,
            [diagnostic] => {
                assert_eq!(diagnostic.key_path, format!("permissions.{key}.0"));
                assert!(matches!(
                    diagnostic.severity,
                    RuleSeverity::Error | RuleSeverity::Warning
                ));
                diagnostic.disposition
            }
            _ => panic!("{key}: {entry:?}: {diagnostics:#?}"),
        };
        assert_eq!(disposition, *expected, "{key}: {entry:?}");
        classified[match disposition {
            Accepted => 0,
            DowngradedToToolWide => 1,
            DowngradedToGlobal => 2,
            Dropped => 3,
        }] += 1;
        assert_eq!(
            engine.policy().rules.len(),
            usize::from(disposition != Dropped),
            "{key}: {entry:?}"
        );
        retained += engine.policy().rules.len();
    }
    assert_eq!(cases.len(), classified.iter().sum::<usize>());
    assert_eq!(retained, classified[..3].iter().sum::<usize>());

    for (entry, severity) in [
        (
            json!({"tool": "bash", "decision": "allow"}),
            RuleSeverity::Error,
        ),
        (json!({"tool": "bash"}), RuleSeverity::Warning),
        (
            json!({"tool": "bash", "decision": "invalid"}),
            RuleSeverity::Warning,
        ),
    ] {
        let engine = engine_with(json!({"deny": [entry]}), &cwd);
        let diagnostics = engine.rule_diagnostics();
        assert_eq!(diagnostics.len(), 1, "{entry:?}");
        assert_diagnostic(
            &diagnostics[0],
            "permissions.deny.0",
            "invalid-rule-decision",
            severity,
            Dropped,
        );
        // 处置描述被丢弃的 decision 字段，规则仍按数组决策生效。
        assert_eq!(engine.policy().rules.len(), 1);
        assert_eq!(engine.policy().rules[0].decision(), Deny);
    }

    for (spec, decision, expected) in [
        ("Bash(git *", Deny, DowngradedToToolWide),
        ("Bash(git *", Ask, DowngradedToToolWide),
        ("Edit(./secret/**", Allow, Dropped),
        ("WebFetch(domain:*)", Deny, DowngradedToToolWide),
        ("WebFetch(domain:*)", Allow, Dropped),
        ("glob:actions=read:!src/**", Deny, DowngradedToToolWide),
        ("   ", Allow, Dropped),
        ("   ", Deny, DowngradedToGlobal),
        ("   ", Ask, DowngradedToGlobal),
    ] {
        if !spec.trim().is_empty() {
            let parsed = parse_rule_spec(spec, decision);
            assert_eq!(parsed.diagnostics.len(), 1, "{decision:?}: {spec:?}");
            assert_eq!(parsed.diagnostics[0].disposition, expected);
        }
        let mut flags = PermissionFlags::default();
        match decision {
            Allow => &mut flags.allow,
            Deny => &mut flags.deny,
            Ask => &mut flags.ask,
        }
        .push(spec.to_owned());
        let engine = PermissionEngine::from_settings_and_flags(&cwd, None, &flags)
            .expect("permission flags create an engine");
        let diagnostics = engine.rule_diagnostics();
        assert!(!diagnostics.is_empty(), "{decision:?}: {spec:?}");
        for diagnostic in diagnostics {
            assert!(diagnostic.key_path.is_empty());
            assert_eq!(diagnostic.disposition, expected);
        }
        assert_eq!(
            engine.policy().rules.len(),
            usize::from(expected != Dropped)
        );
    }
}
