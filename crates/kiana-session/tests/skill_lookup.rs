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
use kiana_resources::skills::load_skill_definition_from_file;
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
