//! 第 5 周技能扩展：frontmatter、条件可见性、预算、激活与 `skill` 工具。

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{TimeZone, Utc};
use kiana_core::source_info::{
    SourceScope, SyntheticSourceInfoOptions, create_synthetic_source_info,
};
use kiana_policy::ActionKind;
use kiana_policy::PermissionMode;
use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionPolicy, PermissionRequest, PermissionRule,
    RuleDecision,
};
use kiana_resources::skills::activation::{
    SkillActivationSet, evaluate_with_activations, parse_allowed_tools,
};
use kiana_resources::skills::definition::{
    SkillArgument, SkillContext, SkillDefinition, SkillMetadata, list_skill_directory,
    load_skill_definition_from_file, paths_match, skill_visible_for_model,
};
use kiana_resources::skills::prompt::{
    SkillReader, format_skill_definitions_for_prompt,
    format_skill_definitions_for_prompt_with_missing, format_skills_for_prompt,
    skill_index_budget_chars,
};
use kiana_resources::skills::tool::{SkillTool, create_skill_tool_definition};
use kiana_resources::skills::{
    Skill, SkillActivation, SkillDependencyContext, SkillRequirements, command_in_path,
    detect_mcp_servers, skill_content_hash, skill_definition_hash, skill_file_hash,
    skill_file_snapshot,
};
use serde_json::json;

fn skill(name: &str, description: &str, source: &str, scope: SourceScope) -> Skill {
    Skill {
        name: name.to_string(),
        description: description.to_string(),
        file_path: format!("/skills/{name}/SKILL.md"),
        base_dir: format!("/skills/{name}"),
        source_info: create_synthetic_source_info(
            &format!("/skills/{name}/SKILL.md"),
            SyntheticSourceInfoOptions {
                source: source.to_string(),
                scope: Some(scope),
                ..Default::default()
            },
        ),
        disable_model_invocation: false,
    }
}

fn definition(name: &str, description: &str, metadata: SkillMetadata) -> SkillDefinition {
    SkillDefinition {
        skill: skill(name, description, "local", SourceScope::User),
        metadata,
        content: format!("body of {name}"),
    }
}

fn write_skill(dir: &std::path::Path, frontmatter: &str, body: &str) {
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("scripts/run.sh"), "#!/bin/sh\necho hi\n").unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n{body}"),
    )
    .unwrap();
}

#[test]
fn parses_extended_frontmatter_and_keeps_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("builder");
    write_skill(
        &skill_dir,
        r#"name: builder
description: Build things.
allowed-tools:
  - "Bash(git status)"
  - "Read(src/**)"
model: opus
effort: high
context: fork
agent: reviewer
hooks:
  PreToolUse:
    - matcher: Bash
      hooks: [{type: command, command: echo hi}]
paths: src/**/*.rs
user-invocable: false
arguments:
  - name: topic
    required: true
    description: What to build
argument-hint: "<topic>"
"#,
        "\n# Builder\n\nBuild `$ARGUMENTS` now.\n",
    );
    let file = skill_dir.join("SKILL.md").to_string_lossy().into_owned();
    let (definition, diagnostics) = load_skill_definition_from_file(&file, "test");
    let definition = definition.expect("valid skill");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(definition.name(), "builder");
    assert_eq!(definition.skill.description, "Build things.");
    assert_eq!(
        definition.metadata.allowed_tools,
        vec!["Bash(git status)", "Read(src/**)"]
    );
    assert_eq!(definition.metadata.model.as_deref(), Some("opus"));
    assert_eq!(definition.metadata.effort.as_deref(), Some("high"));
    assert_eq!(definition.metadata.context, SkillContext::Fork);
    assert_eq!(definition.metadata.agent.as_deref(), Some("reviewer"));
    assert!(definition.metadata.hooks.is_some());
    assert_eq!(definition.metadata.paths, vec!["src/**/*.rs"]);
    assert!(!definition.metadata.user_invocable);
    assert_eq!(
        definition.metadata.argument_hint.as_deref(),
        Some("<topic>")
    );
    assert_eq!(
        definition.metadata.arguments,
        vec![SkillArgument {
            name: "topic".to_string(),
            required: true,
            description: Some("What to build".to_string()),
        }]
    );
    assert!(definition.content.contains("Build `$ARGUMENTS` now."));
    assert!(!definition.content.contains("---"));
}

