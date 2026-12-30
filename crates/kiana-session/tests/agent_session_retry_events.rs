//! `test/suite/agent-session-retry-events.test.ts` 的 Rust 移植（4 例）。
//! 其余重试用例见 `agent_session_retry.rs` 与 `agent_session_retry_events_extra.rs`。
#![allow(clippy::collapsible_if)]

use crate::common;

use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
use kiana_ai::types::StopReason;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::json;

fn error_response(message: &str) -> kiana_ai::providers::faux::FauxResponseStep {
    kiana_ai::providers::faux::FauxResponseStep::Message(faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some(message.to_string()),
            ..Default::default()
        },
    ))
}

fn retry_settings(
    max_retries: i64,
    base_delay_ms: i64,
) -> kiana_config::settings::schema::Settings {
    settings_from_json(json!({
        "retry": {
            "enabled": true,
            "maxRetries": max_retries,
            "baseDelayMs": base_delay_ms,
        }
    }))
}

/// TS: "retries after a transient error and succeeds"
#[tokio::test]
async fn retries_after_a_transient_error_and_succeeds() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(retry_settings(3, 1)),
            ..Default::default()
        })
        .await;
        let retry_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&retry_events);
        let _ = harness
            .session
            .subscribe(Arc::new(move |event| match event {
                AgentSessionEvent::AutoRetryStart { attempt, .. } => {
                    sink.lock().unwrap().push(format!("start:{attempt}"));
                }
                AgentSessionEvent::AutoRetryEnd { success, .. } => {
                    sink.lock().unwrap().push(format!("end:{success}"));
                }
                _ => {}
            }));
        harness.set_responses(vec![
            error_response("overloaded_error"),
            faux_text_response("recovered"),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            *retry_events.lock().unwrap(),
            vec!["start:1".to_string(), "end:true".to_string()]
        );
        let will_retry: Vec<bool> = harness
            .events_of_type("agent_end")
            .into_iter()
            .filter_map(|event| match event {
                AgentSessionEvent::AgentEnd { will_retry, .. } => Some(will_retry),
                _ => None,
            })
            .collect();
        assert_eq!(will_retry, vec![true, false]);
        assert_eq!(harness.faux.state().call_count(), 2);
        assert!(!harness.session.is_retrying());
        harness.cleanup();
    })
    .await;
}

/// TS: "retries multiple transient failures and succeeds on the final attempt"
#[tokio::test]
async fn retries_multiple_transient_failures_and_succeeds_on_the_final_attempt() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(retry_settings(3, 1)),
            ..Default::default()
        })
        .await;
        let retry_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&retry_events);
        let _ = harness
            .session
            .subscribe(Arc::new(move |event| match event {
                AgentSessionEvent::AutoRetryStart { attempt, .. } => {
                    sink.lock().unwrap().push(format!("start:{attempt}"));
                }
                AgentSessionEvent::AutoRetryEnd { success, .. } => {
                    sink.lock().unwrap().push(format!("end:{success}"));
                }
                _ => {}
            }));
        harness.set_responses(vec![
            error_response("overloaded_error"),
            error_response("overloaded_error"),
            faux_text_response("success"),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            *retry_events.lock().unwrap(),
            vec![
                "start:1".to_string(),
                "start:2".to_string(),
                "end:true".to_string()
            ]
        );
        assert_eq!(harness.faux.state().call_count(), 3);
        harness.cleanup();
    })
    .await;
}

