//! `send_message_to_user`：边干边给用户捎一句话，不结束当前回合。

use crate::common;

use common::*;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{StopReason, UserContentBlock};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::json;

fn hook_notifications(harness: &Harness) -> Vec<(String, String, String)> {
    harness
        .events_of_type("hook_notification")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::HookNotification {
                message,
                level,
                hook_event,
            } => Some((message, level, hook_event)),
            _ => None,
        })
        .collect()
}

fn tool_result_text(result: &kiana_ai::types::ToolResultMessage) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn send_message_to_user_continues_the_turn_and_notifies_the_user() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        assert!(
            harness
                .session
                .get_active_tool_names()
                .contains(&"send_message_to_user".to_string())
        );
        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "send_message_to_user",
                    serde_json::from_value(json!({"message": "正在检查测试结果"})).unwrap(),
                ),
                StopReason::ToolUse,
            ),
            common::faux_text_response("最终回答"),
        ]);
        harness
            .session
            .prompt("start".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(harness.get_pending_response_count(), 0);
        let result = common::get_tool_result(&harness, "send_message_to_user");
        assert!(!result.is_error);
        assert_eq!(tool_result_text(&result), r#"{"delivered":true}"#);
        assert_eq!(
            hook_notifications(&harness),
            vec![(
                "正在检查测试结果".to_string(),
                "info".to_string(),
                "agent_message".to_string()
            )]
        );
        assert!(
            common::get_assistant_texts(&harness)
                .iter()
                .any(|text| text.contains("最终回答"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn send_message_to_user_accepts_a_warning_level() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness
            .session
            .execute_tool_for_host(
                "send_message_to_user",
                json!({"message": "这一步可能失败", "level": "warning"}),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            hook_notifications(&harness),
            vec![(
                "这一步可能失败".to_string(),
                "warning".to_string(),
                "agent_message".to_string()
            )]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn send_message_to_user_rejects_empty_and_too_long_messages() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        for args in [
            json!({"message": "   "}),
            json!({"message": "x".repeat(2001)}),
            json!({"message": "hello", "level": "loud"}),
        ] {
            let error = harness
                .session
                .execute_tool_for_host("send_message_to_user", args, None)
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("send_message_to_user"),
                "{error}"
            );
        }
        assert!(hook_notifications(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn send_message_to_user_is_rate_limited_after_five_messages_per_minute() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        for index in 0..5 {
            harness
                .session
                .execute_tool_for_host(
                    "send_message_to_user",
                    json!({"message": format!("进度 {index}")}),
                    None,
                )
                .await
                .unwrap();
        }
        let error = harness
            .session
            .execute_tool_for_host("send_message_to_user", json!({"message": "第六条"}), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("rate limited"), "{error}");
        assert_eq!(hook_notifications(&harness).len(), 5);
        harness.cleanup();
    })
    .await;
}
