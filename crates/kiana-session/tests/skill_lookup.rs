//! The skill query goes through a normal, permission-checked model tool call.
use crate::common;

use common::*;
use indexmap::IndexMap;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{Message, StopReason};
use kiana_policy::{PermissionRule, RuleDecision};
use kiana_resources::loader::SkillsResult;
use kiana_resources::skills::{load_skill_definition_from_file, skill_file_snapshot};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;

async fn fixture() -> Harness {
    let root = tempfile::tempdir().unwrap();
    let mut skills = Vec::new();
    for i in 0..64 {
        let (name, extra) = match i {
            61 => (
                "private-notes".to_string(),
                "disable-model-invocation: true\n",
            ),
            62 => ("finance-only".to_string(), "paths:\n  - 'finance/**'\n"),
            63 => ("customer-report".to_string(), ""),
            _ => (format!("manual-{i}"), ""),
        };
        let description = if i < 61 {
            "Calendar reminders"
        } else {
            "Customer report <policy>"
        };
        let folder = root.path().join("fixtures").join(&name);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        std::fs::write(&file, format!(
            "---\nname: {name}\ndescription: {description}\n{extra}---\n\nPRIVATE_FIXTURE_BODY_{i}\n"
        )).unwrap();
        let definition = load_skill_definition_from_file(file.to_str().unwrap(), "local")
            .0
            .unwrap();
        skills.push(definition.skill);
    }
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(root),
        skills: Some(SkillsResult {
            skills,
            diagnostics: Vec::new(),
        }),
        ..Default::default()
    })
    .await;
    harness
        .session
        .add_permission_rules([PermissionRule::tool("skill", RuleDecision::Allow)]);
    harness
}