#[test]
fn paths_gate_model_visibility_until_a_matching_file_is_touched() {
    let metadata = SkillMetadata {
        paths: vec!["src/**/*.rs".to_string()],
        ..SkillMetadata::default()
    };
    let definition = definition("rust-helper", "Rust helpers.", metadata);
    assert!(!skill_visible_for_model(&definition, &[]));
    assert!(!skill_visible_for_model(
        &definition,
        &[PathBuf::from("docs/readme.md")]
    ));
    assert!(skill_visible_for_model(
        &definition,
        &[PathBuf::from("src/lib.rs")]
    ));
    assert!(paths_match(
        &["src/**/*.rs".to_string()],
        &[PathBuf::from("src/deep/mod.rs")]
    ));
}

#[test]
fn disable_model_invocation_hides_skill_regardless_of_paths() {
    let mut definition = definition("hidden", "Hidden.", SkillMetadata::default());
    definition.metadata.disable_model_invocation = true;
    assert!(!skill_visible_for_model(&definition, &[]));
}

#[test]
fn budget_scales_with_context_window_and_defaults_to_8000() {
    assert_eq!(skill_index_budget_chars(None), 8_000);
    assert_eq!(skill_index_budget_chars(Some(200_000)), 8_000);
    assert_eq!(skill_index_budget_chars(Some(100_000)), 4_000);
}

#[test]
fn budget_truncation_is_deterministic_and_keeps_bundled_full() {
    let long = "x".repeat(400);
    let mut bundled = definition("bundled-skill", &long, SkillMetadata::default());
    bundled.skill.source_info = create_synthetic_source_info(
        "builtin:bundled-skill",
        SyntheticSourceInfoOptions {
            source: "builtin".to_string(),
            scope: Some(SourceScope::Temporary),
            ..Default::default()
        },
    );
    let normal: Vec<SkillDefinition> = (0..6)
        .map(|index| definition(&format!("skill{index}"), &long, SkillMetadata::default()))
        .collect();
    let mut definitions = normal;
    definitions.push(bundled);

    let first = format_skill_definitions_for_prompt(&definitions, SkillReader::Read, 1_200, &[]);
    let second = format_skill_definitions_for_prompt(&definitions, SkillReader::Read, 1_200, &[]);
    assert_eq!(first, second, "truncation must be deterministic");
    assert!(
        first.chars().count() <= 1_200,
        "budget exceeded: {} chars",
        first.chars().count()
    );
    assert!(
        first.contains(&long),
        "bundled description must not be truncated"
    );
    // 非 bundled 至少保留 name/location（可能只剩名字）。
    assert!(first.contains("<name>skill0</name>"));
}

#[test]
fn legacy_skill_formatter_still_matches_existing_contract() {
    let result = format_skills_for_prompt(
        &[skill(
            "test-skill",
            "A test skill.",
            "test",
            SourceScope::User,
        )],
        SkillReader::Read,
    );
    assert!(result.contains("    <description>A test skill.</description>"));
    assert!(result.contains("    <location>/skills/test-skill/SKILL.md</location>"));
}

