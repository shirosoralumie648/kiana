use kiana_policy::{
    ActionKind, PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy,
    PermissionRequest, PermissionRule, RuleDecision, RuleSeverity, approval_rules, parse_cli_rule,
    parse_rule_spec,
};
use serde_json::json;

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_string()).collect()
}

fn parse(spec: &str, decision: RuleDecision) -> PermissionRule {
    let outcome = parse_rule_spec(spec, decision);
    assert_eq!(
        outcome.diagnostics.len(),
        0,
        "{spec}: {:?}",
        outcome.diagnostics
    );
    outcome.rule.expect("valid rule")
}

fn engine_with(rule: PermissionRule) -> PermissionEngine {
    PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, std::env::temp_dir()).with_rule(rule),
    )
}

fn bash(command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({"command": command}), std::env::temp_dir())
}

#[test]
fn exact_restrictions_follow_the_command_without_granting_the_whole_script() {
    let spec = "Bash(pytest-3 -p no:cacheprovider -q test_price.py)";
    let words = argv(&["pytest-3", "-p", "no:cacheprovider", "-q", "test_price.py"]);
    for decision in [RuleDecision::Ask, RuleDecision::Deny] {
        for rule in [
            parse(spec, decision),
            PermissionRule::exact_argv(words.clone(), decision),
        ] {
            let engine = PermissionEngine::new(
                PermissionPolicy::new(PermissionMode::Workspace, std::env::temp_dir())
                    .with_rule(rule.clone().with_reason("explicit test restriction")),
            );
            for script in [
                "cd . && pytest-3 -p no:cacheprovider -q test_price.py",
                "pytest-3 -p no:cacheprovider -q test_price.py && echo done",
                "env CI=1 pytest-3 -p no:cacheprovider -q 'test_price.py'",
                "sh -c 'pytest-3 -p no:cacheprovider -q test_price.py'",
                "echo $(pytest-3 -p no:cacheprovider -q test_price.py)",
            ] {
                let request = bash(script);
                let outcome = engine.evaluate(&request);
                assert_eq!(
                    outcome.reason(),
                    "explicit test restriction",
                    "{script}: {outcome:?}"
                );
                assert_eq!(outcome.is_deny(), decision == RuleDecision::Deny);
                assert_eq!(outcome.is_ask(), decision == RuleDecision::Ask);
                assert!(!parse(spec, RuleDecision::Allow).matches(&request));
                assert!(
                    !PermissionRule::exact_argv(words.clone(), RuleDecision::Allow)
                        .matches(&request)
                );
            }
            for script in [
                "cd . && pytest-3 -p no:cacheprovider -q other.py",
                "cd . && pytest-3 -p no:cacheprovider -q test_price.py -x",
                "echo 'pytest-3 -p no:cacheprovider -q test_price.py'",
                "pytest-3 '-p no:cacheprovider' -q test_price.py",
            ] {
                assert!(!rule.matches(&bash(script)), "{script}");
            }
        }
    }
}

#[test]
fn exact_restrictions_match_network_dangerous_and_dynamic_commands() {
    for (spec, command) in [
        (
            "Bash(curl https://evil.example)",
            " curl https://evil.example ",
        ),
        ("Bash(rm -rf /tmp/x)", "rm -rf /tmp/x"),
        ("exact:echo $(printf hello)", "echo $(printf hello)"),
    ] {
        let request = bash(command);
        let deny = parse(spec, RuleDecision::Deny).with_reason("explicit exact deny");
        assert!(deny.matches(&request), "{spec}");
        let result = engine_with(deny).evaluate(&request);
        assert!(result.is_deny(), "{spec}: {result:?}");
        assert_eq!(result.reason(), "explicit exact deny", "{spec}");

        let ask = parse(spec, RuleDecision::Ask).with_reason("explicit exact ask");
        assert!(ask.matches(&request), "{spec}");
        let result = engine_with(ask).evaluate(&request);
        assert!(result.is_ask(), "{spec}: {result:?}");
        assert_eq!(result.reason(), "explicit exact ask", "{spec}");
        assert!(
            !parse(spec, RuleDecision::Allow).matches(&request),
            "{spec}"
        );
    }
}