fn step(params: &[(&str, &str)]) -> FauxResponseStep {
    let args = params
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect::<IndexMap<_, _>>();
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call("skill", args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

async fn ask(h: &Harness, prompt: &str, mut calls: Vec<FauxResponseStep>) -> String {
    calls.push(faux_text_response("done"));
    h.set_responses(calls);
    h.session
        .prompt(prompt.into(), PromptOptions::default())
        .await
        .unwrap();
    get_message_text(&AgentMessage::Standard(Message::ToolResult(
        get_tool_result(h, "skill"),
    )))
}

#[tokio::test]
async fn search_returns_only_budget_omissions_and_activation_requires_a_separate_call() {
    run(async {
        let h = fixture().await;
        let query = || step(&[("query", "customer report")]);
        let found = ask(&h, "make a report", vec![query()]).await;
        assert!(
            found.contains("<match name=\"customer-report\">"),
            "{found}"
        );
        assert!(found.contains("&lt;policy&gt;"));
        for blocked in [
            "private-notes",
            "finance-only",
            "PRIVATE_FIXTURE_BODY",
            "SKILL.md",
        ] {
            assert!(!found.contains(blocked));
        }
        assert!(!h.agent.system_prompt().contains("customer-report"));
        assert!(h.session.active_skill_activations().is_empty());
        let second = ask(&h, "investigate", vec![query(), query()]).await;
        assert!(second.contains("already used"), "{second}");
        let third = ask(&h, "new turn", vec![query()]).await;
        assert_eq!(found, third);
        let loaded = ask(&h, "use report", vec![step(&[("name", "customer-report")])]).await;
        assert!(loaded.contains("PRIVATE_FIXTURE_BODY_63"), "{loaded}");
        assert_eq!(h.session.active_skill_activations().len(), 1);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn do_not_activate_mixed_arguments_hidden_paths_or_after_permission_revocation() {
    run(async {
        let h = fixture().await;
        let mixed = ask(
            &h,
            "mixed",
            vec![step(&[("name", "customer-report"), ("query", "customer")])],
        )
        .await;
        assert!(!mixed.contains("PRIVATE_FIXTURE_BODY"));
        for name in ["private-notes", "finance-only"] {
            let hidden = ask(&h, "by name", vec![step(&[("name", name)])]).await;
            assert!(!hidden.contains("PRIVATE_FIXTURE_BODY"));
        }
        let found = ask(&h, "find", vec![step(&[("query", "customer")])]).await;
        assert!(found.contains("customer-report"), "{found}");
        h.session
            .add_permission_rules([PermissionRule::tool("read", RuleDecision::Deny)]);
        let missing = ask(&h, "again", vec![step(&[("query", "customer")])]).await;
        assert!(!missing.contains("customer-report"), "{missing}");
        let refused = ask(&h, "by name", vec![step(&[("name", "customer-report")])]).await;
        assert!(!refused.contains("PRIVATE_FIXTURE_BODY"));
        assert!(h.session.active_skill_activations().is_empty());
        h.cleanup();
    })
    .await;
}

/// 小规模技能夹具：每个技能写一个 `SKILL.md`，并放行 read/skill 权限。
async fn skills_fixture(
    specs: &[(&str, &str, &str)],
    custom_tools: Vec<kiana_extensions::ToolDefinition>,
) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let mut skills = Vec::new();
    for (name, extra, body) in specs {
        let folder = root.path().join("fixtures").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        std::fs::write(
            &file,
            format!("---\nname: {name}\ndescription: Skill {name}\n{extra}---\n\n{body}\n"),
        )
        .unwrap();
        let definition = load_skill_definition_from_file(file.to_str().unwrap(), "local")
            .0
            .unwrap();
        skills.push(definition.skill);
    }
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(root),
        skills: Some(SkillsResult {
            skills,
            diagnostics: Vec::new(),
        }),
        custom_tools,
        ..Default::default()
    })
    .await;
    harness.session.add_permission_rules([
        PermissionRule::tool("skill", RuleDecision::Allow),
        PermissionRule::tool("read", RuleDecision::Allow),
    ]);
    harness
}

#[tokio::test]
async fn missing_dependency_is_marked_in_index_and_model_cannot_select_it() {
    run(async {
        let h = skills_fixture(
            &[
                (
                    "needs-github",
                    "requires:\n  mcp: [github]\n",
                    "NEEDS_GITHUB_SECRET_BODY",
                ),
                ("legacy-skill", "", "LEGACY_SKILL_BODY"),
            ],
            Vec::new(),
        )
        .await;
        h.set_responses(vec![faux_text_response("idle")]);
        h.session
            .prompt("hi".into(), PromptOptions::default())
            .await
            .unwrap();
        let prompt = h.agent.system_prompt();
        assert!(prompt.contains("<name>needs-github</name>"), "{prompt}");
        assert!(
            prompt.contains("<missing>MCP server github</missing>"),
            "{prompt}"
        );
        assert!(prompt.contains("do not select them"), "{prompt}");
        assert_eq!(prompt.matches("</missing>").count(), 1, "{prompt}");
        assert!(prompt.contains("<name>legacy-skill</name>"), "{prompt}");

        let refused = ask(&h, "use github", vec![step(&[("name", "needs-github")])]).await;
        assert!(refused.contains("Unknown skill: needs-github"), "{refused}");
        assert!(!refused.contains("NEEDS_GITHUB_SECRET_BODY"), "{refused}");
        assert!(h.session.active_skill_activations().is_empty());

        // 没写 version / requires 的旧技能照常可用。
        let loaded = ask(&h, "use legacy", vec![step(&[("name", "legacy-skill")])]).await;
        assert!(loaded.contains("LEGACY_SKILL_BODY"), "{loaded}");
        assert_eq!(h.session.active_skill_activations().len(), 1);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn connected_mcp_server_satisfies_requires_and_allows_activation() {
    run(async {
        let h = skills_fixture(
            &[(
                "needs-github",
                "requires:\n  mcp: [github]\n",
                "NEEDS_GITHUB_BODY",
            )],
            vec![simple_tool_definition(
                "mcp__github__search",
                "Search GitHub",
                None,
            )],
        )
        .await;
        h.set_responses(vec![faux_text_response("idle")]);
        h.session
            .prompt("hi".into(), PromptOptions::default())
            .await
            .unwrap();
        let prompt = h.agent.system_prompt();
        assert!(prompt.contains("<name>needs-github</name>"), "{prompt}");
        assert!(!prompt.contains("<missing>"), "{prompt}");
        assert!(!prompt.contains("do not select them"), "{prompt}");

        let loaded = ask(&h, "use github", vec![step(&[("name", "needs-github")])]).await;
        assert!(loaded.contains("NEEDS_GITHUB_BODY"), "{loaded}");
        assert_eq!(h.session.active_skill_activations().len(), 1);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn skill_file_change_mid_session_reminds_once_on_the_next_turn() {
    run(async {
        let h = skills_fixture(
            &[("mutable-skill", "version: 1.0.0\n", "ORIGINAL_BODY")],
            Vec::new(),
        )
        .await;
        let file = h
            .temp_dir
            .path()
            .join("fixtures")
            .join("mutable-skill")
            .join("SKILL.md");
        let baseline = skill_file_snapshot(&file).expect("baseline snapshot");
        let baseline_hash = baseline.hash.clone();

        h.set_responses(vec![faux_text_response("first")]);
        h.session
            .prompt("turn one".into(), PromptOptions::default())
            .await
            .unwrap();
        let prompt = h.agent.system_prompt();
        assert!(prompt.contains("<name>mutable-skill</name>"), "{prompt}");
        assert!(!prompt.contains("<skill_change_reminders>"), "{prompt}");

        std::fs::write(
            &file,
            "---\nname: mutable-skill\ndescription: Skill mutable-skill\nversion: 2.0.0\n---\n\nCHANGED_BODY\n",
        )
        .unwrap();
        let changed = skill_file_snapshot(&file).expect("changed snapshot");

        h.set_responses(vec![faux_text_response("second")]);
        h.session
            .prompt("turn two".into(), PromptOptions::default())
            .await
            .unwrap();
        let reminder_count = |h: &Harness| {
            h.session
                .messages()
                .iter()
                .map(get_message_text)
                .filter(|text| text.contains("<skill_change_reminders>"))
                .count()
        };
        let prompt = h.agent.system_prompt();
        assert!(!prompt.contains("<skill_change_reminders>"), "{prompt}");
        assert_eq!(reminder_count(&h), 1);
        let note = h
            .session
            .messages()
            .iter()
            .map(get_message_text)
            .find(|text| text.contains("<skill_change_reminders>"))
            .unwrap();
        assert!(note.contains("mutable-skill"), "{note}");
        assert!(note.contains("会话版本 v1.0.0"), "{note}");
        assert!(note.contains("磁盘版本 v2.0.0"), "{note}");
        assert!(note.contains(&baseline_hash[..8]), "{note}");
        assert!(note.contains(&changed.hash[..8]), "{note}");
        assert!(note.contains("当前会话仍按开始时加载的内容执行"), "{note}");

        h.set_responses(vec![faux_text_response("third")]);
        h.session
            .prompt("turn three".into(), PromptOptions::default())
            .await
            .unwrap();
        let prompt = h.agent.system_prompt();
        assert!(!prompt.contains("<skill_change_reminders>"), "{prompt}");
        assert!(prompt.contains("<name>mutable-skill</name>"), "{prompt}");
        assert_eq!(reminder_count(&h), 1);

        // 会话仍按开始时加载的内容执行，直到重新加载。
        let loaded = ask(&h, "use it", vec![step(&[("name", "mutable-skill")])]).await;
        assert!(loaded.contains("ORIGINAL_BODY"), "{loaded}");
        assert!(!loaded.contains("CHANGED_BODY"), "{loaded}");

        // 再次修改文件会再次提醒一次。
        std::fs::write(
            &file,
            "---\nname: mutable-skill\ndescription: Skill mutable-skill\nversion: 3.0.0\n---\n\nTHIRD_BODY\n",
        )
        .unwrap();
        h.set_responses(vec![faux_text_response("fourth")]);
        h.session
            .prompt("turn four".into(), PromptOptions::default())
            .await
            .unwrap();
        let prompt = h.agent.system_prompt();
        assert!(!prompt.contains("<skill_change_reminders>"), "{prompt}");
        assert_eq!(reminder_count(&h), 2);
        let latest = h
            .session
            .messages()
            .iter()
            .map(get_message_text)
            .filter(|text| text.contains("<skill_change_reminders>"))
            .last()
            .unwrap();
        assert!(latest.contains("磁盘版本 v3.0.0"), "{latest}");
        h.cleanup();
    })
    .await;
}