#[test]
fn allowed_tools_parse_into_precise_permission_rules() {
    let parsed = parse_allowed_tools(&[
        "Bash(git status)".to_string(),
        "Bash(rm -rf build:*)".to_string(),
        "Read(src/**)".to_string(),
        "mcp__docs__search".to_string(),
        "Bash(broken".to_string(),
    ]);
    assert_eq!(parsed.rules.len(), 4);
    assert_eq!(parsed.invalid, vec!["Bash(broken"]);

    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "."));
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        ".",
    );
    let now = Utc::now();
    let activations = SkillActivationSet::new();
    assert!(engine.evaluate(&request).is_ask());
    let behavior = evaluate_with_activations(&engine, &activations, &request, now);
    assert!(behavior.is_ask());

    let activation = SkillActivation {
        skill_name: "git".to_string(),
        permission_rules: parsed.rules.clone(),
        allowed_tools: vec!["Bash(git status)".to_string()],
        invalid_allowed_tools: Vec::new(),
        hooks: None,
        agent_scope: None,
        expires_at: None,
        context: SkillContext::Inline,
        model: None,
        effort: None,
    };
    activations.activate(activation);
    let allowed = evaluate_with_activations(&engine, &activations, &request, now);
    assert!(
        matches!(allowed, PermissionDecision::Allow { .. }),
        "{allowed:?}"
    );

    // deny 永远优先。
    let deny_engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, ".").with_rule(PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Deny,
        )),
    );
    let denied = evaluate_with_activations(&deny_engine, &activations, &request, now);
    assert!(
        matches!(denied, PermissionDecision::Deny { .. }),
        "{denied:?}"
    );

    // 激活结束后恢复 Ask。
    assert!(activations.revoke("git"));
    let after = evaluate_with_activations(&engine, &activations, &request, now);
    assert!(after.is_ask(), "{after:?}");
}

#[test]
fn allowed_tools_use_unified_parser() {
    let parsed = parse_allowed_tools(
        &[
            "Bash(git status:*)",
            "Read(./src/**)",
            "Edit(src/**)",
            "WebFetch(domain:example.com)",
            "Task(**)",
            "Read(../secret/**)",
        ]
        .map(String::from),
    );
    assert_eq!(parsed.rules.len(), 4);
    assert_eq!(parsed.invalid, vec!["Task(**)", "Read(../secret/**)"]);
    assert!(matches!(
        &parsed.rules[0],
        PermissionRule::CommandPrefix { tokens, .. } if tokens == &["git", "status"]
    ));
    assert!(matches!(
        &parsed.rules[1],
        PermissionRule::PathGlob { pattern, .. }
            if pattern.source() == "./src/**" && pattern.actions() == [ActionKind::Read].as_slice()
    ));
    assert!(matches!(
        &parsed.rules[2],
        PermissionRule::PathGlob { pattern, .. }
            if pattern.source() == "src/**" && pattern.actions() == [ActionKind::Write].as_slice()
    ));
    assert!(matches!(
        &parsed.rules[3],
        PermissionRule::Domain { host, .. } if host == "example.com"
    ));

    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root));
    let request = PermissionRequest::from_tool_call(
        "edit",
        &json!({"path": root.join("src/lib.rs").to_string_lossy()}),
        root,
    );
    let activations = SkillActivationSet::new();
    let now = Utc::now();
    assert!(engine.evaluate(&request).is_ask());
    assert!(evaluate_with_activations(&engine, &activations, &request, now).is_ask());

    let allowed_tools = vec!["Edit(src/**)".into()];
    let parsed = parse_allowed_tools(&allowed_tools);
    activations.activate(SkillActivation {
        skill_name: "edit-src".into(),
        permission_rules: parsed.rules,
        allowed_tools,
        invalid_allowed_tools: parsed.invalid,
        hooks: None,
        agent_scope: None,
        expires_at: None,
        context: SkillContext::Inline,
        model: None,
        effort: None,
    });
    assert!(evaluate_with_activations(&engine, &activations, &request, now).is_allow());

    let outside_glob = PermissionRequest::from_tool_call(
        "edit",
        &json!({"path": root.join("other/x.rs").to_string_lossy()}),
        root,
    );
    assert!(evaluate_with_activations(&engine, &activations, &outside_glob, now).is_ask());
}

