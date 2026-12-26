use super::*;
use crate::subagent::isolation::IsolationMode;
use std::io::Write;

fn write_agent(dir: &Path, file: &str, contents: &str) {
    std::fs::create_dir_all(dir).expect("create dir");
    let mut handle = std::fs::File::create(dir.join(file)).expect("create file");
    handle.write_all(contents.as_bytes()).expect("write");
}

#[test]
fn parses_all_documented_fields() {
    let definition = parse_markdown_definition(
        "---\n\
         name: reviewer\n\
         description: Reviews code\n\
         tools: [read, grep]\n\
         disallowedTools: bash\n\
         model: inherit\n\
         effort: high\n\
         permissionMode: plan\n\
         mcpServers:\n  - slack\n  - github\n\
         hooks:\n  PreToolUse:\n    - matcher: Bash\n\
         skills: pdf, docs\n\
         maxTurns: 7\n\
         memory: project\n\
         background: true\n\
         isolation: worktree\n\
         initialPrompt: Review the diff\n\
         omitClaudeMd: true\n\
         ---\n\
         You review code.\n",
        "reviewer",
        AgentDefinitionSource::Project,
        None,
    )
    .expect("definition parses");
    assert_eq!(definition.name, "reviewer");
    assert_eq!(definition.model, AgentModel::Inherit);
    assert_eq!(definition.effort, Some(AgentEffort::High));
    assert_eq!(definition.permission_mode, Some(PermissionMode::ReadOnly));
    assert_eq!(definition.skills, vec!["pdf", "docs"]);
    assert_eq!(definition.max_turns, Some(7));
    assert_eq!(definition.memory, Some(AgentMemoryScope::Project));
    assert!(definition.background);
    assert_eq!(definition.isolation, IsolationMode::Worktree);
    assert_eq!(
        definition.initial_prompt.as_deref(),
        Some("Review the diff")
    );
    assert!(definition.omit_claude_md);
    assert_eq!(definition.mcp_servers.len(), 2);
    assert!(matches!(
        definition.mcp_servers[0],
        AgentMcpServer::Reference(_)
    ));
}

#[test]
fn parses_declared_stages() {
    let definition = parse_markdown_definition(
        "---\n\
         name: pipeline\n\
         description: Sequential workflow\n\
         stages:\n  - name: plan\n    owner: planner\n    produces: [plan]\n  - name: implement\n    consumes: [plan]\n    produces: [changed_files]\n    exitCriteria: file:README.md exists\n    budget:\n      maxTurns: 12\n      tokenBudget: 200000\n      timeoutSeconds: 600\n---\n\
         Run the pipeline.\n",
        "pipeline",
        AgentDefinitionSource::Project,
        None,
    )
    .expect("definition parses");
    let stages = definition.stages.expect("stages");
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0].name, "plan");
    assert_eq!(stages[0].owner.as_deref(), Some("planner"));
    assert_eq!(stages[0].produces, vec![StageArtifact::Plan]);
    assert_eq!(stages[1].consumes, vec![StageArtifact::Plan]);
    assert_eq!(stages[1].produces, vec![StageArtifact::ChangedFiles]);
    assert_eq!(
        stages[1].exit_criteria,
        vec!["file:README.md exists"],
        "a scalar exit criterion keeps its spaces"
    );
    assert_eq!(stages[1].budget.max_turns, Some(12));
    assert_eq!(stages[1].budget.token_budget, Some(200_000));
    assert_eq!(stages[1].budget.timeout_seconds, Some(600));
}

#[test]
fn parses_stages_from_json_definitions() {
    let definition = parse_json_definition(
        "pipeline",
        &serde_json::json!({
            "description": "Sequential workflow",
            "prompt": "Run the pipeline.",
            "stages": [
                {"name": "verify", "produces": ["review_findings"]}
            ]
        }),
        AgentDefinitionSource::Flag,
    )
    .expect("definition parses");
    let stages = definition.stages.expect("stages");
    assert_eq!(stages[0].produces, vec![StageArtifact::ReviewFindings]);
}