/// TS: "exhausts max retries and emits a failure event"
#[tokio::test]
async fn exhausts_max_retries_and_emits_a_failure_event() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(retry_settings(2, 1)),
            ..Default::default()
        })
        .await;
        let retry_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&retry_events);
        let _ = harness
            .session
            .subscribe(Arc::new(move |event| match event {
                AgentSessionEvent::AutoRetryStart { attempt, .. } => {
                    sink.lock().unwrap().push(format!("start:{attempt}"));
                }
                AgentSessionEvent::AutoRetryEnd { success, .. } => {
                    sink.lock().unwrap().push(format!("end:{success}"));
                }
                _ => {}
            }));
        harness.set_responses(vec![
            error_response("overloaded_error"),
            error_response("overloaded_error"),
            error_response("overloaded_error"),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(
            *retry_events.lock().unwrap(),
            vec![
                "start:1".to_string(),
                "start:2".to_string(),
                "end:false".to_string()
            ]
        );
        let will_retry: Vec<bool> = harness
            .events_of_type("agent_end")
            .into_iter()
            .filter_map(|event| match event {
                AgentSessionEvent::AgentEnd { will_retry, .. } => Some(will_retry),
                _ => None,
            })
            .collect();
        assert_eq!(will_retry, vec![true, true, false]);
        assert_eq!(harness.faux.state().call_count(), 3);
        assert!(!harness.session.is_retrying());
        harness.cleanup();
    })
    .await;
}

/// TS: "finalizes retry state when abort is requested after a retry attempt fails"
#[tokio::test]
async fn finalizes_retry_state_when_abort_is_requested_after_a_retry_attempt_fails() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(retry_settings(3, 0)),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            error_response("overloaded_error"),
            error_response("overloaded_error"),
        ]);
        let error_count = Arc::new(Mutex::new(0u32));
        let counter = Arc::clone(&error_count);
        let session = harness.session.clone();
        let _ = harness.session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::MessageEnd { message } = event
                && let Some(assistant) = message.as_assistant()
                && assistant.stop_reason == StopReason::Error
            {
                let mut count = counter.lock().unwrap();
                *count += 1;
                if *count == 2 {
                    let session = session.clone();
                    std::mem::drop(count);
                    session.request_abort();
                }
            }
        }));
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(harness.session.retry_attempt(), 0);
        let last_agent_end = harness.events_of_type("agent_end").pop();
        assert!(matches!(
            last_agent_end,
            Some(AgentSessionEvent::AgentEnd {
                will_retry: false,
                ..
            })
        ));
        let last_retry_end = harness.events_of_type("auto_retry_end").into_iter().last();
        assert!(matches!(
            last_retry_end,
            Some(AgentSessionEvent::AutoRetryEnd {
                success: false,
                attempt: 1,
                final_error: Some(ref error),
            }) if error == "Retry cancelled"
        ));
        harness.cleanup();
    })
    .await;
}

// -- #415：空回答、纯思考、文字工具调用与超时 ---------------------------------

use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexMap;
use kiana_agent_core::SessionTelemetry;
use kiana_agent_core::types::{AgentTool, AgentToolError, AgentToolExecute};
use kiana_ai::providers::faux::{FauxContent, FauxResponseStep, faux_thinking, faux_tool_call};
use kiana_ai::types::{AssistantContentBlock, UserContentBlock};

fn stop_response(content: impl Into<FauxContent>) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        content,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Stop),
            ..Default::default()
        },
    ))
}

fn empty_stop_response() -> FauxResponseStep {
    stop_response(Vec::<AssistantContentBlock>::new())
}

struct EchoTool {
    executed: Arc<AtomicUsize>,
}

impl AgentToolExecute for EchoTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: serde_json::Value,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<kiana_agent_core::types::AgentToolResult<serde_json::Value>, AgentToolError>,
    > {
        self.executed.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(kiana_agent_core::types::AgentToolResult {
                content: vec![UserContentBlock::Text(kiana_ai::types::TextContent {
                    kind_text: kiana_ai::types::TextKind::Text,
                    text: "echoed".to_string(),
                    text_signature: None,
                })],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn echo_tool(executed: Arc<AtomicUsize>) -> AgentTool {
    AgentTool {
        name: "echo".to_string(),
        label: "Echo".to_string(),
        description: "Echo text back".to_string(),
        parameters: json!({
            "type": "object",
            "properties": { "text": { "type": "string" } },
            "required": ["text"]
        }),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(EchoTool { executed }),
    }
}

fn tool_args(pairs: &[(&str, &str)]) -> IndexMap<String, serde_json::Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), json!(value)))
        .collect()
}