#[test]
fn expired_activation_no_longer_allows() {
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "."));
    let parsed = parse_allowed_tools(&["Bash(git status)".to_string()]);
    let before = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    let after = Utc.with_ymd_and_hms(2026, 1, 1, 0, 30, 0).unwrap();
    let activations = SkillActivationSet::new();
    activations.activate(SkillActivation {
        skill_name: "git".to_string(),
        permission_rules: parsed.rules,
        allowed_tools: vec![],
        invalid_allowed_tools: vec![],
        hooks: None,
        agent_scope: None,
        expires_at: Some(before + chrono::Duration::minutes(10)),
        context: SkillContext::Inline,
        model: None,
        effort: None,
    });
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        ".",
    );
    assert!(evaluate_with_activations(&engine, &activations, &request, before).is_allow());
    assert!(evaluate_with_activations(&engine, &activations, &request, after).is_ask());
    assert_eq!(activations.prune_expired(after), 1);
}

#[test]
fn skill_tool_validates_arguments_escapes_body_and_lists_files() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("builder");
    write_skill(
        &skill_dir,
        r#"name: builder
description: Build things.
allowed-tools:
  - "Bash(git status)"
arguments:
  - name: topic
    required: true
"#,
        "\nBuild <script>alert(1)</script> for $topic then $ARGUMENTS.\n",
    );
    let file = skill_dir.join("SKILL.md").to_string_lossy().into_owned();
    let (definition, _) = load_skill_definition_from_file(&file, "test");
    let definition = definition.expect("skill");
    assert_eq!(
        list_skill_directory(skill_dir.as_path()),
        vec!["SKILL.md", "scripts/run.sh"]
    );

    let tool = SkillTool::new(vec![definition]);
    let missing = tool.invoke("builder", None).expect_err("required");
    assert!(
        missing.contains("Missing required argument \"topic\""),
        "{missing}"
    );
    let unknown = tool
        .invoke(
            "builder",
            Some(
                &serde_json::json!({"nope": "x"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .expect_err("unknown");
    assert!(unknown.contains("Unknown argument \"nope\""));
    assert!(tool.invoke("ghost", None).is_err());

    let args = serde_json::json!({"topic": "<MCP>"});
    let outcome = tool.invoke("builder", args.as_object()).expect("invoke");
    assert!(outcome.content.contains("<skill name=\"builder\""));
    assert!(outcome.content.contains("scripts/run.sh"));
    // 正文与参数都被转义，伪造标签无法跳出 skill 边界。
    assert!(!outcome.content.contains("<script>"));
    assert!(outcome.content.contains("&lt;script&gt;"));
    assert!(outcome.content.contains("&lt;MCP&gt;"));
    assert_eq!(outcome.activation.skill_name, "builder");
    assert_eq!(outcome.activation.permission_rules.len(), 1);
    assert_eq!(tool.active_activations(Utc::now()).len(), 1);

    assert!(tool.deactivate("builder"));
    assert!(tool.active_activations(Utc::now()).is_empty());

    // 会话结束同样撤销。
    tool.invoke("builder", args.as_object())
        .expect("invoke again");
    tool.end_session();
    assert!(tool.active_activations(Utc::now()).is_empty());
}

#[test]
fn skill_tool_substitutes_only_placeholders_from_the_original_body() {
    let mut builder = definition(
        "builder",
        "Build things.",
        SkillMetadata {
            arguments: vec![SkillArgument::named("name"), SkillArgument::named("team")],
            ..Default::default()
        },
    );
    builder.content = "[$1][${1}][$name][${name}][$team][${2}][$ARGUMENTS][$10][$unknown]".into();
    let tool = SkillTool::new(vec![builder]);
    let args = json!({"name": "$2", "team": "${name} $ARGUMENTS"});
    let outcome = tool.invoke("builder", args.as_object()).unwrap();
    assert!(outcome.content.contains(
        "[$2][$2][$2][$2][${name} $ARGUMENTS][${name} $ARGUMENTS][$2 ${name} $ARGUMENTS][$10][$unknown]"
    ));
}

#[test]
fn skill_tool_preserves_quoted_and_free_text_user_arguments() {
    let mut named = definition(
        "named",
        "Named arguments.",
        SkillMetadata {
            arguments: ["release-title", "team", "comment", "optional"]
                .into_iter()
                .map(SkillArgument::named)
                .collect(),
            ..Default::default()
        },
    );
    named.content = "[$release-title][${team}][${comment}][${optional}]".into();
    let mut free = definition("free", "Free text.", SkillMetadata::default());
    free.content = "[${1}][$ARGUMENTS]".into();
    let tool = SkillTool::new(vec![named, free]);
    let outcome = tool
        .invoke_user(
            "named",
            r#"--release-title "Milestone A" team='Release Team' "Text with spaces" """#,
        )
        .unwrap();
    assert!(
        outcome
            .content
            .contains("[Milestone A][Release Team][Text with spaces][]")
    );

    let outcome = tool.invoke_user("free", "'several words'  $1").unwrap();
    assert!(
        outcome
            .content
            .contains("[several words][&apos;several words&apos;  $1]")
    );
}

#[test]
fn skill_tool_rejects_disable_model_invocation_and_builds_a_definition() {
    let mut definition = definition("hidden", "Hidden.", SkillMetadata::default());
    definition.metadata.disable_model_invocation = true;
    let tool = Arc::new(SkillTool::new(vec![definition]));
    let error = tool
        .invoke("hidden", None)
        .expect_err("model invocation disabled");
    assert!(error.contains("disable-model-invocation"));
    let tool_definition = create_skill_tool_definition(tool);
    assert_eq!(tool_definition.name, "skill");
    assert_eq!(
        tool_definition.parameters["required"],
        serde_json::json!(["name"])
    );
}

#[test]
fn skill_allow_rules_respect_host_checks_and_work_without_prompting() {
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    let now = Utc::now();
    let request = |tool, args| PermissionRequest::from_tool_call(tool, &args, &cwd);
    let write = |path| request("write", serde_json::json!({"path": path}));
    let bash = |command| request("bash", serde_json::json!({"command": command}));
    let make_activation = |rules| SkillActivation {
        skill_name: "fixture".into(),
        permission_rules: rules,
        allowed_tools: Vec::new(),
        invalid_allowed_tools: Vec::new(),
        hooks: None,
        agent_scope: None,
        expires_at: None,
        context: SkillContext::Inline,
        model: None,
        effort: None,
    };
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({
            "mode": "default", "ask": ["Write(reviewed.txt)", "Read(reviewed.txt)"],
            "denyInsteadOfPrompting": true
        })),
        &Default::default(),
    )
    .unwrap();
    let active = SkillActivationSet::new();
    active.activate(make_activation(
        parse_allowed_tools(&["Write", "Bash"].map(String::from)).rules,
    ));
    for call in [
        write(".git/fixture"),
        write(".kiana/fixture"),
        write("reviewed.txt"),
        bash("echo test > .kiana/fixture"),
        bash("cat reviewed.txt"),
        bash("echo 'unfinished"),
    ] {
        let decision = evaluate_with_activations(&engine, &active, &call, now);
        assert!(decision.is_deny(), "{call:?}: {decision:?}");
    }
    for call in [write("new.txt"), bash("printf fixture")] {
        let decision = evaluate_with_activations(&engine, &active, &call, now);
        assert!(decision.is_allow(), "{call:?}: {decision:?}");
    }

    let compound = bash("printf first && printf second");
    assert!(!compound.simple_command);
    active.activate(make_activation(vec![PermissionRule::exact_command(
        compound.command.as_deref().unwrap(),
        RuleDecision::Allow,
    )]));
    assert!(active.allows(&engine, &compound, now).is_none());
    assert!(evaluate_with_activations(&engine, &active, &compound, now).is_deny());
}

#[test]
fn omitted_index_finds_budget_drops_without_changing_original_prompt() {
    use kiana_resources::skills::retrieval::build_skill_index;
    for n in [8, 30, 80] {
        let mut entries: Vec<_> = (0..n)
            .map(|i| {
                definition(
                    &format!("other-{i}"),
                    "General container review and service checklist.",
                    SkillMetadata::default(),
                )
            })
            .collect();
        entries.push(definition(
            "kubernetes-audit",
            "Kubernetes cluster security audit",
            SkillMetadata::default(),
        ));
        for _ in 0..entries.len() {
            let index = build_skill_index(&entries, SkillReader::Read, 700, &[], None, |_| true);
            let original =
                format_skill_definitions_for_prompt(&entries, SkillReader::Read, 700, &[]);
            assert_eq!(index.prompt, original);
            let found = index.search(&entries, "kubernetes security audit", &[], None, |_| true);
            if !original.contains("<name>kubernetes-audit</name>") {
                assert!(found.iter().any(|item| item.name == "kubernetes-audit"));
            } else {
                assert!(!found.iter().any(|item| item.name == "kubernetes-audit"));
            }
            assert!(
                index
                    .search(&entries, "volcanic seismology", &[], None, |_| true)
                    .is_empty()
            );
            assert_eq!(
                found,
                index.search(&entries, "kubernetes security audit", &[], None, |_| true)
            );
            assert!(found.len() <= 3);
            entries.rotate_left(1);
        }
    }
}

#[test]
fn omitted_search_rechecks_visibility_paths_permissions_and_ambiguous_identity() {
    use kiana_resources::skills::retrieval::build_skill_index;
    let mut path_skill = definition(
        "database",
        "数据库迁移和备份",
        SkillMetadata {
            paths: vec!["src/**/*.rs".into()],
            ..SkillMetadata::default()
        },
    );
    let mut hidden = definition("hidden", "数据库迁移隐藏", SkillMetadata::default());
    hidden.metadata.disable_model_invocation = true;
    let mut hidden_skill = definition("hidden-legacy", "数据库迁移隐藏", SkillMetadata::default());
    hidden_skill.skill.disable_model_invocation = true;
    let mut bundled = definition("core-skill", "内置数据库迁移说明", SkillMetadata::default());
    bundled.skill.source_info.source = "builtin".into();
    let mut entries = vec![path_skill.clone(), hidden, hidden_skill, bundled];
    let touched = [PathBuf::from("src/main.rs")];
    let index = build_skill_index(&entries, SkillReader::Read, 1, &touched, None, |_| true);
    assert_eq!(index.omitted_count(), 1);
    assert!(index.prompt.contains("<name>core-skill</name>"));
    let matches = index.search(&entries, "数据库迁移", &touched, None, |_| true);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "database");
    assert!(!matches[0].description.contains("body of"));
    assert!(
        index
            .search(&entries, "数据库迁移", &[], None, |_| true)
            .is_empty()
    );
    assert!(
        index
            .search(&entries, "数据库迁移", &touched, None, |_| false)
            .is_empty()
    );
    let denied_at_build =
        build_skill_index(&entries, SkillReader::Read, 1, &touched, None, |_| false);
    assert_eq!(denied_at_build.omitted_count(), 0);
    assert!(denied_at_build.prompt.is_empty());
    entries[0].skill.file_path.push_str(".moved");
    assert!(
        index
            .search(&entries, "数据库迁移", &touched, None, |_| true)
            .is_empty()
    );
    entries[0] = path_skill.clone();
    path_skill.metadata.disable_model_invocation = true;
    entries[0] = path_skill.clone();
    assert!(
        index
            .search(&entries, "数据库迁移", &touched, None, |_| true)
            .is_empty()
    );
    path_skill.metadata.disable_model_invocation = false;
    entries[0] = path_skill.clone();
    entries.push(path_skill);
    assert!(
        index
            .search(&entries, "数据库迁移", &touched, None, |_| true)
            .is_empty()
    );
}

