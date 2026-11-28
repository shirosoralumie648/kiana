use std::path::Path;

use kiana_permissions::path_glob::{compile, parse_glob};
use kiana_permissions::{
    ActionKind, GlobRoot, GlobRoots, PermissionDecision, PermissionEngine, PermissionMode,
    PermissionPolicy, PermissionRequest, PermissionRule, RuleDecision, RuleSeverity,
    parse_rule_spec,
};
use serde_json::json;

fn parse_rule(spec: &str, decision: RuleDecision) -> PermissionRule {
    let outcome = parse_rule_spec(spec, decision);
    assert!(outcome.diagnostics.is_empty(), "{spec}: {outcome:?}");
    outcome.rule.expect("parsed rule")
}

fn default_engine(root: &Path, rule: PermissionRule) -> PermissionEngine {
    PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root).with_rule(rule))
}

fn file_request(tool: &str, root: &Path, target: &Path) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"path": target.to_string_lossy()}), root)
}

#[test]
fn glob_matching_semantics() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    let cases = [
        (
            "Read(./src/**)",
            "read",
            &[
                ("src", true),
                ("src/a.rs", true),
                ("src/a/b.rs", true),
                ("srcx/a.rs", false),
                ("../src/a.rs", false),
            ][..],
        ),
        (
            "Read(src/*.rs)",
            "read",
            &[("src/a.rs", true), ("src/sub/a.rs", false)],
        ),
        (
            "Read(*.rs)",
            "read",
            &[("src/a.rs", true), ("a.rs", true), ("src/sub/a.rs", true)],
        ),
        (
            "Edit(package.json)",
            "edit",
            &[("package.json", true), ("sub/package.json", true)],
        ),
        (
            "Edit(./package.json)",
            "edit",
            &[("package.json", true), ("sub/package.json", false)],
        ),
    ];
    for (spec, tool, targets) in cases {
        let engine = default_engine(root, parse_rule(spec, RuleDecision::Allow));
        let policy = engine.policy();
        for &(target, expected) in targets {
            let mut request = file_request(tool, root, Path::new(target));
            // Keep `..` visible to the matcher for this boundary check.
            request.paths = vec![root.join(target)];
            assert_eq!(
                policy.rules[0].matches(&request),
                expected,
                "{spec} {target}"
            );
        }
    }

    let engine = default_engine(root, parse_rule("Edit(./src/**)", RuleDecision::Allow));
    let mut write = file_request("edit", root, Path::new("src/a.rs"));
    assert!(engine.evaluate(&write).is_allow());
    write.paths.push(root.join("src/b.rs"));
    assert!(engine.evaluate(&write).is_allow());
    write.paths.push(root.join("unmatched.rs"));
    assert!(engine.evaluate(&write).is_ask());
    write.paths.clear();
    assert!(engine.evaluate(&write).is_ask());
}