#[test]
fn bracket_syntax_and_escaping() {
    let allow = RuleDecision::Allow;
    for spec in ["Bash", "Bash()", "Bash(*)"] {
        assert_eq!(parse(spec, allow), PermissionRule::tool("bash", allow));
    }

    let prefix = PermissionRule::command(argv(&["git", "status"]), allow);
    assert_eq!(parse("Bash(git status:*)", allow), prefix);
    assert_eq!(parse(&prefix.display_text(), allow), prefix);
    assert_eq!(
        parse("Bash(git status)", allow),
        PermissionRule::exact_command("git status", allow)
    );
    assert_eq!(
        parse("Bash(git *)", allow),
        PermissionRule::wildcard_command("git *", allow)
    );
    for (spec, command) in [
        (r#"Bash(python -c "print\(1\)")"#, r#"python -c "print(1)""#),
        (r"Bash(printf \\)", r"printf \"),
        (r"Bash(echo foo\*)", r"echo foo\*"),
    ] {
        let rule = parse(spec, allow);
        assert_eq!(rule, PermissionRule::exact_command(command, allow));
        assert_eq!(parse(&rule.display_text(), allow), rule);
    }

    let cases = [
        (
            "Bash(git *",
            RuleDecision::Deny,
            Some("bash"),
            "downgraded-to-tool-wide",
            RuleSeverity::Error,
        ),
        (
            "Bash(git *) suffix",
            RuleDecision::Ask,
            Some("bash"),
            "downgraded-to-tool-wide",
            RuleSeverity::Error,
        ),
        (
            "(git *)",
            RuleDecision::Deny,
            Some("*"),
            "downgraded-to-global",
            RuleSeverity::Error,
        ),
        ("Bash(git *", allow, None, "dropped", RuleSeverity::Warning),
    ];
    for (spec, decision, tool, disposition, severity) in cases {
        let outcome = parse_rule_spec(spec, decision);
        assert_eq!(
            outcome.rule,
            tool.map(|tool| PermissionRule::tool(tool, decision))
        );
        assert_eq!(outcome.diagnostics.len(), 1);
        let diagnostic = &outcome.diagnostics[0];
        assert_eq!(diagnostic.code, "unbalanced-bracket");
        assert_eq!(diagnostic.disposition.as_str(), disposition);
        assert_eq!(diagnostic.severity, severity);
        assert_eq!(diagnostic.key_path, "");
        assert_eq!(diagnostic.raw, spec);
        assert_eq!(diagnostic.to_string(), format!(": {}", diagnostic.message));
    }
    let long_spec = format!("Bash({}", "字".repeat(220));
    let outcome = parse_rule_spec(&long_spec, allow);
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(
        outcome.diagnostics[0].raw,
        format!("Bash({}", "字".repeat(195))
    );
}

#[test]
fn bash_prefix_exact_wildcard_dispatch() {
    let commands = [
        "npm run test",
        "npm run test -- --watch",
        "npm run testing",
        "npm install",
        "npm",
        "pnpm install",
        "  npm run test  ",
        "npm run test && echo done",
    ];
    let cases = [
        (
            "Bash(npm run test:*)",
            [true, true, false, false, false, false, true, false],
            [true, true, false, false, false, false, true, true],
        ),
        (
            "Bash(npm run test)",
            [true, false, false, false, false, false, true, false],
            // The last script executes the restricted command as its first step.
            [true, false, false, false, false, false, true, true],
        ),
        (
            "Bash(npm *)",
            [true, true, true, false, true, false, true, false],
            [true, true, true, true, true, false, true, true],
        ),
    ];

    let compound = bash("npm run test && echo done");
    // npm install is network access. The wildcard can deny it, and the network guard still applies.
    let mut install = bash("npm install");
    assert_eq!((compound.simple_command, install.network), (false, true));
    for (spec, allows, denies) in cases {
        let allow = engine_with(parse(spec, RuleDecision::Allow));
        let deny = engine_with(parse(spec, RuleDecision::Deny));
        for ((command, allowed), denied) in commands.into_iter().zip(allows).zip(denies) {
            let request = bash(command);
            let allow_result = allow.evaluate(&request);
            let deny_result = deny.evaluate(&request);
            assert_eq!(allow_result.is_allow(), allowed, "{spec}: {command}");
            assert_eq!(allow_result.is_ask(), !allowed, "{spec}: {command}");
            assert_eq!(deny_result.is_deny(), denied, "{spec}: {command}");
            assert_eq!(deny_result.is_ask(), !denied, "{spec}: {command}");
        }
    }

    // Isolate the wildcard's text match from network classification in this fixture.
    install.network = false;
    let wildcard = engine_with(parse("Bash(npm *)", RuleDecision::Allow));
    let result = wildcard.evaluate(&install);
    assert_eq!((result.is_allow(), result.is_ask()), (true, false));

    // Keep the exact text equal while exercising the simple-command guard specifically.
    let mut nonsimple = bash("npm run test");
    nonsimple.simple_command = false;
    let exact = engine_with(parse("Bash(npm run test)", RuleDecision::Allow));
    let result = exact.evaluate(&nonsimple);
    assert_eq!((result.is_allow(), result.is_ask()), (false, true));
}

#[test]
fn legacy_prefixes_and_tool_aliases() {
    let allow = RuleDecision::Allow;
    for (spec, expected) in [
        ("tool:read", PermissionRule::tool("read", allow)),
        ("tool:mcp__*", PermissionRule::tool("mcp__*", allow)),
        ("TooL=WeBfEtCh", PermissionRule::tool("WeBfEtCh", allow)),
        (
            "command:git status",
            PermissionRule::command(argv(&["git", "status"]), allow),
        ),
        (
            "COMMAND=git sta*",
            PermissionRule::wildcard_command("git sta*", allow),
        ),
        (
            "git status",
            PermissionRule::command(argv(&["git", "status"]), allow),
        ),
        ("git *", PermissionRule::wildcard_command("git *", allow)),
        (
            "git show (ref)",
            PermissionRule::command(argv(&["git", "show", "(ref)"]), allow),
        ),
        ("path:/src", PermissionRule::path("/src", allow)),
        ("PATH=~/secrets", PermissionRule::path("~/secrets", allow)),
        (
            r"C:\Program Files (x86)\x",
            PermissionRule::path(r"C:\Program Files (x86)\x", allow),
        ),
    ] {
        assert_eq!(parse(spec, allow), expected, "{spec}");
        assert_eq!(parse_cli_rule(spec, allow), Some(expected), "{spec}");
    }
    for spec in ["path:", "   "] {
        assert_eq!(parse_cli_rule(spec, allow), None, "{spec}");
    }

    for (spec, canonical) in [
        ("bAsH", "bash"),
        ("Read", "read"),
        ("Edit", "edit"),
        ("Write", "write"),
        ("Grep", "grep"),
        ("Glob", "find"),
        ("LS", "ls"),
        ("WebFetch", "web_fetch"),
        ("WebSearch", "web_search"),
        ("Task(*)", "task"),
        ("mcp__GitHub__x", "mcp__GitHub__x"),
        ("MCP__GitHub__x(*)", "MCP__GitHub__x"),
    ] {
        assert_eq!(parse(spec, allow), PermissionRule::tool(canonical, allow));
    }

    for (spec, action, pattern) in [
        ("Read(./src/**)", ActionKind::Read, "./src/**"),
        ("Grep(foo)", ActionKind::Read, "foo"),
        ("Glob(src/**)", ActionKind::Read, "src/**"),
        ("LS(src/**)", ActionKind::Read, "src/**"),
        ("Edit(src/**)", ActionKind::Write, "src/**"),
        ("Write(package.json)", ActionKind::Write, "package.json"),
        ("apply_patch(src/**)", ActionKind::Write, "src/**"),
    ] {
        assert_eq!(
            parse(spec, allow),
            PermissionRule::path_glob(vec![action], pattern, allow)
        );
    }
    assert_eq!(
        parse("WebFetch(domain:EXAMPLE.com)", allow),
        PermissionRule::domain("example.com", allow)
    );

    for (decision, expected, disposition) in [
        (
            RuleDecision::Deny,
            Some(PermissionRule::tool("task", RuleDecision::Deny)),
            "downgraded-to-tool-wide",
        ),
        (
            RuleDecision::Ask,
            Some(PermissionRule::tool("task", RuleDecision::Ask)),
            "downgraded-to-tool-wide",
        ),
        (allow, None, "dropped"),
    ] {
        let outcome = parse_rule_spec("Task(**)", decision);
        assert_eq!(outcome.rule, expected);
        assert_eq!(outcome.diagnostics.len(), 1);
        assert_eq!(outcome.diagnostics[0].code, "unknown-tool-content");
        assert_eq!(outcome.diagnostics[0].disposition.as_str(), disposition);
        assert_eq!(outcome.diagnostics[0].severity, RuleSeverity::Warning);
    }
}

#[test]
fn display_text_roundtrip() {
    let ask = RuleDecision::Ask;
    for (rule, expected) in [
        (PermissionRule::tool("WaTcH", ask), "tool:WaTcH"),
        (
            PermissionRule::command(argv(&["git", "status"]), ask),
            "command:git status",
        ),
        (PermissionRule::path("/src", ask), "path:/src"),
        (
            PermissionRule::exact_command("git status", ask),
            "exact:git status",
        ),
        (
            PermissionRule::wildcard_command("git *", ask),
            "wildcard:git *",
        ),
        (
            PermissionRule::exact_argv(argv(&["git", "status"]), ask),
            "argv:git status",
        ),
        (
            PermissionRule::path_glob(vec![ActionKind::Read], "./src/**", ask),
            "glob:actions=read:./src/**",
        ),
        (
            PermissionRule::path_glob(vec![ActionKind::Read, ActionKind::Write], "src/**", ask),
            "glob:actions=read,write:src/**",
        ),
        (
            PermissionRule::domain("example.com", ask),
            "domain:example.com",
        ),
    ] {
        let display = rule.display_text();
        assert_eq!(display, expected);
        assert_eq!(parse(&display, ask), rule);
    }

    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": "note.txt"}),
        std::env::temp_dir(),
    );
    let approved = approval_rules(&read)
        .into_iter()
        .next()
        .expect("approved rule");
    let display = approved.display_text();
    let outcome = parse_rule_spec(&display, RuleDecision::Allow);
    assert_eq!(
        (display.starts_with("approved:"), outcome.rule),
        (true, None)
    );
    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].code, "approved-not-creatable");
    assert_eq!(outcome.diagnostics[0].disposition.as_str(), "dropped");

    assert_eq!(parse_rule_spec("ARGV=  ", ask).rule, None);
    for spec in [
        "glob:actions=:src/**",
        "glob:actions=read,unknown:src/**",
        "glob:actions=read:",
    ] {
        let outcome = parse_rule_spec(spec, ask);
        assert_eq!(outcome.rule, None, "{spec}");
        assert_eq!(outcome.diagnostics.len(), 1, "{spec}");
        assert_eq!(outcome.diagnostics[0].code, "invalid-glob");
    }
    let empty_domain = parse_rule_spec("WebFetch(domain: )", RuleDecision::Deny);
    assert_eq!(
        empty_domain.rule,
        Some(PermissionRule::tool("web_fetch", RuleDecision::Deny))
    );
    assert_eq!(empty_domain.diagnostics[0].code, "invalid-domain");
}