#[test]
fn omitted_lookup_limits_and_ranks_chinese_and_english_matches() {
    use kiana_resources::skills::retrieval::build_skill_index;
    let mut entries: Vec<_> = (0..10)
        .map(|i| {
            definition(
                &format!("database-{i}"),
                "数据库连接检查 database connection",
                SkillMetadata::default(),
            )
        })
        .collect();
    entries.push(definition(
        "database-migration",
        "数据库迁移方案 migration playbook",
        SkillMetadata::default(),
    ));
    let index = build_skill_index(&entries, SkillReader::Read, 1, &[], None, |_| true);
    let chinese = index.search(&entries, "数据库迁移", &[], None, |_| true);
    assert_eq!(chinese[0].name, "database-migration");
    assert_eq!(chinese.len(), 3);
    let english = index.search(&entries, "migration", &[], None, |_| true);
    assert_eq!(english.len(), 1);
    assert_eq!(english[0].name, "database-migration");
    assert!(
        index
            .search(&entries, "the and please", &[], None, |_| true)
            .is_empty()
    );
    assert!(
        index
            .search(&entries, "火山地震", &[], None, |_| true)
            .is_empty()
    );
}

#[test]
fn parses_version_and_requires_and_keeps_legacy_skills_working() {
    let dir = tempfile::tempdir().unwrap();
    let versioned = dir.path().join("versioned");
    write_skill(
        &versioned,
        r#"name: versioned
description: Versioned skill.
version: 1.2.0
requires:
  mcp: [github, slack]
  commands: [git, jq]
  tools: [read, write]
"#,
        "\nVersioned body.\n",
    );
    let file = versioned.join("SKILL.md").to_string_lossy().into_owned();
    let (definition, diagnostics) = load_skill_definition_from_file(&file, "test");
    let definition = definition.expect("valid skill");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(definition.metadata.version.as_deref(), Some("1.2.0"));
    assert_eq!(
        definition.metadata.requires,
        SkillRequirements {
            mcp_servers: vec!["github".to_string(), "slack".to_string()],
            commands: vec!["git".to_string(), "jq".to_string()],
            tools: vec!["read".to_string(), "write".to_string()],
        }
    );

    // 没写 version / requires 的旧技能照常加载，元数据取默认值。
    let legacy = dir.path().join("legacy");
    write_skill(
        &legacy,
        "name: legacy\ndescription: Legacy skill.",
        "\nLegacy body.\n",
    );
    let file = legacy.join("SKILL.md").to_string_lossy().into_owned();
    let (definition, diagnostics) = load_skill_definition_from_file(&file, "test");
    let definition = definition.expect("legacy skill");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(definition.metadata.version, None);
    assert!(definition.metadata.requires.is_empty());
    assert!(definition.metadata.user_invocable);
    assert_eq!(definition.content, "Legacy body.");
}