fn content_retry_settings() -> kiana_config::settings::schema::Settings {
    retry_settings(3, 0)
}

fn retry_start_events(harness: &Harness) -> Vec<(u64, u64, String)> {
    harness
        .events_of_type("auto_retry_start")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::AutoRetryStart {
                attempt,
                max_attempts,
                error_message,
                ..
            } => Some((attempt, max_attempts, error_message)),
            _ => None,
        })
        .collect()
}

fn retry_end_events(harness: &Harness) -> Vec<(bool, u64, Option<String>)> {
    harness
        .events_of_type("auto_retry_end")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::AutoRetryEnd {
                success,
                attempt,
                final_error,
            } => Some((success, attempt, final_error)),
            _ => None,
        })
        .collect()
}

fn will_retry_flags(harness: &Harness) -> Vec<bool> {
    harness
        .events_of_type("agent_end")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::AgentEnd { will_retry, .. } => Some(will_retry),
            _ => None,
        })
        .collect()
}

/// 第一次空回答、第二次正常：只重试一次，短提醒只出现在第二次请求的副本里。
#[tokio::test]
async fn empty_reply_retries_once_and_succeeds_with_request_only_reminder() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            ..Default::default()
        })
        .await;
        let requests: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let first_requests = Arc::clone(&requests);
        let second_requests = Arc::clone(&requests);
        harness.set_responses(vec![
            FauxResponseStep::message_factory(move |input| {
                let captured = user_texts_in_context(&input.context.0);
                let requests = Arc::clone(&first_requests);
                async move {
                    requests.lock().unwrap().push(captured);
                    faux_assistant_message(
                        Vec::<AssistantContentBlock>::new(),
                        FauxAssistantMessageOptions::default(),
                    )
                }
            }),
            FauxResponseStep::message_factory(move |input| {
                let captured = user_texts_in_context(&input.context.0);
                let requests = Arc::clone(&second_requests);
                async move {
                    requests.lock().unwrap().push(captured);
                    faux_assistant_message("正常回答", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 2);
        let captured = requests.lock().unwrap().clone();
        assert_eq!(captured.len(), 2);
        assert!(
            !captured[0]
                .iter()
                .any(|text| text.contains("上一轮回答是空的")),
            "第一次请求不应带重试提醒：{captured:?}"
        );
        assert!(
            captured[1]
                .iter()
                .any(|text| text == "上一轮回答是空的，请直接给出正文回答。"),
            "第二次请求应带空回答提醒：{captured:?}"
        );
        assert_eq!(
            retry_start_events(&harness),
            vec![(1, 2, "模型没有给出回答".to_string())]
        );
        assert_eq!(retry_end_events(&harness), vec![(true, 1, None)]);
        assert_eq!(will_retry_flags(&harness), vec![true, false]);
        assert_eq!(get_assistant_texts(&harness).last().unwrap(), "正常回答");

        // 提醒只加到请求副本，不落会话历史。
        assert!(
            !get_user_texts(&harness)
                .iter()
                .any(|text| text.contains("上一轮回答是空的"))
        );
        assert!(!format!("{:?}", harness.session_entries()).contains("上一轮回答是空的"));
        assert!(!harness.session.is_retrying());
        assert_eq!(harness.session.retry_attempt(), 0);
        harness.cleanup();
    })
    .await;
}

/// 一直空回答：最多重试 2 次，耗尽后发最终失败事件和中文指引。
#[tokio::test]
async fn empty_replies_exhaust_content_retries_with_chinese_guidance() {
    run(async {
        let telemetry = Arc::new(
            SessionTelemetry::new().with_capture(kiana_telemetry::ContentCapture::enabled()),
        );
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            telemetry: Some(Arc::clone(&telemetry)),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            empty_stop_response(),
            empty_stop_response(),
            empty_stop_response(),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 3);
        assert_eq!(
            retry_start_events(&harness),
            vec![
                (1, 2, "模型没有给出回答".to_string()),
                (2, 2, "模型没有给出回答".to_string()),
            ]
        );
        let ends = retry_end_events(&harness);
        assert_eq!(ends.len(), 1);
        let (success, attempt, final_error) = &ends[0];
        assert!(!success);
        assert_eq!(*attempt, 2);
        let final_error = final_error.as_deref().expect("final_error");
        assert!(final_error.contains("模型没有给出回答"), "{final_error}");
        assert!(final_error.contains("已自动重试 2 次"), "{final_error}");
        assert!(final_error.contains("/model"), "{final_error}");
        assert_eq!(will_retry_flags(&harness), vec![true, true, false]);
        assert!(!harness.session.is_retrying());
        assert_eq!(harness.session.retry_attempt(), 0);

        let logs = format!("{:?}", telemetry.recorded_logs());
        assert!(
            logs.contains("api retry attempt=1 reason=empty_response"),
            "{logs}"
        );
        assert!(
            logs.contains("api retry attempt=2 reason=empty_response"),
            "{logs}"
        );
        harness.cleanup();
    })
    .await;
}

/// 只有思考没有正文：按独立原因重试，并在下一次请求附上对应提醒。
#[tokio::test]
async fn thinking_only_reply_retries_with_thinking_reminder() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            ..Default::default()
        })
        .await;
        let requests: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let second_requests = Arc::clone(&requests);
        harness.set_responses(vec![
            stop_response(faux_thinking("先分析一下")),
            FauxResponseStep::message_factory(move |input| {
                let captured = user_texts_in_context(&input.context.0);
                let requests = Arc::clone(&second_requests);
                async move {
                    requests.lock().unwrap().push(captured);
                    faux_assistant_message("正常回答", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 2);
        assert_eq!(
            retry_start_events(&harness),
            vec![(1, 2, "模型只思考没有回答".to_string())]
        );
        assert_eq!(retry_end_events(&harness), vec![(true, 1, None)]);
        let captured = requests.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        assert!(
            captured[0]
                .iter()
                .any(|text| text == "上一轮只输出了思考、没有正文回答，请直接给出正文回答。"),
            "{captured:?}"
        );
        assert_eq!(get_assistant_texts(&harness).last().unwrap(), "正常回答");
        harness.cleanup();
    })
    .await;
}

/// 把工具调用写成文字：只重试，绝不执行文字里解析出的工具。
#[tokio::test]
async fn text_tool_call_reply_retries_without_executing_tools() {
    run(async {
        let executed = Arc::new(AtomicUsize::new(0));
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            tools: Some(vec![echo_tool(Arc::clone(&executed))]),
            ..Default::default()
        })
        .await;
        let requests: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let second_requests = Arc::clone(&requests);
        harness.set_responses(vec![
            stop_response(
                "<tool_call>{\"name\":\"echo\",\"arguments\":{\"text\":\"hi\"}}</tool_call>",
            ),
            FauxResponseStep::message_factory(move |input| {
                let captured = user_texts_in_context(&input.context.0);
                let requests = Arc::clone(&second_requests);
                async move {
                    requests.lock().unwrap().push(captured);
                    faux_assistant_message("正常回答", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 2);
        assert_eq!(
            retry_start_events(&harness),
            vec![(1, 2, "模型把工具调用写成了文字".to_string())]
        );
        assert_eq!(retry_end_events(&harness), vec![(true, 1, None)]);
        let captured = requests.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        assert!(
            captured[0].iter().any(|text| text
                == "上一轮把工具调用写成了文字，没有真正调用工具。需要调用工具时请使用工具调用格式；否则请直接给出正文回答。"),
            "{captured:?}"
        );
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert!(harness.events_of_type("tool_execution_start").is_empty());
        assert!(
            harness
                .session
                .messages()
                .iter()
                .all(|message| message.role() != "toolResult")
        );
        assert_eq!(get_assistant_texts(&harness).last().unwrap(), "正常回答");
        harness.cleanup();
    })
    .await;
}

/// 正文里引用 `<tool_call>` 示例：不算文字工具调用，不重试也不执行。
#[tokio::test]
async fn prose_example_with_tool_call_markup_does_not_retry_or_execute() {
    run(async {
        let executed = Arc::new(AtomicUsize::new(0));
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            tools: Some(vec![echo_tool(Arc::clone(&executed))]),
            ..Default::default()
        })
        .await;
        let answer = "工具调用示例：<tool_call>{\"name\":\"echo\",\"arguments\":{\"text\":\"hi\"}}</tool_call>";
        harness.set_responses(vec![stop_response(answer)]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 1);
        assert!(retry_start_events(&harness).is_empty());
        assert!(retry_end_events(&harness).is_empty());
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert!(harness.events_of_type("tool_execution_start").is_empty());
        assert_eq!(get_assistant_texts(&harness).last().unwrap(), answer);
        harness.cleanup();
    })
    .await;
}

/// 工具执行过之后再遇到空回答：只省略空回答，不重复执行工具，工具结果保留。
#[tokio::test]
async fn tool_result_survives_empty_reply_retry_without_rerunning_tool() {
    run(async {
        let executed = Arc::new(AtomicUsize::new(0));
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            tools: Some(vec![echo_tool(Arc::clone(&executed))]),
            ..Default::default()
        })
        .await;
        let third_request: Arc<Mutex<Option<(Vec<String>, Vec<(String, bool)>)>>> =
            Arc::new(Mutex::new(None));
        let sink = Arc::clone(&third_request);
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("echo", tool_args(&[("text", "hi")])),
                StopReason::ToolUse,
            ),
            empty_stop_response(),
            FauxResponseStep::message_factory(move |input| {
                let users = user_texts_in_context(&input.context.0);
                let roles = input
                    .context
                    .0
                    .messages
                    .iter()
                    .map(|message| {
                        let empty_assistant = match message {
                            kiana_ai::types::Message::Assistant(assistant) => {
                                assistant.content.is_empty()
                                    || assistant.content.iter().all(|block| {
                                        matches!(
                                            block,
                                            AssistantContentBlock::Text(text)
                                                if text.text.trim().is_empty()
                                        )
                                    })
                            }
                            _ => false,
                        };
                        (message.role().to_string(), empty_assistant)
                    })
                    .collect();
                let sink = Arc::clone(&sink);
                async move {
                    *sink.lock().unwrap() = Some((users, roles));
                    faux_assistant_message("完成", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(harness.faux.state().call_count(), 3);
        assert_eq!(
            retry_start_events(&harness),
            vec![(1, 2, "模型没有给出回答".to_string())]
        );
        assert_eq!(retry_end_events(&harness), vec![(true, 1, None)]);
        let tool_result = get_tool_result(&harness, "echo");
        assert_eq!(tool_result.tool_name, "echo");
        let captured = third_request
            .lock()
            .unwrap()
            .clone()
            .expect("third request");
        let (users, roles) = captured;
        assert!(
            users
                .iter()
                .any(|text| text == "上一轮回答是空的，请直接给出正文回答。"),
            "{users:?}"
        );
        assert!(
            roles.iter().any(|(role, _)| role == "toolResult"),
            "已执行工具的结果应保留：{roles:?}"
        );
        assert!(
            !roles.iter().any(|(_, empty)| *empty),
            "空回答本身应被省略：{roles:?}"
        );
        assert_eq!(
            roles.iter().filter(|(role, _)| role == "assistant").count(),
            1,
            "只剩执行工具的那条 assistant：{roles:?}"
        );
        harness.cleanup();
    })
    .await;
}

/// 超时按断线重试，并保留已执行工具的结果、不重复执行工具。
#[tokio::test]
async fn timeout_after_tool_execution_retries_without_rerunning_tool() {
    run(async {
        let telemetry = Arc::new(
            SessionTelemetry::new().with_capture(kiana_telemetry::ContentCapture::enabled()),
        );
        let executed = Arc::new(AtomicUsize::new(0));
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            telemetry: Some(Arc::clone(&telemetry)),
            tools: Some(vec![echo_tool(Arc::clone(&executed))]),
            ..Default::default()
        })
        .await;
        let third_request: Arc<Mutex<Option<Vec<(String, bool)>>>> = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&third_request);
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("echo", tool_args(&[("text", "hi")])),
                StopReason::ToolUse,
            ),
            error_response("The network request timed out. Target endpoint http://localhost:8123."),
            FauxResponseStep::message_factory(move |input| {
                let roles = input
                    .context
                    .0
                    .messages
                    .iter()
                    .map(|message| {
                        let empty_assistant = match message {
                            kiana_ai::types::Message::Assistant(assistant) => {
                                assistant.content.is_empty()
                                    || assistant.content.iter().all(|block| {
                                        matches!(
                                            block,
                                            AssistantContentBlock::Text(text)
                                                if text.text.trim().is_empty()
                                        )
                                    })
                            }
                            _ => false,
                        };
                        (message.role().to_string(), empty_assistant)
                    })
                    .collect();
                let sink = Arc::clone(&sink);
                async move {
                    *sink.lock().unwrap() = Some(roles);
                    faux_assistant_message("超时后恢复", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(harness.faux.state().call_count(), 3);
        let starts = retry_start_events(&harness);
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].0, 1);
        assert_eq!(starts[0].1, 3);
        assert!(
            starts[0].2.contains("The network request timed out"),
            "{:?}",
            starts[0]
        );
        assert_eq!(retry_end_events(&harness), vec![(true, 1, None)]);
        assert_eq!(will_retry_flags(&harness), vec![true, false]);
        let logs = format!("{:?}", telemetry.recorded_logs());
        assert!(
            logs.contains("api retry attempt=1 reason=timeout"),
            "{logs}"
        );
        let roles = third_request
            .lock()
            .unwrap()
            .clone()
            .expect("third request");
        assert!(roles.iter().any(|(role, _)| role == "toolResult"));
        assert!(!roles.iter().any(|(_, empty)| *empty));
        assert_eq!(get_assistant_texts(&harness).last().unwrap(), "超时后恢复");
        harness.cleanup();
    })
    .await;
}

/// 不可达端点仍不重试（#415 只放开超时，保留 `unreachable_endpoint` 排除）。
#[tokio::test]
async fn unreachable_endpoint_error_is_still_not_retried() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(content_retry_settings()),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![error_response(
            "Network error from a refused connection. Target endpoint http://localhost:8123.",
        )]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(harness.faux.state().call_count(), 1);
        assert!(retry_start_events(&harness).is_empty());
        assert!(retry_end_events(&harness).is_empty());
        assert_eq!(will_retry_flags(&harness), vec![false]);
        assert_eq!(harness.session.retry_attempt(), 0);
        harness.cleanup();
    })
    .await;
}

