//! WP05-AC19：无 UI 启动下的 shell 执行、诊断与 sweep 接口。
#![allow(clippy::arc_with_non_send_sync)]

use crate::common;
use crate::session_support;

use common::{
    HarnessOptions, create_harness, faux_text_response, get_tool_result, settings_from_json,
};
use indexmap::IndexMap;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, FauxResponseStep, faux_tool_call};
use kiana_ai::types::{StopReason, UserContentBlock};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;
use session_support::run;

fn bash_step(command: &str) -> FauxResponseStep {
    let mut args = IndexMap::new();
    args.insert("command".to_string(), json!(command));
    FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
        faux_tool_call("bash", args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn tool_output_text(content: &[UserContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

#[tokio::test]
async fn headless_shell_smoke() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"},
                "shell": {"snapshot": {"enabled": false}, "login": false},
            }))),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![bash_step("printf ok"), faux_text_response("done")]);
        harness
            .session
            .prompt("run".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "bash");
        assert!(!result.is_error);
        assert!(tool_output_text(&result.content).contains("ok"));
        assert!(result.details.is_none());
        assert_eq!(
            harness.session.session_cwd(),
            harness.temp_dir.path().to_string_lossy()
        );
        assert!(
            harness
                .session
                .sweep_background_tasks()
                .await
                .expect("sweep")
                .is_none()
        );
        harness.cleanup();

        // 普通文件不能作为快照目录的父路径，创建目录会返回 ENOTDIR。
        let blocked = tempfile::tempdir().expect("blocked snapshot temp dir");
        let file = blocked.path().join("afile");
        std::fs::write(&file, b"blocked").expect("write snapshot blocker");
        let snapshot_dir = file.join("child");
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "permissions": {"mode": "bypass"},
                "shell": {
                    "snapshot": {"enabled": true, "dir": snapshot_dir.to_string_lossy()},
                    "login": false,
                },
            }))),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![bash_step("printf ok"), faux_text_response("done")]);
        harness
            .session
            .prompt("run".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let result = get_tool_result(&harness, "bash");
        assert!(!result.is_error);
        let output = tool_output_text(&result.content);
        assert!(output.contains("ok"));
        let details = result.details.expect("details");
        let diagnostics = details["shellDiagnostics"]
            .as_array()
            .expect("shell diagnostics");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0]["type"], "warning");
        let warning = "shell snapshot unavailable; falling back to login shell";
        assert!(
            diagnostics[0]["message"]
                .as_str()
                .expect("diagnostic message")
                .contains(warning)
        );
        assert!(!output.contains(warning));
        harness.cleanup();
    })
    .await;
}