#[test]
fn glob_roots_resolution() {
    let workspace = tempfile::tempdir().expect("workspace");
    let home = tempfile::tempdir().expect("home");
    let root = workspace.path();
    let roots = GlobRoots {
        workspace_root: Some(root),
        home: Some(home.path()),
    };
    #[cfg(not(windows))]
    let (host_pattern, host_path, relative) = ("//etc/hosts", "/etc/hosts", "etc/hosts");
    #[cfg(windows)]
    let (host_pattern, host_path, relative) = (
        "//C:/Windows/System32",
        r"C:\Windows\System32",
        "Windows/System32",
    );
    let host = parse_glob(host_pattern, vec![ActionKind::Read]).expect("host pattern");
    assert_eq!(host.root(), GlobRoot::HostAbsolute);
    let host = compile(&host, &roots).expect("compiled host pattern");
    assert!(host.matches_path(Path::new(host_path)));
    assert!(!host.matches_path(&root.join(relative)));

    for (source, anchored) in [
        ("/src/a.rs", true),
        ("./src/a.rs", true),
        ("src/a.rs", false),
    ] {
        let pattern = parse_glob(source, vec![ActionKind::Read]).expect("workspace pattern");
        assert_eq!(pattern.root(), GlobRoot::Workspace);
        assert_eq!(pattern.anchored(), anchored);
        let compiled = compile(&pattern, &roots).expect("compiled workspace pattern");
        assert!(compiled.matches_path(&root.join("src/a.rs")));
        assert!(!compiled.matches_path(&home.path().join("src/a.rs")));
        for workspace_root in [None, Some(Path::new(""))] {
            let missing_roots = GlobRoots {
                workspace_root,
                home: roots.home,
            };
            let diagnostic =
                compile(&pattern, &missing_roots).expect_err("missing workspace root diagnostic");
            assert_eq!(diagnostic.code, "workspace-root-unavailable");
            assert_eq!(diagnostic.severity, RuleSeverity::Error);
        }
    }

    let home_pattern = parse_glob("~/notes.txt", vec![ActionKind::Write]).expect("home pattern");
    assert_eq!(home_pattern.root(), GlobRoot::Home);
    assert!(home_pattern.anchored());
    let compiled = compile(&home_pattern, &roots).expect("compiled home pattern");
    assert!(compiled.matches_path(&home.path().join("notes.txt")));
    assert!(!compiled.matches_path(&root.join("notes.txt")));
    assert!(!compiled.matches_path(&home.path().join("nested/notes.txt")));
    let missing_home = GlobRoots {
        workspace_root: Some(root),
        home: None,
    };
    let diagnostic = compile(&home_pattern, &missing_home).expect_err("missing home diagnostic");
    assert_eq!(diagnostic.code, "home-unavailable");
    assert_eq!(diagnostic.severity, RuleSeverity::Error);

    let write = file_request("edit", root, &home.path().join("notes.txt"));
    let engine = default_engine(root, parse_rule("Edit(~/notes.txt)", RuleDecision::Allow))
        .with_glob_home(Some(home.path().to_path_buf()));
    assert!(engine.evaluate(&write).is_allow());
    assert!(engine.with_glob_home(None).evaluate(&write).is_ask());

    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, root)
            .with_workspace_roots(vec![])
            .with_rule(parse_rule("Edit(./src/a.rs)", RuleDecision::Allow)),
    );
    assert!(
        engine
            .evaluate(&file_request("edit", root, Path::new("src/a.rs")))
            .is_ask()
    );
}

#[cfg(unix)]
#[test]
fn path_glob_restrictions_match_both_lexical_and_resolved_paths() {
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    std::fs::create_dir_all(root.join("secrets/inner")).expect("secrets directory");
    std::fs::create_dir_all(root.join("docs/inner/deeper")).expect("docs directory");
    std::fs::write(root.join("secrets/key"), "fixture").expect("secret fixture");
    symlink("secrets/key", root.join("link")).expect("link to secret");
    symlink("bridge-target", root.join("bridge")).expect("first bridge link");
    symlink("secrets/inner", root.join("bridge-target")).expect("second bridge link");
    symlink("../docs/inner", root.join("secrets/link")).expect("link from secrets to docs");
    symlink("/etc/passwd", root.join("docs/link")).expect("link outside workspace");
    symlink("page", root.join("docs/local-link")).expect("link inside docs");
    symlink("docs/inner", root.join("via-docs")).expect("link to docs");
    symlink("secrets/key", root.join("lexical-link")).expect("lexical link to secret");
    symlink("inner/deeper", root.join("docs/via-deeper")).expect("link to deeper directory");

    for decision in [RuleDecision::Ask, RuleDecision::Deny] {
        let engine = default_engine(
            root,
            parse_rule("Read(secrets/**)", decision).with_reason("glob restriction"),
        );
        for target in [
            "link",
            "bridge/../missing",
            "secrets/link/../key",
            "via-docs/../lexical-link",
        ] {
            let request = file_request("read", root, Path::new(target));
            let result = engine.evaluate(&request);
            assert_eq!(result.reason(), "glob restriction", "{target}: {result:?}");
            assert_eq!(result.is_deny(), decision == RuleDecision::Deny, "{target}");
        }
        let host = default_engine(root, parse_rule("Read(//etc/passwd)", decision));
        assert!(host.policy().rules[0].matches(&file_request(
            "read",
            root,
            Path::new("docs/link"),
        )));
    }

    let allow = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, root)
            .with_rule(parse_rule("Read(docs/**)", RuleDecision::Allow)),
    );
    let external = file_request("read", root, Path::new("docs/link"));
    assert!(!allow.policy().rules[0].matches(&external));
    assert!(allow.evaluate(&external).is_ask());
    let external = file_request("read", root, Path::new("docs/via-deeper/../link"));
    assert!(!allow.policy().rules[0].matches(&external));
    let internal = file_request("read", root, Path::new("docs/local-link"));
    assert!(allow.policy().rules[0].matches(&internal));
    assert!(allow.evaluate(&internal).is_allow());
}