#[test]
fn null_stages_means_no_stages() {
    let definition = parse_json_definition(
        "pipeline",
        &serde_json::json!({
            "description": "Sequential workflow",
            "prompt": "Run the pipeline.",
            "stages": null
        }),
        AgentDefinitionSource::Flag,
    )
    .expect("explicit null stages must be treated as absent");
    assert!(definition.stages.is_none());
}

/// Phase 4：`id` / `revision` / `kind` / `capabilities` 是可选 facet；旧文件
/// （无 schemaVersion）保持可读，声明 `schemaVersion: 1` 却使用 facet 时
/// fail closed，写出所需版本由 `write_schema_version()` 报告。
#[test]
fn profile_facets_are_parsed_and_version_gated() {
    let definition = parse_markdown_definition(
        "---\ndescription: Planner\nid: planner\nrevision: 3\nkind: planner\ncapabilities: [plan, review]\nschemaVersion: 2\n---\nprompt",
        "planner",
        AgentDefinitionSource::Project,
        None,
    )
    .expect("facets parse");
    assert_eq!(definition.id.as_deref(), Some("planner"));
    assert_eq!(definition.revision, Some(3));
    assert_eq!(definition.kind.as_deref(), Some("planner"));
    assert_eq!(definition.capabilities, vec!["plan", "review"]);
    assert_eq!(definition.schema_version, Some(2));
    assert_eq!(definition.write_schema_version(), 2);

    // 旧文件保持可读。
    let legacy = parse_markdown_definition(
        "---\ndescription: legacy\n---\nprompt",
        "legacy",
        AgentDefinitionSource::Project,
        None,
    )
    .expect("old definitions stay readable");
    assert!(legacy.id.is_none() && legacy.capabilities.is_empty());
    assert_eq!(legacy.write_schema_version(), 1);

    let error = parse_markdown_definition(
        "---\ndescription: x\nid: p\nschemaVersion: 1\n---\nprompt",
        "p",
        AgentDefinitionSource::Project,
        None,
    )
    .unwrap_err();
    assert!(error.contains("schemaVersion 2"), "{error}");

    let error = parse_markdown_definition(
        "---\ndescription: x\ncapabilities: [plan, plan]\n---\nprompt",
        "p",
        AgentDefinitionSource::Project,
        None,
    )
    .unwrap_err();
    assert!(error.contains("repeats `plan`"), "{error}");

    let definition = parse_json_definition(
        "json",
        &serde_json::json!({
            "description": "x",
            "prompt": "p",
            "id": "json-id",
            "capabilities": ["review"]
        }),
        AgentDefinitionSource::Flag,
    )
    .expect("json facets parse");
    assert_eq!(definition.id.as_deref(), Some("json-id"));
    assert_eq!(definition.capabilities, vec!["review"]);
}

#[test]
fn rejects_invalid_stage_declarations() {
    let cases = [
        (
            "stages:\n  - name: plan\n    produces: [unknown]\n",
            "unknown artifact",
        ),
        (
            "stages:\n  - name: plan\n    consumes: [plan]\n    produces: [plan]\n",
            "before any earlier stage produces it",
        ),
        (
            "stages:\n  - name: plan\n    produces: [plan]\n  - name: plan\n    produces: [changed_files]\n",
            "duplicate stage name",
        ),
        (
            "isolation: worktree\nstages:\n  - name: plan\n    produces: [plan]\n",
            "must be `shared`",
        ),
        (
            "stages:\n  - name: plan\n    produces: []\n",
            "must produce at least one artifact",
        ),
    ];
    for (fields, expected) in cases {
        let text =
            format!("---\nname: pipeline\ndescription: Sequential workflow\n{fields}---\nBody\n");
        let error =
            parse_markdown_definition(&text, "pipeline", AgentDefinitionSource::Project, None)
                .expect_err("invalid stages must be rejected");
        assert!(
            error.contains(expected),
            "{error} does not contain {expected}"
        );
    }
}

