use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_sdk::testing::sample_ok_result;
use kiana_sdk::{
    BudgetKind, CapabilitiesConfig, CiExitCode, ClientInfo, ErrorInfo, EventContext, EventProfile,
    InitializeRequest, InputBlock, KianaClient, KianaOptions, MockTransport, MockTurn,
    PermissionDenial, PermissionEventKind, PermissionMode, PermissionPromptOutcome,
    PermissionPromptOutcomeExt, PermissionPromptRequest, ProtocolCapabilities, ProtocolErrorCode,
    ProtocolStopReason, QueryOptions, ReplayTransport, ResultBudget, ResultErrorCategory,
    ResultObject, ResultObjectExt, ResultSubtype, SdkError, StreamEvent, ToolCallError,
    ToolCallOutput, VersionRange, WorkEvent, WorkEventKind,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

const TEST_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Deserialize, PartialEq)]
struct ReviewReport {
    summary: String,
    issues: Vec<String>,
}

#[tokio::test]
async fn mock_transport_exposes_startup_crash_and_ci_exit_codes() {
    let auth_err = KianaClient::connect_mock(
        MockTransport::new().fail_startup(3, "No models available. Use /login to log in.\n"),
    )
    .await
    .unwrap_err();
    assert!(matches!(auth_err, SdkError::AuthRequired { .. }));
    assert_eq!(auth_err.ci_exit_code(), Some(CiExitCode::AuthError));

    let perm_err =
        KianaClient::connect_mock(MockTransport::new().fail_startup(4, "sandbox blocked startup"))
            .await
            .unwrap_err();
    assert!(matches!(perm_err, SdkError::PermissionDenied { .. }));
    assert_eq!(perm_err.ci_exit_code(), Some(CiExitCode::PermissionDenied));

    let budget_err =
        KianaClient::connect_mock(MockTransport::new().fail_startup(5, "max turns exceeded"))
            .await
            .unwrap_err();
    assert!(matches!(budget_err, SdkError::BudgetExceeded { .. }));
    assert_eq!(
        budget_err.ci_exit_code(),
        Some(CiExitCode::BudgetOrTimeoutExceeded)
    );

    let interrupted = KianaClient::connect_mock(MockTransport::new().fail_startup(130, ""))
        .await
        .unwrap_err();
    assert!(matches!(interrupted, SdkError::Cancelled));
    assert_eq!(interrupted.ci_exit_code(), Some(CiExitCode::Interrupted));

    let usage_err =
        KianaClient::connect_mock(MockTransport::new().fail_startup(2, "unknown option --bad"))
            .await
            .unwrap_err();
    assert!(matches!(usage_err, SdkError::InvalidConfig { .. }));
    assert_eq!(
        usage_err.ci_exit_code(),
        Some(CiExitCode::UsageOrConfigError)
    );
}

#[tokio::test]
async fn result_object_into_ok_classifies_w24_s1_fields_and_ci_exit_codes() {
    let mut auth_res = sample_ok_result("s1", "API key expired");
    auth_res.subtype = ResultSubtype::ErrorDuringExecution;
    auth_res.error_code = Some(ProtocolErrorCode::AuthenticationFailed);
    auth_res.error_category = Some(ResultErrorCategory::AuthError);
    auth_res.exit_code = Some(CiExitCode::AuthError);
    let err = auth_res.into_ok().unwrap_err();
    assert!(matches!(err, SdkError::AuthRequired { .. }));
    assert_eq!(err.ci_exit_code(), Some(CiExitCode::AuthError));

    let mut perm_res = sample_ok_result("s1", "");
    perm_res.subtype = ResultSubtype::ErrorDuringExecution;
    perm_res.permission_denials = vec![PermissionDenial {
        tool_name: "Write".into(),
        reason: "read-only mode".into(),
        target: "src/lib.rs".into(),
    }];
    let err = perm_res.into_ok().unwrap_err();
    assert!(matches!(
        err,
        SdkError::PermissionDenied { ref denials, .. } if denials.len() == 1
    ));
    assert_eq!(err.ci_exit_code(), Some(CiExitCode::PermissionDenied));

    let mut budget_res = sample_ok_result("s1", "turn limit reached");
    budget_res.subtype = ResultSubtype::ErrorBudget;
    budget_res.stop_reason = Some(ProtocolStopReason::TurnCapped);
    budget_res.budget = Some(ResultBudget {
        kind: BudgetKind::Turn,
        limit: 3.0,
        used: 3.0,
    });
    let err = budget_res.into_ok().unwrap_err();
    assert!(matches!(
        err,
        SdkError::BudgetExceeded {
            budget: Some(ResultBudget {
                kind: BudgetKind::Turn,
                ..
            }),
            ..
        }
    ));
    assert_eq!(
        err.ci_exit_code(),
        Some(CiExitCode::BudgetOrTimeoutExceeded)
    );

    let mut aborted_res = sample_ok_result("s1", "cancelled");
    aborted_res.subtype = ResultSubtype::ErrorDuringExecution;
    aborted_res.stop_reason = Some(ProtocolStopReason::Aborted);
    let err = aborted_res.into_ok().unwrap_err();
    assert!(matches!(err, SdkError::Cancelled));
    assert_eq!(err.ci_exit_code(), Some(CiExitCode::Interrupted));

    let mut generic_fail = sample_ok_result("s1", "unexpected provider fault");
    generic_fail.subtype = ResultSubtype::ErrorDuringExecution;
    generic_fail.stop_reason = Some(ProtocolStopReason::Error);
    let err = generic_fail.into_ok().unwrap_err();
    assert!(matches!(err, SdkError::TurnFailed { .. }));

    let rate_limit_info = ErrorInfo {
        code: ProtocolErrorCode::RateLimited,
        message: "429 too many requests".into(),
        retryable: true,
        retry_after_ms: Some(1500),
        http_status: Some(429),
        details: None,
    };
    let err = SdkError::from_error_info(rate_limit_info);
    assert!(matches!(err, SdkError::BudgetExceeded { .. }));
    assert!(err.is_retryable());
    assert_eq!(err.retry_after_ms(), Some(1500));
}

