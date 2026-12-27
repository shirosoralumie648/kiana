//! 验证主会话系统提示里的 `environment` 动态段：生效事实、变化增量与敏感信息边界。

use crate::common;

use std::sync::Arc;

use chrono::Local;
use common::{Harness, HarnessOptions, ScriptedUi, create_harness, faux_text_response, run};
use kiana_ai::types::Message;
use kiana_ai::utils::{text::get_system_message_text, transcript::get_current_system_message};
use kiana_ext_api::types::ExtensionMode;
use kiana_policy::PermissionMode;
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    ExternalPermissionFuture, ExternalPermissionHandler, PromptOptions,
};
use kiana_session_core::messages::convert_to_llm;
use tokio_util::sync::CancellationToken;

struct AllowHandler;

impl ExternalPermissionHandler for AllowHandler {
    fn decide(
        &self,
        _request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async {
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            })
        })
    }
}

async fn prompt(harness: &Harness) -> String {
    harness.set_responses(vec![faux_text_response("Done")]);
    harness
        .session
        .prompt("Hello".into(), PromptOptions::default())
        .await
        .unwrap();
    let messages = convert_to_llm(&harness.session.messages());
    get_system_message_text(&get_current_system_message(&messages).expect("system message"))
}

fn environment_block(system: &str) -> &str {
    let opening = "<environment>\n";
    let start = system.find(opening).expect("environment start") + opening.len();
    let end = system[start..]
        .find("\n</environment>")
        .expect("environment end")
        + start;
    &system[start..end]
}

fn environment_patch_count(harness: &Harness) -> usize {
    convert_to_llm(&harness.session.messages())
        .iter()
        .filter(|message| {
            matches!(
                message,
                Message::System(system)
                    if system
                        .sections
                        .as_ref()
                        .is_some_and(|sections| sections.contains_key("environment"))
            )
        })
        .count()
}

fn last_environment_section(harness: &Harness) -> String {
    convert_to_llm(&harness.session.messages())
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::System(system) => system.sections.as_ref()?.get("environment")?.clone(),
            _ => None,
        })
        .expect("environment section")
}