#[test]
fn name_defaults_to_file_stem() {
    let definition = parse_markdown_definition(
        "---\ndescription: Does things\n---\nBody\n",
        "from-file",
        AgentDefinitionSource::User,
        None,
    )
    .expect("definition parses");
    assert_eq!(definition.name, "from-file");
}

#[test]
fn unknown_field_is_an_error() {
    let error = parse_markdown_definition(
        "---\ndescription: test\nsurprise: true\n---\nBody\n",
        "x",
        AgentDefinitionSource::User,
        None,
    )
    .unwrap_err();
    assert!(
        error.contains("unknown frontmatter field `surprise`"),
        "{error}"
    );
}

#[test]
fn load_continues_after_one_bad_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("agents");
    write_agent(
        &dir,
        "good.md",
        "---\ndescription: good agent\n---\nGood prompt\n",
    );
    write_agent(
        &dir,
        "bad.md",
        "---\ndescription: bad agent\nunknownField: 1\n---\nBad prompt\n",
    );
    write_agent(&dir, "broken.md", "---\ndescription: broken\n---\n");
    let mut loader = AgentDefinitionLoader::new();
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::Project,
        &dir,
    ));
    let report = loader.load();
    assert!(report.get("good").is_some(), "good file still loads");
    assert!(report.get("bad").is_none());
    assert!(report.get("broken").is_none());
    assert_eq!(report.scanned_files, 3);
    assert_eq!(report.errors.len(), 2);
    assert!(
        report
            .errors
            .iter()
            .any(|error| error.message.contains("unknown"))
    );
}

#[test]
fn default_roots_include_project_agents_only_when_trusted() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cwd = temp.path();
    let project_dir = cwd.join(".kiana").join("agents");
    write_agent(
        &project_dir,
        "wp07_probe.md",
        "---\ndescription: WP07 trust probe\n---\nprobe body\n",
    );

    let untrusted = AgentDefinitionLoader::with_default_roots(cwd, false);
    assert!(
        untrusted
            .roots
            .iter()
            .any(|root| root.source == AgentDefinitionSource::User)
    );
    #[cfg(unix)]
    assert!(
        untrusted
            .roots
            .iter()
            .any(|root| root.source == AgentDefinitionSource::Policy)
    );
    let report = untrusted.load();
    assert!(report.get("wp07_probe").is_none());
    assert_eq!(
        report.skipped[0].reason,
        AgentDefinitionSkipReason::UntrustedProject
    );

    let trusted = AgentDefinitionLoader::with_default_roots(cwd, true);
    let project_root = trusted
        .roots
        .iter()
        .find(|root| root.source == AgentDefinitionSource::Project)
        .expect("trusted project root exists");
    assert_eq!(project_root.dir, project_dir);
    assert!(
        trusted
            .roots
            .iter()
            .any(|root| root.source == AgentDefinitionSource::User)
    );
    #[cfg(unix)]
    assert!(
        trusted
            .roots
            .iter()
            .any(|root| root.source == AgentDefinitionSource::Policy)
    );
    let report = trusted.load();
    let definition = report
        .get("wp07_probe")
        .expect("trusted project definition loads");
    assert_eq!(definition.source, AgentDefinitionSource::Project);
}