#[cfg(unix)]
#[test]
fn path_glob_resolves_symlinked_rule_roots_and_fixed_prefixes() {
    use std::os::unix::fs::symlink;

    let parent = tempfile::tempdir().expect("workspace parent");
    let root = parent.path().join("real");
    std::fs::create_dir(&root).expect("workspace");
    let alias = parent.path().join("alias");
    symlink(&root, &alias).expect("symlinked workspace");
    let read = file_request("read", &alias, &root.join("secrets/key"));
    let engine = default_engine(&alias, parse_rule("Read(secrets/**)", RuleDecision::Deny));
    assert!(engine.evaluate(&read).is_deny());
    let engine = default_engine(&alias, parse_rule("Read(secrets/**)", RuleDecision::Allow));
    assert!(engine.policy().rules[0].matches(&read));

    let canonical_parent = parent.path().canonicalize().expect("real parent");
    let mut spec = format!("Read(/{}/alias/secrets/**)", canonical_parent.display());
    let engine = default_engine(&root, parse_rule(&spec, RuleDecision::Deny));
    assert!(engine.evaluate(&read).is_deny(), "{spec}");

    spec = format!("Read(/{}/alias/secrets/*)", canonical_parent.display());
    let engine = default_engine(&root, parse_rule(&spec, RuleDecision::Deny));
    assert!(engine.evaluate(&read).is_deny(), "{spec}");
}

#[test]
fn invalid_glob_patterns_are_rejected() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let root = workspace.path();
    let read = file_request("read", root, &outside.path().join("unrelated.rs"));
    let write = file_request("write", root, &outside.path().join("unrelated.rs"));
    let too_many_bytes = "x".repeat(1025);
    let too_many_segments = "x/".repeat(64) + "x";
    let invalid = [
        "!src/**",
        "#src",
        "src/../x",
        r"src\x",
        "/",
        "./",
        "~/",
        "//",
        &too_many_bytes,
        &too_many_segments,
    ];
    for source in invalid.into_iter().chain([""]) {
        let diagnostic = parse_glob(source, vec![ActionKind::Read]).expect_err("invalid pattern");
        assert_eq!(diagnostic.code, "invalid-glob", "{source:?}");
    }
    for source in invalid {
        for (spec, has_tool) in [
            (format!("Read({source})"), true),
            (format!("glob:actions=read:{source}"), false),
        ] {
            for decision in [RuleDecision::Deny, RuleDecision::Ask, RuleDecision::Allow] {
                let outcome = parse_rule_spec(&spec, decision);
                assert_eq!(outcome.diagnostics.len(), 1, "{spec}");
                let diagnostic = &outcome.diagnostics[0];
                assert_eq!(diagnostic.code, "invalid-glob", "{spec}");
                let policy = PermissionPolicy::new(PermissionMode::Workspace, root);
                if decision == RuleDecision::Allow {
                    assert_eq!(diagnostic.disposition.as_str(), "dropped", "{spec}");
                    assert_eq!(diagnostic.severity, RuleSeverity::Warning, "{spec}");
                    assert_eq!(outcome.rule, None, "{spec}");
                    assert!(PermissionEngine::new(policy).evaluate(&read).is_ask());
                    continue;
                }

                assert_eq!(
                    diagnostic.disposition.as_str(),
                    "downgraded-to-tool-wide",
                    "{spec}"
                );
                assert_eq!(diagnostic.severity, RuleSeverity::Error, "{spec}");
                let rule = outcome.rule.expect("restrictive fallback rule");
                if has_tool {
                    assert_eq!(rule, PermissionRule::tool("read", decision), "{spec}");
                } else {
                    assert!(matches!(rule, PermissionRule::PathGlob { .. }), "{spec}");
                }
                let rule = rule.with_reason("invalid glob fallback");
                let engine = PermissionEngine::new(policy.with_rule(rule));
                let result = engine.evaluate(&read);
                assert_eq!(result.is_deny(), decision == RuleDecision::Deny, "{spec}");
                assert_eq!(result.is_ask(), decision == RuleDecision::Ask, "{spec}");
                assert!(matches!(
                    result,
                    PermissionDecision::Ask { reason, .. } | PermissionDecision::Deny { reason }
                        if reason == "invalid glob fallback"
                ));
                assert!(engine.evaluate(&write).is_ask(), "{spec}");
            }
        }
    }

    let roots = GlobRoots {
        workspace_root: Some(root),
        home: None,
    };
    let source = "**/[";
    let pattern = parse_glob(source, vec![ActionKind::Write]).expect("pattern before compilation");
    let diagnostic = compile(&pattern, &roots).expect_err("compiler rejection");
    assert_eq!(diagnostic.code, "invalid-glob");
    for decision in [RuleDecision::Deny, RuleDecision::Ask, RuleDecision::Allow] {
        let rule = PermissionRule::path_glob(vec![ActionKind::Write], source, decision)
            .with_reason("glob compiler rejection");
        let engine = default_engine(root, rule);
        let result = engine.evaluate(&write);
        assert_eq!(result.is_deny(), decision == RuleDecision::Deny);
        assert_eq!(result.is_ask(), decision != RuleDecision::Deny);
        assert_eq!(
            matches!(
                result,
                PermissionDecision::Ask { reason, .. } | PermissionDecision::Deny { reason }
                    if reason == "glob compiler rejection"
            ),
            decision != RuleDecision::Allow
        );
    }
}