#[test]
fn display_text_with_reason_and_actions() {
    let deny = RuleDecision::Deny;
    let path_spec = "path:actions=read,write:/src";
    let path = parse(path_spec, deny);
    assert_eq!(path.display_text(), path_spec);
    assert_eq!(parse(&path.display_text(), deny), path);

    let glob = PermissionRule::path_glob(vec![ActionKind::Read, ActionKind::Write], "src/**", deny);
    let domain = parse("domain:example.com", deny);
    let rules = [path.clone(), glob, domain].map(|rule| rule.with_reason("reviewed"));
    assert_eq!(rules[0].display_text(), path_spec);
    assert_eq!(parse(&rules[0].display_text(), deny), path);
    let settings_values = rules.each_ref().map(PermissionRule::to_settings_value);
    assert_eq!(
        settings_values[0],
        json!({
            "path": "/src", "actions": ["read", "write"], "decision": "deny", "reason": "reviewed"
        })
    );
    assert_eq!(
        settings_values[1],
        json!({
            "glob": "src/**", "actions": ["read", "write"], "decision": "deny", "reason": "reviewed"
        })
    );
    assert_eq!(
        settings_values[2],
        json!({
            "domain": "example.com", "decision": "deny", "reason": "reviewed"
        })
    );
    let settings = json!({"rules": [
        settings_values[0], settings_values[1], settings_values[2],
        {"glob": "src/**", "actions": "read", "decision": "deny"},
        {"glob": "src/**", "actions": ["read", "unknown"], "decision": "deny"},
        {"domain": ["example.com"], "decision": "deny"},
    ]});
    let engine = PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("valid settings rules");
    assert_eq!(engine.policy().rules, rules);

    let unsorted = PermissionRule::path_glob(
        vec![
            ActionKind::Other,
            ActionKind::Write,
            ActionKind::Mcp,
            ActionKind::Execute,
            ActionKind::Network,
            ActionKind::Read,
            ActionKind::Write,
        ],
        "src/**",
        deny,
    );
    assert_eq!(
        unsorted.display_text(),
        "glob:actions=read,write,execute,network,mcp,other:src/**"
    );
    assert_eq!(parse(&unsorted.display_text(), deny), unsorted);

    let read = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": "other.txt"}),
        std::env::temp_dir(),
    );
    let network = PermissionRequest::from_tool_call(
        "web_fetch",
        &json!({"url": "https://other.example"}),
        std::env::temp_dir(),
    );
    let matching_network = PermissionRequest::from_tool_call(
        "web_fetch",
        &json!({"url": "https://example.com"}),
        std::env::temp_dir(),
    );
    for decision in [RuleDecision::Allow, RuleDecision::Ask, RuleDecision::Deny] {
        let glob = PermissionRule::path_glob(vec![ActionKind::Read], "src/**", decision);
        let domain = parse("domain:example.com", decision);
        let restrictive = decision != RuleDecision::Allow;
        assert_eq!(
            (glob.matches(&read), glob.matches(&network)),
            (restrictive, false)
        );
        assert_eq!(
            (domain.matches(&read), domain.matches(&network)),
            (false, false)
        );
        assert!(domain.matches(&matching_network));
    }
}