#[test]
fn source_precedence_is_fixed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let plugin = temp.path().join("plugin");
    let user = temp.path().join("user");
    let project = temp.path().join("project");
    let policy = temp.path().join("policy");
    write_agent(&plugin, "x.md", "---\ndescription: plugin\n---\nplugin\n");
    write_agent(&user, "x.md", "---\ndescription: user\n---\nuser\n");
    write_agent(
        &project,
        "x.md",
        "---\ndescription: project\n---\nproject\n",
    );
    write_agent(&policy, "x.md", "---\ndescription: policy\n---\npolicy\n");

    let mut loader = AgentDefinitionLoader::new();
    // 故意用反序添加，确认 roots 的添加顺序不改变覆盖顺序。
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::Policy,
        &policy,
    ));
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::Project,
        &project,
    ));
    loader.add_root(AgentDefinitionRoot::new(AgentDefinitionSource::User, &user));
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::Plugin,
        &plugin,
    ));
    let report = loader.load();
    let definition = report.get("x").expect("definition");
    assert_eq!(definition.source, AgentDefinitionSource::Policy);
    assert_eq!(definition.description, "policy");
}

#[test]
fn file_limit_applies_to_utf8_bytes_before_parsing() {
    let temp = tempfile::tempdir().unwrap();
    let source = "---\ndescription: test\n---\n中文\n";
    write_agent(temp.path(), "limit.md", source);
    let path = temp.path().join("limit.md");
    let read = |bytes| {
        AgentDefinitionLoader::new()
            .with_max_file_bytes(bytes)
            .load_markdown_file(&path, AgentDefinitionSource::User)
    };
    assert!(read(source.len()).is_ok());
    assert!(read(source.len() - 1).is_err());
}

#[test]
fn flag_json_overrides_everything_and_bad_entries_do_not_abort() {
    let temp = tempfile::tempdir().expect("tempdir");
    let project = temp.path().join("project");
    write_agent(
        &project,
        "x.md",
        "---\ndescription: project\n---\nproject\n",
    );
    let mut loader = AgentDefinitionLoader::new();
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::Project,
        &project,
    ));
    loader.add_flag_json(serde_json::json!({
        "x": {"description": "flag", "prompt": "flag prompt"},
        "bad": {"description": 3, "prompt": "x"}
    }));
    let report = loader.load();
    assert_eq!(report.get("x").expect("x").description, "flag");
    assert!(report.get("bad").is_none());
    assert_eq!(report.errors.len(), 1);
}

#[test]
fn builtins_exist() {
    let report = AgentDefinitionLoader::new().load();
    assert!(report.get("general-purpose").is_some());
    let explore = report.get("explore").expect("explore");
    assert!(explore.omit_claude_md);
    assert_eq!(explore.permission_mode, Some(PermissionMode::ReadOnly));
    // review stage 的缺省 owner 必须只读（ADR-009）。
    let reviewer = report.get(REVIEWER_AGENT_NAME).expect("reviewer");
    assert_eq!(reviewer.permission_mode, Some(PermissionMode::ReadOnly));
    assert!(!reviewer.omit_claude_md);
    assert!(reviewer.allows_tool(&CanonicalToolId::parse("read"), "read"));
    assert!(reviewer.allows_tool(&CanonicalToolId::parse("git_diff"), "git_diff"));
    assert!(reviewer.allows_tool(&CanonicalToolId::parse("git_status"), "git_status"));
    assert!(!reviewer.allows_tool(&CanonicalToolId::parse("write"), "write"));
    assert!(!reviewer.allows_tool(&CanonicalToolId::parse("edit"), "edit"));
    assert!(!reviewer.allows_tool(&CanonicalToolId::parse("bash"), "bash"));
    assert_eq!(explore.tools, reviewer_tools_without_git());
}

fn reviewer_tools_without_git() -> Option<ToolSelection> {
    Some(ToolSelection::from_items(
        ["read", "ls", "grep", "find"].map(str::to_string),
    ))
}