#[test]
fn execute_requests_use_read_and_write_paths() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    let bash = |command: &str| {
        PermissionRequest::from_tool_call("bash", &json!({"command": command}), root)
    };
    let cat_src = bash("cat src/a.rs");
    let cat_secret = bash("cat secret/a.rs");
    // The shell's read heuristic also collects slash-containing operands. A bare
    // redirection target keeps the request's read and write sets distinct.
    let copy = bash("cat secret/a.rs > output.txt");
    assert_eq!(cat_src.action, ActionKind::Execute);
    assert!(cat_src.paths.is_empty());
    assert!(cat_src.read_paths.contains(&root.join("src/a.rs")));
    assert_eq!(copy.paths, vec![root.join("output.txt")]);
    assert_eq!(copy.read_paths, vec![root.join("secret/a.rs")]);
    for (spec, request, expected) in [
        ("Read(./src/**)", &cat_src, true),
        ("Read(./src/**)", &cat_secret, false),
        ("Read(./secret/**)", &cat_secret, true),
        ("Edit(./src/**)", &cat_src, false),
        ("Read(./secret/**)", &copy, true),
        ("Read(./output.txt)", &copy, false),
        ("Edit(./secret/**)", &copy, false),
        ("Edit(./output.txt)", &copy, true),
    ] {
        assert!(!request.analysis_incomplete, "{request:?}");
        let engine = default_engine(root, parse_rule(spec, RuleDecision::Deny));
        assert_eq!(
            engine.evaluate(request).is_deny(),
            expected,
            "{spec} {request:?}"
        );
    }

    let incomplete = bash(r#"cat "$FILE""#);
    assert!(incomplete.analysis_incomplete);
    let deny = default_engine(root, parse_rule("Read(./unrelated/**)", RuleDecision::Deny));
    let ask = default_engine(
        root,
        parse_rule("Edit(./unrelated/**)", RuleDecision::Ask).with_reason("incomplete glob ask"),
    );
    assert!(deny.evaluate(&incomplete).is_deny());
    assert!(matches!(
        ask.evaluate(&incomplete),
        PermissionDecision::Ask { reason, .. } if reason == "incomplete glob ask"
    ));
    let allow = default_engine(
        root,
        parse_rule("glob:actions=read,write,execute:./**", RuleDecision::Allow),
    );
    for request in [&cat_src, &copy, &incomplete] {
        assert!(allow.evaluate(request).is_ask(), "{request:?}");
    }
}