/// 内容重试退避期间取消：发取消事件、清掉提醒，下一次新请求不再带旧提醒。
#[tokio::test]
async fn cancelling_content_retry_clears_reminder_for_next_prompt() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "retry": { "enabled": true, "maxRetries": 3, "baseDelayMs": 1000 }
            }))),
            ..Default::default()
        })
        .await;
        let session = harness.session.clone();
        let cancelled = Arc::new(Mutex::new(false));
        let sink = Arc::clone(&cancelled);
        let _ = harness.session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::AutoRetryStart { .. } = event {
                let mut done = sink.lock().unwrap();
                if !*done {
                    *done = true;
                    drop(done);
                    session.request_abort();
                }
            }
        }));
        let requests: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let second_requests = Arc::clone(&requests);
        harness.set_responses(vec![
            empty_stop_response(),
            FauxResponseStep::message_factory(move |input| {
                let captured = user_texts_in_context(&input.context.0);
                let requests = Arc::clone(&second_requests);
                async move {
                    requests.lock().unwrap().push(captured);
                    faux_assistant_message("新一轮正常回答", Default::default())
                }
            }),
        ]);
        harness
            .session
            .prompt("test".to_string(), PromptOptions::default())
            .await
            .unwrap();

        assert!(*cancelled.lock().unwrap());
        assert_eq!(harness.faux.state().call_count(), 1);
        let ends = retry_end_events(&harness);
        assert_eq!(ends, vec![(false, 1, Some("Retry cancelled".to_string()))]);
        assert!(!harness.session.is_retrying());
        assert!(!format!("{:?}", harness.session_entries()).contains("上一轮回答是空的"));

        harness
            .session
            .prompt("second".to_string(), PromptOptions::default())
            .await
            .unwrap();
        let captured = requests.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        assert!(
            !captured[0]
                .iter()
                .any(|text| text.contains("上一轮回答是空的")),
            "上一轮的提醒不应带进新请求：{captured:?}"
        );
        assert_eq!(
            get_assistant_texts(&harness).last().unwrap(),
            "新一轮正常回答"
        );
        harness.cleanup();
    })
    .await;
}