#[test]
fn requires_accepts_aliases_string_lists_and_ignores_invalid_shapes() {
    let parsed = SkillRequirements::from_value(Some(&json!({
        "mcpServers": "github, slack\nlinear",
        "bins": ["git", "git", "jq"],
        "kianaTools": "read, write",
        "mcp_servers": ["github", "notion"],
    })));
    assert_eq!(
        parsed.mcp_servers,
        vec!["github", "slack", "linear", "notion"]
    );
    assert_eq!(parsed.commands, vec!["git", "jq"]);
    assert_eq!(parsed.tools, vec!["read", "write"]);

    assert!(SkillRequirements::from_value(Some(&json!("github"))).is_empty());
    assert!(SkillRequirements::from_value(Some(&json!({"mcp": 1}))).is_empty());
    assert!(SkillRequirements::from_value(None).is_empty());
}

#[test]
fn dependency_context_reports_missing_mcp_commands_and_tools() {
    let requirements = SkillRequirements {
        mcp_servers: vec!["github_com".to_string(), "slack".to_string()],
        commands: vec!["git".to_string(), "jq".to_string()],
        tools: vec!["read".to_string(), "write".to_string()],
    };
    let context = SkillDependencyContext {
        mcp_servers: vec!["github-com".to_string()],
        commands: vec!["git".to_string()],
        tools: vec!["read".to_string()],
    };
    assert_eq!(
        context.missing(&requirements),
        vec![
            "MCP server slack".to_string(),
            "command jq".to_string(),
            "tool write".to_string(),
        ]
    );

    let complete = SkillDependencyContext {
        mcp_servers: vec!["github_com".to_string(), "slack".to_string()],
        commands: vec!["git".to_string(), "jq".to_string()],
        tools: vec!["read".to_string(), "write".to_string()],
    };
    assert!(complete.missing(&requirements).is_empty());

    assert_eq!(
        detect_mcp_servers([
            "mcp__github__search",
            "mcp__github__list",
            "mcp__slack__post",
            "read",
            "mcp____broken",
        ]),
        vec!["github".to_string(), "slack".to_string()]
    );

    let temp = tempfile::tempdir().unwrap();
    let tool = temp.path().join("fake-tool");
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(command_in_path(tool.to_str().unwrap()));
    assert!(!command_in_path(
        temp.path().join("missing-tool").to_str().unwrap()
    ));
    assert!(!command_in_path("kiana-definitely-missing-command-xyz"));
}