#[tokio::test]
async fn initialize_handshake_negotiates_capabilities_and_rejects_unsupported_versions() {
    let init_req = InitializeRequest {
        protocol_version: VersionRange::default(),
        client_info: Some(ClientInfo {
            name: "test-app".into(),
            version: Some("1.2.3".into()),
        }),
        opt_out_events: vec!["thinking_delta".into()],
        max_line_bytes: Some(256 * 1024),
        event_profile: Some(EventProfile::Compact),
        host_tools: Vec::new(),
    };
    let caps = ProtocolCapabilities {
        multimodal_input: true,
        work_events: true,
        subagent_events: false,
        structured_output: true,
        experimental: false,
    };
    let session = MockTransport::new()
        .session_id("init-session-1")
        .capabilities(caps)
        .with_options(KianaOptions::new().initialize(init_req))
        .connect()
        .await
        .unwrap();

    assert_eq!(session.session_id().as_deref(), Some("init-session-1"));
    let negotiated = session.initialize_response().unwrap();
    assert_eq!(negotiated.protocol_version, "1.0");
    assert_eq!(negotiated.capabilities, caps);
    assert_eq!(negotiated.event_profile, Some(EventProfile::Compact));
    assert_eq!(negotiated.max_line_bytes, 256 * 1024);
    session.close().await.unwrap();

    let bad_req = InitializeRequest {
        protocol_version: VersionRange {
            min: "9.0".into(),
            max: "9.1".into(),
        },
        ..InitializeRequest::default()
    };
    let err = MockTransport::new()
        .with_options(KianaOptions::new().initialize(bad_req))
        .connect()
        .await
        .unwrap_err();
    assert!(matches!(err, SdkError::UnsupportedProtocol { .. }));
    assert_eq!(err.ci_exit_code(), Some(CiExitCode::UsageOrConfigError));
}

