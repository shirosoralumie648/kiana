//! 用 faux 会话验证 `/context` 的文本输出和只读行为。

use crate::common;

use std::sync::Arc;

use common::{
    Harness, HarnessOptions, TestResourceLoader, WaitTool, create_harness,
    create_test_extensions_result, faux_text_response, faux_tool_response, run, wait_for_event,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{
    Message, StopReason, SystemContent, SystemMessage, UserContent, UserMessage, UserRole,
};
use kiana_core::diagnostics::{DiagnosticKind, ResourceDiagnostic};
use kiana_resources::loader::instructions::{
    InstructionFile, InstructionOrigin, InstructionsResult,
};
use kiana_session::agent_session::{AgentSessionError, PromptOptions};
use kiana_session::context_command::format_context_error;
use kiana_session::panel_commands::execute_headless;

async fn report_fixture() -> Harness {
    let temp_dir = tempfile::tempdir().expect("cwd");
    let cwd = temp_dir.path().to_string_lossy();
    let root = format!("{cwd}/AGENTS.md");
    let imported = format!("{cwd}/docs/rules.md");
    let (wait, _) = WaitTool::make("unused");
    #[allow(clippy::arc_with_non_send_sync)] // ResourceLoader 绑定会话线程。
    let loader = Arc::new(TestResourceLoader::new(
        create_test_extensions_result(Vec::new(), &cwd).await,
    ));
    loader.set_instructions(InstructionsResult {
        files: vec![
            InstructionFile {
                path: root.clone(),
                content: "Keep it simple.".into(),
                origin: InstructionOrigin::Project,
                import_parent: None,
                bytes: 15,
                original_bytes: 30,
                truncated: true,
                depth: 0,
                rule_trigger: None,
            },
            InstructionFile {
                path: imported,
                content: "Run tests.".into(),
                origin: InstructionOrigin::Import,
                import_parent: Some(root.clone()),
                bytes: 10,
                original_bytes: 10,
                truncated: false,
                depth: 1,
                rule_trigger: None,
            },
        ],
        diagnostics: vec![
            ResourceDiagnostic {
                kind: DiagnosticKind::Warning,
                message: format!("Loaded only 15 of 30 bytes from {root}"),
                path: Some(root),
                collision: None,
            },
            ResourceDiagnostic {
                kind: DiagnosticKind::Warning,
                message: "\x1b[31mImport rejected\x1b[0m:\noutside allowed roots".into(),
                path: Some("/external/rules.md".into()),
                collision: None,
            },
        ],
    });
    create_harness(HarnessOptions {
        temp_dir: Some(temp_dir),
        tools: Some(vec![wait]),
        resource_loader: Some(loader),
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn context_summary_lists_usage_and_instruction_files() {
    run(async {
        let harness = report_fixture().await;
        let before = harness.faux.state().call_count();
        let text = execute_headless(&harness.session, "/context")
            .await
            .expect("context panel")
            .expect("summary");

        assert!(text.starts_with("Context Usage\nModel: "));
        assert!(text.contains("\nTotal: "));
        assert!(text.contains("\nInstruction Files (2)\n"));
        assert!(text.contains("AGENTS.md  15 bytes  ~5 tokens  project"));
        assert!(text.contains("docs/rules.md  10 bytes  ~4 tokens  import (from AGENTS.md)"));
        assert!(!text.contains("Instruction diagnostics"));
        assert!(!text.contains("\nSegments\n"));
        assert_eq!(harness.faux.state().call_count(), before);
        let text = text.replace(harness.temp_dir.path().to_string_lossy().as_ref(), "[cwd]");
        insta::assert_snapshot!("summary", text);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn context_all_adds_segments_and_instruction_diagnostics() {
    run(async {
        let harness = report_fixture().await;
        harness.append_session_message(AgentMessage::Standard(Message::System(SystemMessage {
            role: Default::default(),
            content: SystemContent::Text("Context report system prompt".into()),
            sections: None,
            tools_added: None,
            tools_removed: None,
            timestamp: 1,
        })));
        harness.append_session_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("Long user context for the next request. ".repeat(100)),
            timestamp: 2,
        })));
        harness
            .session
            .with_session_manager_mut(|manager| {
                manager.append_custom_message_entry("note", "Turn context note".into(), true, None)
            })
            .expect("append turn context");
        harness.session.refresh_context();

        let before = harness.faux.state().call_count();
        let text = execute_headless(&harness.session, "/context all")
            .await
            .expect("context panel")
            .expect("full report");

        let segment_positions = ["[tool]", "[prompt]", "[turnContext]", "[segment]"].map(|kind| {
            text.find(kind)
                .unwrap_or_else(|| panic!("missing {kind}: {text}"))
        });
        assert!(segment_positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(text.contains("\nInstruction diagnostics (2)\n"));
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("[warning]"))
                .count(),
            2
        );
        assert!(text.chars().all(|ch| ch == '\n' || !ch.is_control()));
        assert_eq!(harness.faux.state().call_count(), before);
        let text = text.replace(harness.temp_dir.path().to_string_lossy().as_ref(), "[cwd]");
        insta::assert_snapshot!("all", text);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn context_command_reports_bad_args_and_busy_session() {
    run(async {
        let (wait, release) = WaitTool::make("released");
        let harness = create_harness(HarnessOptions {
            tools: Some(vec![wait]),
            ..Default::default()
        })
        .await;
        assert_eq!(
            execute_headless(&harness.session, "/context foo").await,
            Some(Err("Usage: /context [all | peek | undo [id]]".into()))
        );
        assert_eq!(
            format_context_error(AgentSessionError::NoModelSelected),
            AgentSessionError::NoModelSelected.to_string()
        );

        harness.set_responses(vec![faux_tool_response(
            faux_tool_call("wait", Default::default()),
            StopReason::ToolUse,
        )]);
        let session = harness.session.clone();
        let prompt = tokio::task::spawn_local(async move {
            session
                .prompt("Hold the session".into(), PromptOptions::default())
                .await
        });
        wait_for_event(&harness.events, "tool_execution_start").await;
        let before = harness.faux.state().call_count();
        assert!(harness.session.is_streaming());
        assert_eq!(
            execute_headless(&harness.session, "/context").await,
            Some(Err(
                "Context report is unavailable while the session is busy".into()
            ))
        );
        assert!(harness.session.is_streaming());
        assert_eq!(harness.faux.state().call_count(), before);

        release.notify_one();
        harness.session.abort().await;
        let _ = prompt.await.expect("join interrupted prompt");
        assert!(!harness.session.is_streaming());
        harness.set_responses(vec![faux_text_response("continued")]);
        harness
            .session
            .prompt("Continue".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(harness.faux.state().call_count(), before + 1);
        harness.cleanup();
    })
    .await;
}