#[test]
fn content_hash_and_file_snapshot_track_version_and_body() {
    let base = skill_content_hash(Some("1.0.0"), "body");
    assert_eq!(base, skill_content_hash(Some("1.0.0"), "body"));
    assert_ne!(base, skill_content_hash(Some("1.1.0"), "body"));
    assert_ne!(base, skill_content_hash(None, "body"));
    assert_ne!(base, skill_content_hash(Some("1.0.0"), "body2"));
    assert_eq!(base.len(), 16);

    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("snap");
    write_skill(
        &skill_dir,
        "name: snap\ndescription: Snapshot skill.\nversion: 2.3.4",
        "\nSnapshot body.\n",
    );
    let file = skill_dir.join("SKILL.md");
    let (definition, _) = load_skill_definition_from_file(file.to_str().unwrap(), "test");
    let definition = definition.expect("skill");
    let snapshot = skill_file_snapshot(&file).expect("snapshot");
    assert_eq!(snapshot.version.as_deref(), Some("2.3.4"));
    assert_eq!(snapshot.hash, skill_definition_hash(&definition));
    assert_eq!(Some(snapshot.hash.clone()), skill_file_hash(&file));
    assert_eq!(
        snapshot.hash,
        skill_content_hash(Some("2.3.4"), &definition.content)
    );
    assert_eq!(skill_file_snapshot(&dir.path().join("missing.md")), None);
    assert_eq!(skill_file_hash(&dir.path().join("missing.md")), None);
}

