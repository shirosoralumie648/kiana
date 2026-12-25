use crate::session_support;

use std::path::{Path, PathBuf};

use kiana_session::agent_definition::{
    AgentDefinitionLoader, AgentDefinitionRoot, AgentDefinitionSkipReason, AgentDefinitionSource,
    AgentEffort, AgentMcpServer, AgentMemoryScope, AgentModel, parse_cli_agents_spec,
};
use kiana_session::panel_commands::{PANEL_COMMANDS, execute_headless, format_agents};
use kiana_session::subagent::canonical_tool::CanonicalToolId;

fn write_agent(dir: &Path, name: &str, fields: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{name}.md"));
    std::fs::write(&path, format!("---\n{fields}\n---\nAgent prompt.\n")).unwrap();
    path
}

#[test]
fn work_d1_agents_cli_json_and_at_file_respect_source_ordering_and_fields() {
    use AgentDefinitionSource::{Builtin, Flag, Policy, Project, User};

    let temp = tempfile::tempdir().unwrap();
    let mut loader = AgentDefinitionLoader::new();
    for (label, source) in [
        ("policy", AgentDefinitionSource::Policy),
        ("project", AgentDefinitionSource::Project),
        ("user", AgentDefinitionSource::User),
    ] {
        let dir = temp.path().join(label);
        write_agent(&dir, "explore", &format!("description: {label}"));
        loader.add_root(AgentDefinitionRoot::new(source, dir));
    }
    assert_eq!(loader.load().get("explore").unwrap().description, "policy");

    let inline = r#"{
        "explore": {
            "description": "CLI explorer", "prompt": "Inspect the workspace.",
            "model": "custom-model", "effort": "high", "tools": ["read", "bash"],
            "disallowedTools": ["bash"], "skills": ["docs", "review"],
            "hooks": {"PreToolUse": [{"matcher": "Read", "hooks": []}]},
            "memory": "project", "background": true
        }
    }"#;
    let inline_definitions = parse_cli_agents_spec(inline).unwrap();
    let file = temp.path().join("agent definitions.json");
    std::fs::write(
        &file,
        r#"[{"name":"explore", "description":"File explorer", "prompt":"Read the tree.", "effort":2048}]"#,
    )
    .unwrap();
    let file_spec = format!("@{}", file.display());
    let file_definitions = parse_cli_agents_spec(&file_spec).unwrap();
    let file_report = loader.clone().with_cli_definitions(file_definitions).load();
    let definition = file_report.get("explore").unwrap();
    assert_eq!(definition.source, AgentDefinitionSource::Flag);
    assert_eq!(definition.file_path.as_deref(), Some(file.as_path()));
    assert_eq!(definition.description, "File explorer");
    assert_eq!(definition.effort, Some(AgentEffort::Tokens(2048)));

    let report = loader.with_cli_definitions(inline_definitions).load();
    let definition = report.get("explore").unwrap();
    assert_eq!(definition.source, AgentDefinitionSource::Flag);
    assert_eq!(definition.file_path, None);
    assert_eq!(definition.description, "CLI explorer");
    assert_eq!(definition.prompt, "Inspect the workspace.");
    assert_eq!(definition.model, AgentModel::Named("custom-model".into()));
    assert_eq!(definition.effort, Some(AgentEffort::High));
    assert_eq!(definition.skills, ["docs", "review"]);
    assert_eq!(definition.memory, Some(AgentMemoryScope::Project));
    assert!(definition.background);
    assert_eq!(
        definition.hooks,
        Some(
            kiana_json::js_parse::parse(r#"{"PreToolUse":[{"matcher":"Read","hooks":[]}]}"#)
                .unwrap()
        )
    );
    assert!(definition.allows_tool(&CanonicalToolId::parse("read"), "read"));
    assert!(!definition.allows_tool(&CanonicalToolId::parse("bash"), "bash"));
    assert!(report.errors.is_empty());
    let overrides = report
        .overrides
        .iter()
        .filter(|entry| entry.name == "explore")
        .map(|entry| (entry.previous_source, entry.source))
        .collect::<Vec<_>>();
    assert_eq!(
        overrides,
        [
            (Builtin, User),
            (User, Project),
            (Project, Policy),
            (Policy, Flag)
        ]
    );

    std::fs::write(&file, "{invalid}").unwrap();
    let error = parse_cli_agents_spec(&file_spec).unwrap_err();
    assert_eq!(error.path.as_deref(), Some(file.as_path()));
    assert!(error.message.contains("--agents"));
    let missing = temp.path().join("missing.json");
    let error = parse_cli_agents_spec(&format!("@{}", missing.display())).unwrap_err();
    assert!(error.message.contains("cannot read file"));
    assert_eq!(error.path.as_deref(), Some(missing.as_path()));
    for (spec, field) in [
        (r#"[{"description":"d","prompt":"p"}]"#, "name"),
        (r#"{"x":{"description":"d"}}"#, "prompt"),
        (
            r#"{"x":{"description":"d","prompt":"p","hooks":3}}"#,
            "hooks",
        ),
        (
            r#"{"x":{"description":"d","prompt":"p","effort":0}}"#,
            "effort",
        ),
        (
            r#"{"x":{"description":"d","prompt":"p","unknown":true}}"#,
            "unknown",
        ),
    ] {
        assert!(
            parse_cli_agents_spec(spec)
                .unwrap_err()
                .message
                .contains(field)
        );
    }
}

#[test]
fn work_d1_agents_mcp_servers_accepts_references_and_rejects_inline_objects() {
    let temp = tempfile::tempdir().unwrap();
    let markdown = write_agent(
        temp.path(),
        "markdown",
        "description: Markdown agent\nmcpServers: [github, postgres]",
    );
    write_agent(
        temp.path(),
        "inline-command",
        "description: Invalid agent\nmcpServers:\n  - github\n  - command: server\n    args: [stdio]",
    );
    write_agent(
        temp.path(),
        "inline-url",
        r#"description: Invalid agent
mcpServers: {"url":"https://example.invalid"}"#,
    );
    let definitions = parse_cli_agents_spec(
        r#"{"cli":{"description":"CLI agent","prompt":"Inspect.","mcpServers":["github","postgres"]}}"#,
    )
    .unwrap();
    assert_eq!(definitions[0].mcp_servers.len(), 2);
    let mut loader = AgentDefinitionLoader::new().with_cli_definitions(definitions);
    loader.add_root(AgentDefinitionRoot::new(
        AgentDefinitionSource::User,
        temp.path(),
    ));
    let loader = loader.with_authorized_mcp_servers(["github"]);
    let report = loader.load();
    assert_eq!(
        loader
            .load_markdown_file(markdown, AgentDefinitionSource::User)
            .unwrap()
            .mcp_servers,
        [AgentMcpServer::Reference("github".into())]
    );
    for name in ["markdown", "cli"] {
        assert_eq!(
            report.get(name).unwrap().mcp_servers,
            [AgentMcpServer::Reference("github".into())]
        );
    }
    assert_eq!(report.errors.len(), 2);
    for name in ["inline-command", "inline-url"] {
        assert!(report.get(name).is_none());
        let error = report
            .errors
            .iter()
            .find(|error| error.agent.as_deref() == Some(name))
            .unwrap();
        assert!(
            error
                .message
                .contains("inline mcpServers definitions are not allowed")
        );
    }
    for mcp_servers in [
        r#"["github", {"command":"server","args":["stdio"]}]"#,
        r#"[{"github":{"url":"https://example.invalid"}}]"#,
        r#"{"url":"https://example.invalid"}"#,
    ] {
        let spec = format!(
            r#"{{"bad":{{"description":"Invalid","prompt":"Inspect.","mcpServers":{mcp_servers}}}}}"#
        );
        let error = parse_cli_agents_spec(&spec).unwrap_err();
        assert_eq!(error.agent.as_deref(), Some("bad"));
        assert!(
            error
                .message
                .contains("inline mcpServers definitions are not allowed")
        );
    }
}

#[test]
fn work_d1_agents_project_trust_gate_blocks_untrusted_and_reports_status() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join(".kiana/agents");
    let name = "work-d1-s6-project-fixture";
    let path = write_agent(&project, name, "description: Project agent");
    let invalid = project.join("invalid-utf8.md");
    std::fs::write(&invalid, [0xff]).unwrap();
    std::fs::create_dir(project.join("directory.md")).unwrap();
    std::fs::write(project.join("README.txt"), "ignored").unwrap();

    let loader = AgentDefinitionLoader::with_default_roots(temp.path(), false);
    let untrusted = loader.load();
    assert!(untrusted.get(name).is_none());
    assert_eq!(untrusted.skipped.len(), 2);
    let skip = untrusted
        .skipped
        .iter()
        .find(|skip| skip.name == name)
        .unwrap();
    assert_eq!(skip.path, path);
    assert_eq!(skip.source, AgentDefinitionSource::Project);
    assert_eq!(skip.reason, AgentDefinitionSkipReason::UntrustedProject);
    assert!(
        untrusted
            .errors
            .iter()
            .all(|error| error.path.as_deref() != Some(&invalid))
    );
    assert_eq!(
        loader
            .load_markdown_file(&path, AgentDefinitionSource::Project)
            .unwrap_err()
            .message,
        "project not trusted"
    );

    let trusted = AgentDefinitionLoader::with_default_roots(temp.path(), true).load();
    assert!(trusted.skipped.is_empty());
    assert_eq!(
        trusted.get(name).unwrap().source,
        AgentDefinitionSource::Project
    );
    assert!(
        trusted
            .errors
            .iter()
            .any(|error| error.path.as_deref() == Some(&invalid))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn work_d1_agents_panel_command_lists_sources_and_untrusted_status() {
    session_support::run(async {
        let host = session_support::runtime_host(Default::default()).await;
        let session = host.runtime.session();
        session.settings_manager().set_project_trusted(false);
        let user_dir = Path::new(&host.agent_dir).join("agents");
        let project_dir = Path::new(&host.cwd).join(".kiana/agents");
        write_agent(
            &user_dir,
            "user-fixture",
            "description: User agent\nmodel: custom\neffort: max\nbackground: true\nmcpServers: [github]",
        );
        write_agent(&project_dir, "project-fixture", "description: Project agent");

        let command = PANEL_COMMANDS.iter().find(|command| command.name == "agents").unwrap();
        assert_eq!(command.description, "List available subagent definitions, sources, and trust status");
        assert_eq!(command.argument_hint, None);
        assert!(!command.tui);
        let output = execute_headless(&session, " /agents ").await.unwrap().unwrap();
        assert!(output.contains("[builtin] general-purpose"), "{output}");
        assert!(output.contains("[user] user-fixture  model: custom  effort: max  background: true  mcpServers: github"), "{output}");
        assert!(output.contains("[project] project-fixture  unloaded: project not trusted"), "{output}");
        assert_eq!(execute_headless(&session, "/agents extra").await, Some(Err("Usage: /agents".into())));

        session.settings_manager().set_project_trusted(true);
        let trusted = execute_headless(&session, "/agents").await.unwrap().unwrap();
        assert!(trusted.contains("[project] project-fixture  model: inherit"), "{trusted}");
        assert!(!trusted.contains("unloaded"), "{trusted}");

        let policy_dir = host.temp_dir.path().join("policy-fixtures");
        write_agent(&policy_dir, "policy-fixture", "description: Policy agent");
        let definitions = parse_cli_agents_spec(r#"{"cli-fixture":{"description":"CLI agent","prompt":"Inspect."}}"#).unwrap();
        let mut loader = AgentDefinitionLoader::new().with_cli_definitions(definitions);
        loader.add_root(AgentDefinitionRoot::new(AgentDefinitionSource::Policy, policy_dir));
        let output = format_agents(&loader.load());
        assert!(output.contains("[policy] policy-fixture"), "{output}");
        assert!(output.contains("[cli] cli-fixture"), "{output}");
        host.dispose().await;
    })
    .await;
}