#[tokio::test]
async fn first_turn_includes_environment_facts_without_leaking_secrets() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let date_before = Local::now().format("%Y-%m-%d").to_string();
        let system = prompt(&harness).await;
        let date_after = Local::now().format("%Y-%m-%d").to_string();
        assert!(
            system.contains("</cwd>\n\n<environment>\n"),
            "environment must follow cwd: {system}"
        );
        let block = environment_block(&system);
        assert!(
            block.contains(&format!("Current date: {date_before} (local timezone "))
                || block.contains(&format!("Current date: {date_after} (local timezone ")),
            "{block}"
        );
        assert!(block.contains(&format!(
            "Operating system: {} ({}, {})",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::env::consts::FAMILY
        )));
        assert!(block.contains("Shell: "));
        let cwd = harness.session.session_cwd();
        assert!(block.contains(&format!("Working directory: {cwd}")));
        assert!(block.contains("Workspace root: "));
        assert!(block.contains("Permission mode: workspace — "));
        assert!(block.contains("Permission workspace roots: "));
        assert!(block.contains("Sandbox: mode "));
        assert!(block.contains("Filesystem read scope: "));
        assert!(block.contains(&format!(
            "Temp directory: {}",
            std::env::temp_dir().display()
        )));
        assert!(block.contains("Sandbox network: "));
        assert!(block.contains("Current model: faux/faux-1 (Faux Model)"));
        assert!(block.contains("Project trust: trusted — project resources are loaded."));
        assert!(block.contains(
            "Permission approvals: no interactive user and no external approval handler can approve"
        ));
        assert!(block.contains(
            "AskUserQuestion: unavailable (no interactive UI is attached to answer)."
        ));
        assert!(block.contains(
            "If a tool or command is blocked or denied: do not retry by switching paths, tools, or arguments, do not disable the sandbox or bypass approval, and do not repeatedly retry network operations the sandbox blocks. Report the block accurately and continue with what is allowed."
        ));
        assert!(!block.contains("- read:"));
        assert!(!block.contains("- bash:"));
        assert!(!block.contains("This run is non-interactive"));
        for forbidden in [
            "http://localhost:0",
            "faux-key",
            "Authorization",
            "Bearer ",
            "base_url",
            "api_key",
            "command_prefix",
        ] {
            assert!(!block.contains(forbidden), "leaked {forbidden}: {block}");
            assert!(!system.contains(forbidden), "leaked {forbidden}: {system}");
        }
        assert_eq!(system, harness.session.system_prompt());
        assert_eq!(harness.session.system_prompt(), harness.session.system_prompt());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn later_turns_skip_unchanged_environment_and_permission_change_appends_a_patch() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let first = prompt(&harness).await;
        assert_eq!(environment_patch_count(&harness), 1);
        let first_messages = convert_to_llm(&harness.session.messages());
        let first_system = first_messages
            .first()
            .cloned()
            .expect("first system message");
        assert!(matches!(first_system, Message::System(_)));

        let second = prompt(&harness).await;
        assert_eq!(second, first);
        assert_eq!(environment_patch_count(&harness), 1);
        let second_messages = convert_to_llm(&harness.session.messages());
        assert_eq!(second_messages.first().cloned(), Some(first_system.clone()));

        harness
            .session
            .set_permission_mode(PermissionMode::ReadOnly);
        let third = prompt(&harness).await;
        assert_eq!(environment_patch_count(&harness), 2);
        let latest_environment = last_environment_section(&harness);
        assert!(latest_environment.contains("Permission mode: read-only — "));
        assert!(!latest_environment.contains("Permission mode: workspace — "));
        let third_messages = convert_to_llm(&harness.session.messages());
        assert_eq!(third_messages.first().cloned(), Some(first_system));
        assert!(third.contains("Permission mode: read-only — "));
        assert!(!third.contains("Permission mode: workspace — "));
        assert_eq!(third, harness.session.system_prompt());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn project_trust_changes_are_reflected_in_environment() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert!(
            harness
                .session
                .system_prompt()
                .contains("Project trust: trusted — project resources are loaded.")
        );

        harness.settings_manager.set_project_trusted(false);
        let untrusted = harness.session.system_prompt();
        assert!(untrusted.contains("Project trust: untrusted — "));
        for needle in ["not loaded", "--approve", "/trust"] {
            assert!(untrusted.contains(needle), "missing {needle}: {untrusted}");
        }
        assert!(!untrusted.contains("Project trust: trusted — "));

        harness.settings_manager.set_project_trusted(true);
        assert!(
            harness
                .session
                .system_prompt()
                .contains("Project trust: trusted — project resources are loaded.")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn approval_and_question_availability_follow_live_session_state() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let baseline = harness.session.system_prompt();
        assert!(baseline.contains(
            "Permission approvals: no interactive user and no external approval handler can approve; prompts that need approval are denied."
        ));
        assert!(baseline.contains(
            "AskUserQuestion: unavailable (no interactive UI is attached to answer)."
        ));

        harness.session.set_auto_approve_ask(true);
        let auto = harness.session.system_prompt();
        assert!(auto.contains(
            "Permission approvals: no interactive user is available; automatic approval of ordinary Ask prompts is enabled, but high-risk approvals are still denied."
        ));
        assert!(auto.contains(
            "AskUserQuestion: unavailable (no interactive UI is attached to answer)."
        ));
        harness.session.set_auto_approve_ask(false);

        harness.session.set_extension_ui(
            ScriptedUi::new(vec![], vec![]),
            ExtensionMode::Tui,
        );
        let interactive = harness.session.system_prompt();
        assert!(interactive.contains(
            "Permission approvals: an interactive user is attached and can approve or deny permission prompts."
        ));
        assert!(interactive.contains(
            "AskUserQuestion: available (an interactive user can answer)."
        ));

        harness
            .session
            .set_external_permission_handler(Some(Arc::new(AllowHandler)));
        let external = harness.session.system_prompt();
        assert!(external.contains(
            "Permission approvals: an external approval handler receives permission prompts and can approve or deny them."
        ));
        assert!(external.contains(
            "AskUserQuestion: available (an interactive user can answer)."
        ));

        harness.session.set_unattended(true);
        let unattended = harness.session.system_prompt();
        assert!(unattended.contains(
            "AskUserQuestion: unavailable (unattended run; no interactive user can answer)."
        ));
        assert!(unattended.contains("我替你决定了什么"));
        assert!(unattended.contains("most reasonable default"));
        assert!(unattended.contains("<unattended_mode>"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn environment_lists_project_workflows_with_a_flow_run_hint() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let directory = harness.temp_dir.path().join(".kiana/workflows");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("release-demo.yaml"),
            r#"
schema_version: 1
id: release-demo
description: 发版演示流程
entry: done
nodes:
  - id: done
    type: command
    argv: [echo, hi]
    end: passed
"#,
        )
        .unwrap();

        let system = prompt(&harness).await;
        let block = environment_block(&system);
        assert!(
            block.contains("Project workflows (.kiana/workflows): release-demo — 发版演示流程"),
            "{block}"
        );
        assert!(block.contains("/flow run <name>"), "{block}");
        assert!(block.contains("/flow run --yes <name>"), "{block}");
        assert!(block.contains("/flow preview <name>"), "{block}");
        harness.cleanup();
    })
    .await;
}