#[test]
fn prompt_marks_missing_dependencies_without_changing_legacy_output() {
    let legacy = definition("legacy-skill", "Legacy skill.", SkillMetadata::default());
    let needs_mcp = definition(
        "needs-mcp",
        "Needs GitHub MCP.",
        SkillMetadata {
            version: Some("1.0.0".to_string()),
            requires: SkillRequirements {
                mcp_servers: vec!["github".to_string()],
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let definitions = vec![legacy, needs_mcp];

    let marked = format_skill_definitions_for_prompt_with_missing(
        &definitions,
        SkillReader::Read,
        8_000,
        &[],
        None,
        |definition| {
            if definition.name() == "needs-mcp" {
                vec!["MCP server github".to_string()]
            } else {
                Vec::new()
            }
        },
    );
    assert!(
        marked.contains("<missing>MCP server github</missing>"),
        "{marked}"
    );
    assert!(marked.contains("do not select them"), "{marked}");
    assert_eq!(marked.matches("</missing>").count(), 1, "{marked}");

    let legacy_output =
        format_skill_definitions_for_prompt(&definitions, SkillReader::Read, 8_000, &[]);
    let same = format_skill_definitions_for_prompt_with_missing(
        &definitions,
        SkillReader::Read,
        8_000,
        &[],
        None,
        |_| Vec::new(),
    );
    assert_eq!(legacy_output, same);
    assert!(!legacy_output.contains("<missing>"));
    assert!(!legacy_output.contains("do not select them"));
}