#[test]
fn rule_paths_do_not_follow_process_cwd() {
    let workspace = tempfile::tempdir().expect("workspace");
    let home = tempfile::tempdir().expect("home");
    let root = workspace.path();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repository root");
    assert!(repo != root);

    for source in ["./src/**", "/src/**", "src/**"] {
        let rule = PermissionRule::path_glob(vec![ActionKind::Write], source, RuleDecision::Allow);
        let engine = default_engine(root, rule);
        let internal = file_request("edit", root, &root.join("src/a.rs"));
        let repository = file_request("edit", root, &repo.join("src/a.rs"));
        assert!(engine.evaluate(&internal).is_allow(), "{source}");
        assert!(engine.evaluate(&repository).is_ask(), "{source}");
    }
    let engine = default_engine(root, parse_rule("Edit(~/x)", RuleDecision::Allow))
        .with_glob_home(Some(home.path().to_path_buf()));
    for (location, allowed) in [(home.path(), true), (root, false), (repo, false)] {
        let request = file_request("edit", root, &location.join("x"));
        assert_eq!(engine.evaluate(&request).is_allow(), allowed);
    }

    for decision in [RuleDecision::Allow, RuleDecision::Deny, RuleDecision::Ask] {
        let policy = PermissionPolicy::new(PermissionMode::Default, root)
            .with_workspace_roots(vec![])
            .with_rule(parse_rule("path:actions=write:./src", decision));
        let engine = PermissionEngine::new(policy);
        let policy = engine.policy();
        let write = file_request("edit", root, &repo.join("src/a.rs"));
        let read = file_request("read", root, &repo.join("src/a.rs"));
        assert_eq!(
            policy.rules[0].matches(&write),
            decision != RuleDecision::Allow
        );
        assert!(!policy.rules[0].matches(&read));
        engine.add_workspace_root(root);
        assert!(!engine.policy().rules[0].matches(&write));
        assert!(engine.policy().rules[0].matches(&file_request(
            "edit",
            root,
            &root.join("src/a.rs"),
        )));
    }
    let policy = PermissionPolicy::new(PermissionMode::Workspace, ".")
        .with_rule(parse_rule("Edit(./src/**)", RuleDecision::Allow));
    let engine = PermissionEngine::new(policy);
    assert!(engine.policy().workspace_roots.is_empty());
    assert!(
        engine
            .evaluate(&file_request("edit", root, &repo.join("src/a.rs")))
            .is_ask()
    );
    let policy = PermissionPolicy::new(PermissionMode::Default, root)
        .with_workspace_roots(vec![])
        .with_rule(PermissionRule::path(repo.join("src"), RuleDecision::Allow));
    assert!(
        PermissionEngine::new(policy)
            .evaluate(&file_request("edit", root, &repo.join("src/a.rs")))
            .is_allow()
    );
}

#[test]
fn path_glob_is_bounded_and_never_panics() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    let roots = GlobRoots {
        workspace_root: Some(root),
        home: None,
    };
    let within_limits = ["界".repeat(341) + "x", "x/".repeat(63) + "x"];
    let over_limits = ["界".repeat(341) + "xx", "x/".repeat(64) + "x"];
    assert_eq!(within_limits[0].len(), 1024);
    assert_eq!(over_limits[0].len(), 1025);
    assert_eq!(within_limits[1].split('/').count(), 64);
    assert_eq!(over_limits[1].split('/').count(), 65);
    for source in within_limits {
        let pattern = parse_glob(&source, vec![ActionKind::Read]).expect("pattern at limit");
        let compiled = compile(&pattern, &roots).expect("compiled pattern at limit");
        assert!(compiled.matches_path(&root.join(source)));
    }
    for source in over_limits {
        let diagnostic =
            parse_glob(&source, vec![ActionKind::Read]).expect_err("pattern over limit");
        assert_eq!(diagnostic.code, "invalid-glob");
    }

    let pattern = parse_glob("./src/**", vec![ActionKind::Read]).expect("src pattern");
    let compiled = compile(&pattern, &roots).expect("compiled src pattern");
    let other_root = tempfile::tempdir().expect("outside workspace");
    assert!(compiled.matches_path(&root.join("src/a.rs")));
    assert!(compiled.matches_path(&root.join("src").join("a".repeat(32_768))));
    assert!(!compiled.matches_path(&root.join("x".repeat(32_768))));
    assert!(!compiled.matches_path(&other_root.path().join("src/a.rs")));
    assert!(compiled.matches_path(&root.join("src/../src/a.rs")));
    assert!(!compiled.matches_path(root));
    assert!(!compiled.matches_path(Path::new("")));
}
