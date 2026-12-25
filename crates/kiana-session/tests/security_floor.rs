//! I-03 Stage 1 安全地板的会话级验收（ADR-005）。
//!
//! 覆盖：
//! - 没有配置任何 permissions 的默认会话也拒绝读取工作区外的 `.env`（地板不依赖
//!   `PermissionEngine`），并写结构化审计；
//! - `apply_patch` 按 `Write` 分类：工作区内补丁在 accept-edits 下放行，工作区外补丁
//!   被拒绝；
//! - 显式 `bypass` 是唯一的关闭方式。

use crate::common;

use common::*;
use indexmap::IndexMap;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::StopReason;
use kiana_config::settings::schema::Settings;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

fn tool_call_step(name: &str, args: serde_json::Value) -> FauxResponseStep {
    let arguments: IndexMap<String, serde_json::Value> = args
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .collect();
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn tool_result_text(harness: &Harness, name: &str) -> String {
    get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
        kiana_ai::types::Message::ToolResult(get_tool_result(harness, name)),
    ))
}

fn permission_denied_reasons(harness: &Harness) -> Vec<String> {
    harness
        .events_of_type("permission_denied")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::PermissionDenied { reason, .. } => Some(reason),
            _ => None,
        })
        .collect()
}

fn settings(value: serde_json::Value) -> Settings {
    let mut settings = Settings::default();
    settings.extra.insert("permissions".to_string(), value);
    settings
}

#[tokio::test]
async fn default_session_denies_dotenv_outside_the_workspace_and_audits() {
    run(async {
        let outside = tempfile::tempdir().expect("outside");
        let env_path = outside.path().join(".env");
        std::fs::write(&env_path, "TOP_SECRET=abc123").expect("write env");

        let state = tempfile::tempdir().expect("state");
        let session_path = state.path().join("session.jsonl");
        let manager = SessionManager::open(&session_path.to_string_lossy(), None, None)
            .expect("open session manager");

        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;

        harness.set_responses(vec![
            tool_call_step("read", json!({ "path": env_path.to_string_lossy() })),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read the env file".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let reasons = permission_denied_reasons(&harness);
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains("environment file outside the workspace")),
            "expected the credential floor to deny, got: {reasons:?}"
        );
        let result = tool_result_text(&harness, "read");
        assert!(result.contains("Permission denied"), "result: {result}");
        assert!(
            !result.contains("TOP_SECRET"),
            "denied read must not leak the file contents: {result}"
        );

        let audit_path = session_path.with_extension("audit.jsonl");
        let audit = std::fs::read_to_string(&audit_path)
            .unwrap_or_else(|error| panic!("audit file {audit_path:?}: {error}"));
        let record: serde_json::Value =
            serde_json::from_str(audit.lines().next().expect("audit line")).expect("audit json");
        assert_eq!(record["toolName"], "read");
        assert_eq!(record["decision"], "deny");
        assert_eq!(record["source"], "safety-floor");
        assert!(
            record["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("environment file outside the workspace"))
        );
        assert!(
            !audit.contains("TOP_SECRET"),
            "audit must not contain file contents: {audit}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn apply_patch_is_gated_by_the_write_policy() {
    run(async {
        let mut settings = settings(json!({ "mode": "accept-edits" }));
        settings
            .extra
            .insert("tools".to_string(), json!({"applyPatch": {"models": ["*"]}}));
        let harness = create_harness(HarnessOptions {
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "apply_patch"),
            "apply_patch must be routed for the faux model"
        );

        // 工作区内：accept-edits 允许。
        harness.set_responses(vec![
            tool_call_step(
                "apply_patch",
                json!({"patch": "*** Begin Patch\n*** Add File: inside.txt\n+hello\n*** End Patch"}),
            ),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("add inside".to_string(), PromptOptions::default())
            .await
            .expect("prompt inside");
        let inside = harness.temp_dir.path().join("inside.txt");
        assert_eq!(
            std::fs::read_to_string(&inside).expect("inside file"),
            "hello\n"
        );

        // 工作区外：不能因为补丁文本没有结构化路径而被当成整个工具放行。
        let outside = tempfile::tempdir().expect("outside");
        let outside_path = outside.path().join("escape.txt");
        let patch = format!(
            "*** Begin Patch\n*** Add File: {}\n+escaped\n*** End Patch",
            outside_path.display()
        );
        harness.set_responses(vec![
            tool_call_step("apply_patch", json!({ "patch": patch })),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("escape".to_string(), PromptOptions::default())
            .await
            .expect("prompt outside");
        assert!(
            !outside_path.exists(),
            "patch outside the workspace must not be written"
        );
        let result = tool_result_text(&harness, "apply_patch");
        assert!(result.contains("Permission denied") || result.contains("approve"), "{result}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn explicit_bypass_is_the_only_opt_out_of_the_floor() {
    run(async {
        let outside = tempfile::tempdir().expect("outside");
        let env_path = outside.path().join(".env");
        std::fs::write(&env_path, "TOP_SECRET=abc123").expect("write env");
        let harness = create_harness(HarnessOptions {
            settings: Some(settings(json!({ "mode": "bypass" }))),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            tool_call_step("read", json!({ "path": env_path.to_string_lossy() })),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("read it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert!(
            permission_denied_reasons(&harness).is_empty(),
            "bypass is an explicit opt-out"
        );
        assert!(tool_result_text(&harness, "read").contains("TOP_SECRET"));
        harness.cleanup();
    })
    .await;
}