#[tokio::test]
async fn custom_tools_multimodal_blocks_and_structured_output_roundtrip() {
    timeout(TEST_TIMEOUT, async {
        let dir = tempfile::tempdir().unwrap();
        let note_file = dir.path().join("note.txt");
        std::fs::write(&note_file, "hello attachment").unwrap();

        let options = KianaOptions::new()
            .capabilities(CapabilitiesConfig::workspace_write())
            .on_tool_sync(
                "lookup_ticket",
                "Look up an internal ticket",
                json!({"type": "object", "properties": {"id": {"type": "string"}}}),
                |req, _| {
                    let id = req.input["id"].as_str().unwrap_or("unknown");
                    Ok(ToolCallOutput::json(json!({"id": id, "status": "open"})))
                },
            )
            .on_tool(
                "flaky_tool",
                "Returns a model-visible error",
                json!({"type": "object"}),
                |_req, _| async move { Err(ToolCallError::model_visible("ticket not found")) },
            )
            .on_permission_sync(|req, _| {
                if req.tool_name == "Read" {
                    Ok(PermissionPromptOutcome::allow())
                } else {
                    Ok(PermissionPromptOutcome::deny("blocked"))
                }
            });

        let perm_prompt = PermissionPromptRequest::from_json_value(&json!({
            "tool_name": "Read",
            "input": {"path": "README.md"},
            "tool_use_id": "perm-1"
        }))
        .unwrap();

        let mock = MockTransport::new()
            .session_id("multi-session")
            .with_options(options)
            .push_turn(
                MockTurn::new()
                    .permission_request("req-perm-1", perm_prompt)
                    .host_tool_call(
                        "req-tool-1",
                        "lookup_ticket",
                        json!({"id": "K-42"}),
                        Some("tu-1".into()),
                    )
                    .host_tool_call("req-tool-2", "flaky_tool", json!({}), Some("tu-2".into()))
                    .ok_structured(
                        "done",
                        json!({"summary": "All checked", "issues": ["K-42"]}),
                    ),
            )
            .push_turn(MockTurn::new().ok_structured("", json!(["item-a", "item-b"])));
        let recorded = mock.recorded_frames();

        let session = mock.connect().await.unwrap();
        assert_eq!(session.session_id().as_deref(), Some("multi-session"));
        assert_eq!(session.registered_tools().len(), 2);

        let report = session
            .prompt_structured::<ReviewReport>(
                vec![
                    InputBlock::text("Review screenshot"),
                    InputBlock::image_bytes("image/png", b"\x89PNG\r\n"),
                    InputBlock::attachment(&note_file),
                ],
                Some(json!({
                    "type": "object",
                    "required": ["summary", "issues"]
                })),
            )
            .await
            .unwrap();
        assert_eq!(
            report.data,
            ReviewReport {
                summary: "All checked".into(),
                issues: vec!["K-42".into()],
            }
        );

        // Second turn with top-level JSON array structured output (W24-S1 PM-09).
        let tags = session
            .prompt_structured::<Vec<String>>("List tags", Some(json!({"type": "array"})))
            .await
            .unwrap();
        assert_eq!(tags.data, vec!["item-a", "item-b"]);

        session.close().await.unwrap();

        let frames = recorded.lock().unwrap();
        assert_eq!(frames[0]["request"]["subtype"], "initialize");
        assert_eq!(
            frames[0]["request"]["host_tools"][0]["name"],
            "lookup_ticket"
        );
        let user_frame = &frames[1];
        assert_eq!(user_frame["type"], "user");
        let blocks = user_frame["message"]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "image");
        assert_eq!(blocks[1]["media_type"], "image/png");
        assert_eq!(blocks[1]["data"], "iVBORw0K");
        assert!(
            blocks[2]["text"]
                .as_str()
                .unwrap()
                .contains("hello attachment")
        );
        assert_eq!(user_frame["json_schema"]["type"], "object");

        // Verify permission & host tool responses were written back accurately.
        let tool_ok = frames
            .iter()
            .find(|f| f["response"]["request_id"] == "req-tool-1")
            .expect("host tool response recorded");
        assert_eq!(tool_ok["response"]["subtype"], "success");
        assert_eq!(tool_ok["response"]["response"]["content"]["id"], "K-42");
        assert_eq!(tool_ok["response"]["response"]["is_error"], false);

        let tool_model_err = frames
            .iter()
            .find(|f| f["response"]["request_id"] == "req-tool-2")
            .expect("model-visible tool error recorded");
        assert_eq!(tool_model_err["response"]["subtype"], "success");
        assert_eq!(tool_model_err["response"]["response"]["is_error"], true);
        assert_eq!(
            tool_model_err["response"]["response"]["content"],
            "ticket not found"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn collect_turn_aggregates_tool_calls_permissions_bash_and_work_events() {
    timeout(TEST_TIMEOUT, async {
        let turn = MockTurn::new()
            .event(StreamEvent::ThinkingDelta {
                delta: "planning...".into(),
                context: EventContext::default(),
            })
            .event(StreamEvent::PermissionRequested {
                tool_name: "Bash".into(),
                action: "execute".into(),
                summary: "cargo test".into(),
                target: "cargo test".into(),
                reason: "needs approval".into(),
                approval_id: Some("apr-1".into()),
                context: EventContext::default(),
            })
            .event(StreamEvent::PermissionDecided {
                tool_name: "Bash".into(),
                decision: "allow-once".into(),
                scope: None,
                reason: Some("approved by user".into()),
                target: "cargo test".into(),
                approval_id: Some("apr-1".into()),
                context: EventContext::default(),
            })
            .event(StreamEvent::ToolStart {
                tool_call_id: "tc-1".into(),
                tool_name: "Bash".into(),
                args: json!({"command": "cargo test"}),
                parent_tool_call_id: None,
                context: EventContext::default(),
            })
            .event(StreamEvent::ToolProgress {
                tool_call_id: "tc-1".into(),
                tool_name: "Bash".into(),
                args: json!({"command": "cargo test"}),
                partial_result: json!({"stdout": "running 2 tests\n"}),
                elapsed_ms: Some(15),
                parent_tool_call_id: None,
                context: EventContext::default(),
            })
            .event(StreamEvent::BashExecutionUpdate {
                id: Some("tc-1".into()),
                delta: "test result: ok.\n".into(),
                context: EventContext::default(),
            })
            .event(StreamEvent::ToolEnd {
                tool_call_id: "tc-1".into(),
                tool_name: "Bash".into(),
                result: json!({"exit_code": 0}),
                is_error: false,
                duration_ms: Some(42.5),
                parent_tool_call_id: None,
                context: EventContext::default(),
            })
            .event(StreamEvent::WorkEvent {
                event: WorkEvent {
                    protocol: 1,
                    seq: 1,
                    at_ms: 1000,
                    work_id: 7,
                    run_id: Some("run-1".into()),
                    plan_id: None,
                    kind: WorkEventKind::Started {
                        profile: "default".into(),
                    },
                },
                context: EventContext::default(),
            })
            .message_text_delta("All tests passed.")
            .ok_text("");

        let session = MockTransport::new()
            .push_turn(turn)
            .connect()
            .await
            .unwrap();
        let summary = session
            .query_with_options("run tests", QueryOptions::new().query_id("q-99"))
            .await
            .unwrap()
            .collect_turn()
            .await
            .unwrap();

        assert_eq!(summary.text, "All tests passed.");
        assert_eq!(summary.thinking, "planning...");
        assert_eq!(summary.bash_output, "test result: ok.\n");
        assert_eq!(summary.result.query_id.as_deref(), Some("q-99"));
        assert_eq!(summary.tool_calls.len(), 1);
        assert_eq!(summary.tool_calls[0].tool_name, "Bash");
        assert_eq!(summary.tool_calls[0].partial_results.len(), 1);
        assert_eq!(summary.tool_calls[0].duration_ms, Some(42.5));
        assert!(summary.tool_calls[0].completed);
        assert_eq!(summary.failed_tool_calls(), 0);
        assert_eq!(summary.permission_events.len(), 2);
        assert!(matches!(
            summary.permission_events[0].kind,
            PermissionEventKind::Requested { .. }
        ));
        assert!(matches!(
            summary.permission_events[1].kind,
            PermissionEventKind::Decided { ref decision, .. } if decision == "allow-once"
        ));
        assert_eq!(summary.work_events.len(), 1);

        session.close().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn replay_transport_replays_recorded_jsonl_deterministically() {
    let transcript = [
        json!({"type": "session", "id": "replay-sess-7"}),
        json!({"type": "text_delta", "delta": "Step 1: "}),
        json!({
            "type": "message_update",
            "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "done"}
        }),
        sample_ok_result("replay-sess-7", "Step 1: done").to_json_value(),
        json!({"type": "text_delta", "delta": "Second turn"}),
        {
            let mut r: ResultObject = sample_ok_result("replay-sess-7", "Second turn");
            r.structured_output = Some(json!({"count": 2}));
            r.to_json_value()
        },
    ]
    .into_iter()
    .map(|v: Value| kiana_json::js_object::stringify(&v))
    .collect::<Vec<_>>()
    .join("\n");

    let stderr_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = stderr_lines.clone();
    let replay = ReplayTransport::from_jsonl(transcript)
        .unwrap()
        .with_options(
            KianaOptions::new()
                .permission_mode(PermissionMode::ReadOnly)
                .on_stderr_line(move |line| sink.lock().unwrap().push(line.to_owned())),
        );
    let session = KianaClient::replay(replay).await.unwrap();
    assert_eq!(session.session_id().as_deref(), Some("replay-sess-7"));

    let turn1 = session.prompt("first").await.unwrap();
    assert_eq!(turn1.text, "Step 1: done");

    #[derive(Debug, Deserialize, PartialEq)]
    struct Counter {
        count: u32,
    }
    let turn2 = session
        .prompt_structured::<Counter>("second", None)
        .await
        .unwrap();
    assert_eq!(turn2.data, Counter { count: 2 });

    session.close().await.unwrap();
    assert!(stderr_lines.lock().unwrap().is_empty());
}