#[test]
fn builtin_prompts_specify_role_boundaries_result_format_and_shared_review_and_plan_rules() {
    let report = AgentDefinitionLoader::new().load();
    for name in ["general-purpose", "explore", "plan", "reviewer"] {
        let definition = report.get(name).expect("builtin definition");
        assert!(definition.prompt.len() > 400, "{name} prompt too short");
        for needle in [
            "What to do:",
            "What not to do:",
            "How far to check",
            "Conclusion first:",
            "`file:line`",
            "Not found / uncertain:",
        ] {
            assert!(
                definition.prompt.contains(needle),
                "{name} missing `{needle}`"
            );
        }
        assert!(definition.description.contains("subagent"));
    }

    let explore = &report.get("explore").unwrap().prompt;
    for level in [
        "quick",
        "medium",
        "thorough",
        "快速",
        "中等",
        "彻底",
        "Thoroughness",
    ] {
        assert!(
            explore.contains(level),
            "explore missing thoroughness `{level}`"
        );
    }

    let plan = &report.get("plan").unwrap().prompt;
    assert!(plan.contains(crate::agent_definition::builtin_prompts::PLAN_DRAFT_REQUIREMENTS));
    for needle in [
        "files to change",
        "how to verify",
        "Goal and scope",
        "Ordered steps",
        "Risks",
    ] {
        assert!(plan.contains(needle), "plan missing `{needle}`");
    }

    let reviewer = &report.get("reviewer").unwrap().prompt;
    for needle in [
        crate::integrations::review::prompt::GENERAL_RUBRIC,
        crate::integrations::review::prompt::REVIEW_FOCUS_AND_SEVERITY,
        crate::integrations::review::prompt::REVIEW_JSON_CONTRACT,
        "git_status",
        "git_diff",
    ] {
        assert!(reviewer.contains(needle), "reviewer missing shared rule");
    }
}

#[test]
fn invalid_typed_fields_are_reported() {
    for body in [
        "---\ndescription: x\nmaxTurns: -1\n---\nprompt",
        "---\ndescription: x\nmaxTurns: nope\n---\nprompt",
        "---\ndescription: x\nisolation: remote\n---\nprompt",
        "---\ndescription: x\npermissionMode: whatever\n---\nprompt",
        "---\ndescription: x\neffort: insane\n---\nprompt",
    ] {
        assert!(
            parse_markdown_definition(body, "x", AgentDefinitionSource::User, None).is_err(),
            "{body:?} should fail"
        );
    }
}

#[test]
fn disallowed_star_denies_every_tool() {
    let definition = parse_markdown_definition(
        "---\ndescription: x\ndisallowedTools: \"*\"\n---\nprompt",
        "x",
        AgentDefinitionSource::User,
        None,
    )
    .expect("definition");
    let read = CanonicalToolId::parse("read");
    assert!(!definition.allows_tool(&read, "read"));
}

#[test]
fn disallowed_string_list_keeps_a_star_alongside_other_patterns() {
    let definition = parse_markdown_definition(
        "---\ndescription: x\ndisallowedTools: \"read, *\"\n---\nprompt",
        "x",
        AgentDefinitionSource::User,
        None,
    )
    .expect("definition");
    assert_eq!(definition.disallowed_tools.len(), 2);
    assert_eq!(definition.disallowed_tools[0], ToolPattern::new("read"));
    assert_eq!(definition.disallowed_tools[1], ToolPattern::new("*"));
    // `*` 必须仍然禁止未显式列出的工具；旧实现会把整个列表变成空。
    let grep = CanonicalToolId::parse("grep");
    assert!(!definition.allows_tool(&grep, "grep"));
}

#[test]
fn tool_selection_intersects_with_definition_denylist() {
    let definition = parse_markdown_definition(
        "---\ndescription: x\ntools: \"*\"\ndisallowedTools: bash\n---\nprompt",
        "x",
        AgentDefinitionSource::User,
        None,
    )
    .expect("definition");
    let read = CanonicalToolId::parse("read");
    let bash = CanonicalToolId::parse("bash");
    assert!(definition.allows_tool(&read, "read"));
    assert!(!definition.allows_tool(&bash, "bash"));
}