/// A refusal wins over a transient-looking error and over length recovery.
#[tokio::test]
async fn model_refusal_stops_recovery_and_is_preserved_in_the_session() {
    use kiana_ai::model_refusal::MODEL_REFUSAL_DIAGNOSTIC;
    use kiana_ai::types::AssistantMessageDiagnostic;
    use kiana_session_core::session_manager::SessionManager;

    run(async {
        for stop in [StopReason::Error, StopReason::Length] {
            let temp = tempfile::tempdir().unwrap();
            let directory = temp.path().to_str().unwrap();
            let manager = SessionManager::create(directory, Some(directory), None).unwrap();
            let executed = Arc::new(AtomicUsize::new(0));
            let harness = create_harness(HarnessOptions {
                settings: Some(content_retry_settings()),
                session_manager: Some(manager),
                temp_dir: Some(temp),
                tools: Some(vec![echo_tool(Arc::clone(&executed))]),
                ..Default::default()
            })
            .await;
            let mut refusal = faux_assistant_message(
                "模型拒答：无法完成这个虚构请求。",
                FauxAssistantMessageOptions {
                    stop_reason: Some(stop),
                    error_message: (stop == StopReason::Error).then(|| "529: overloaded".into()),
                    ..Default::default()
                },
            );
            refusal
                .content
                .push(AssistantContentBlock::ToolCall(faux_tool_call(
                    "echo",
                    tool_args(&[("text", "unexpected execution")]),
                )));
            refusal.diagnostics = Some(vec![AssistantMessageDiagnostic {
                kind: MODEL_REFUSAL_DIAGNOSTIC.into(),
                ..Default::default()
            }]);
            harness.set_responses(vec![
                FauxResponseStep::Message(refusal),
                faux_text_response("unexpected retry"),
            ]);
            harness
                .session
                .prompt("test".to_string(), PromptOptions::default())
                .await
                .unwrap();

            assert_eq!(harness.faux.state().call_count(), 1);
            assert_eq!(executed.load(Ordering::SeqCst), 0);
            assert_eq!(will_retry_flags(&harness), [false]);
            assert!(retry_start_events(&harness).is_empty());
            let file = harness.session.session_file().unwrap();
            harness.session.dispose();
            let reopened = SessionManager::open(&file, None, None).unwrap();
            assert!(reopened.get_entries().iter().any(|entry| {
                let replay = json!(entry);
                replay["message"]["diagnostics"][0]["type"] == MODEL_REFUSAL_DIAGNOSTIC
                    && replay["message"]["content"][0]["text"] == "模型拒答：无法完成这个虚构请求。"
            }));
            harness.cleanup();
        }
    })
    .await;
}
