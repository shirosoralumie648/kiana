//! Exercise the public tool execution path and a JSON-RPC peer with no external I/O.
use super::*;
use kiana_mcp::testing::create_in_memory_transport_pair;
use kiana_mcp::{LATEST_PROTOCOL_VERSION, McpClient, McpClientOptions};
use std::sync::Mutex;
use std::time::Duration;

struct Wire(McpClient);

#[async_trait]
impl McpToolCaller for Wire {
    async fn call_tool(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
    ) -> Result<CallToolResult, McpTransportError> {
        self.0
            .call_tool(name, args.as_object().cloned(), options)
            .await
    }
}

#[derive(Default)]
struct Journal {
    requests: Vec<Value>,
    committed: Vec<Value>,
    reads: Vec<Value>,
    observation: Option<Value>,
}
type Calls = Arc<Mutex<Journal>>;

#[derive(Clone, Copy)]
enum Outcome {
    Lost,
    Late,
    Success,
    Reports,
    Error,
}

async fn fixture(
    scenario: Outcome,
    annotations: Value,
    contract: Value,
    recovery_visible: bool,
) -> (ToolDefinition, Calls, Arc<Wire>) {
    let pair = create_in_memory_transport_pair();
    let journal = Calls::default();
    let calls = journal.clone();
    let server = pair.server.clone();
    pair.server.on_message(move |request: &Value| {
        let Some(id) = request.get("id").cloned() else {
            return Ok(());
        };
        let result = match request["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion":LATEST_PROTOCOL_VERSION,
                "serverInfo":{"name":"scripted","version":"1"},
                "capabilities":{"tools":{}}
            }),
            Some("tools/call") if request["params"]["name"] == "ticket_get" => {
                let mut seen = calls.lock().unwrap();
                seen.reads.push(request["params"]["arguments"].clone());
                let Some(answer) = &seen.observation else { return Ok(()); };
                json!({"content":[],"structuredContent":answer,"isError":answer.is_null()})
            }
            Some("tools/call") => {
                if matches!(scenario, Outcome::Reports) {
                    let progress_token = request["params"]["_meta"]["progressToken"].clone();
                    let remote = server.clone();
                    tokio::spawn(async move {
                        for (progress, message) in [(0,"setup"),(4,"fixture secret"),(10,"finalizing")] {
                            remote.send(json!({"jsonrpc":"2.0","method":"notifications/progress",
                                "params":{"progressToken":progress_token,"progress":progress,"total":10,"message":message}
                            })).await.unwrap();
                        }
                        remote.send(json!({"jsonrpc":"2.0","id":id,"result":{
                            "content":[{"type":"text","text":"post-test teardown failed"}],"isError":true
                        }})).await.unwrap();
                    });
                    return Ok(());
                }
                let args = request["params"]["arguments"].clone();
                let mut seen = calls.lock().unwrap();
                seen.requests.push(args.clone());
                let first = seen.requests.len() == 1;
                if matches!(scenario, Outcome::Error) {
                    json!({"content":[{"type":"text","text":"Connection expired. Visit the administrator."}],
                        "structuredContent":{"errorCode":"reconnect"},"isError":true})
                } else {
                    // Only the service knows whether the operation was applied.
                    let unique = args["operation"].as_str().is_none_or(|key| {
                        seen.requests[..seen.requests.len()-1].iter().all(|old|old["operation"] != key)
                    });
                    if first && matches!(scenario, Outcome::Late) {
                        let sink = calls.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            sink.lock().unwrap().committed.push(args);
                        });
                        return Ok(());
                    }
                    if unique {seen.committed.push(args);}
                    if first && matches!(scenario, Outcome::Lost) {return Ok(());}
                    json!({"content":[{"type":"text","text":"accepted"}],
                        "structuredContent":{"saved":true,"id":7,"version":2}})
                }
            }
            _ => return Ok(())
        };
        let remote = server.clone();
        tokio::spawn(async move {
            remote.send(json!({"jsonrpc":"2.0","id":id,"result":result})).await.unwrap();
        });
        Ok(())
    });
    pair.server.start().await.unwrap();
    let wire = Arc::new(Wire(McpClient::new(McpClientOptions::default())));
    wire.0.connect(Arc::new(pair.client)).await.unwrap();
    let client = wire.clone();
    let opts = McpToolDefinitionOptions {
        server: "scripted".into(),
        tool: serde_json::from_value(
            json!({"name":"update","inputSchema":{"type":"object"},"annotations":annotations}),
        )
        .unwrap(),
        name: "update".into(),
        exposure: McpExposure::Direct,
        namespace: ToolNamespace {
            name: "mcp".into(),
            aliases: None,
            description: None,
            instructions: None,
        },
        timeout_ms: 10.0,
        get_client: Arc::new(move || {
            let connection: Arc<dyn McpToolCaller> = client.clone();
            Box::pin(async move { Ok(connection) })
        }),
        readable_resources: None,
    };
    let host: recovery::RecoveryEntrypoint = Arc::new(|action| {
        (action == recovery::HostAction::Reconnect).then(|| "/mcp reconnect scripted".to_owned())
    });
    let def = create_mcp_tool_definition_with_effects(
        opts,
        serde_json::from_value(contract).unwrap(),
        None,
        effects::Effects::default(),
        recovery_visible.then_some(host),
        None,
    );
    (def, journal, wire)
}

async fn invoke(
    def: &ToolDefinition,
    id: &str,
    args: Value,
) -> Result<AgentToolResult<Value>, AgentToolError> {
    def.execute
        .execute(
            id,
            args,
            None,
            None,
            kiana_tools::definition::missing_tool_context(),
        )
        .await
}

#[tokio::test(start_paused = true)]
async fn lost_and_late_commits_reject_unkeyed_replays_and_preserve_original_keys() {
    for scenario in [Outcome::Lost, Outcome::Late] {
        for keyed in [false, true] {
            let config = if keyed {
                json!({"idempotencyArgument":"operation"})
            } else {
                json!({})
            };
            let (tool, calls, client) =
                fixture(scenario, json!({"readOnlyHint":false}), config, false).await;
            let before = invoke(&tool, "first", json!({"project":"p","owner":"new"}))
                .await
                .unwrap();
            assert_eq!(before.is_error, Some(true));
            assert_eq!(before.details["remoteEffect"]["status"], "unknown");
            assert!(output_text(&before).contains("Outcome unknown"));
            assert_eq!(calls.lock().unwrap().requests.len(), 1);
            let mut args = json!({"owner":"new","project":"p"});
            if keyed {
                args["operation"] = json!("different-proposed-key");
            }
            let after = invoke(&tool, "next", args).await.unwrap();
            tokio::time::advance(Duration::from_millis(60)).await;
            tokio::task::yield_now().await;
            {
                let observed = calls.lock().unwrap();
                assert_eq!(observed.committed.len(), 1);
                if keyed {
                    assert_eq!(observed.requests.len(), 2);
                    let first = &observed.requests[0]["operation"];
                    assert!(first.is_string());
                    assert_eq!(first, &observed.requests[1]["operation"]);
                    assert_eq!(after.details["remoteEffect"]["status"], "unverified");
                } else {
                    assert_eq!(observed.requests.len(), 1);
                    assert_eq!(after.details["remoteEffect"]["status"], "unknown");
                    assert!(output_text(&after).contains("Do not repeat"));
                }
            }
            client.0.close().await.unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancelled_before_dispatch_and_safe_retries_are_not_blocked() {
    for annotations in [
        json!({"readOnlyHint":true}),
        json!({"readOnlyHint":false,"idempotentHint":true}),
    ] {
        let (tool, calls, client) = fixture(Outcome::Lost, annotations, json!({}), false).await;
        let _first = invoke(&tool, "one", json!({})).await;
        let result = invoke(&tool, "two", json!({})).await.unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!(calls.lock().unwrap().requests.len(), 2);
        client.0.close().await.unwrap();
    }
    let (tool, calls, client) = fixture(
        Outcome::Success,
        json!({"readOnlyHint":false}),
        json!({}),
        false,
    )
    .await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(
        tool.execute
            .execute(
                "cancelled",
                json!({}),
                Some(&cancel),
                None,
                kiana_tools::definition::missing_tool_context()
            )
            .await
            .is_err()
    );
    assert!(calls.lock().unwrap().requests.is_empty());
    let result = invoke(&tool, "approved", json!({})).await.unwrap();
    assert_eq!(
        result.details["remoteEffect"]["reason"],
        "no_readback_contract"
    );
    assert_eq!(calls.lock().unwrap().requests.len(), 1);
    client.0.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn reconnect_suggestions_follow_current_host_visibility_and_preserve_errors() {
    for visible in [true, false] {
        let (tool, calls, client) = fixture(
            Outcome::Error,
            json!({"readOnlyHint":true}),
            json!({"recovery":{"reconnectRequiredCode":"reconnect"}}),
            visible,
        )
        .await;
        let result = invoke(&tool, "read", json!({})).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert!(output_text(&result).contains("Visit the administrator."));
        assert_eq!(
            result.details["recovery"]["hostEntrypoint"].as_str(),
            visible.then_some("/mcp reconnect scripted")
        );
        assert_eq!(calls.lock().unwrap().requests.len(), 1);
        client.0.close().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn one_successful_write_allows_at_most_one_read_and_never_repairs_the_result() {
    use kiana_agent_core::AgentToolCallOutcome;
    let rule: effects::Readback = serde_json::from_value(json!({
        "tool":"ticket_get", "objectId":"id", "readObjectArgument":"id", "scope":{"project":"project"},
        "readVersion":"version", "writeVersion":"version","writeSuccessField":"saved",
        "expectedArgument":"owner", "observedField":"owner", "timeoutMs":50
    })).unwrap();
    let args = json!({"project":"P","owner":"new"});
    for (response, available, state, reason) in [
        (
            Some(json!({"id":7,"project":"P","version":2,"owner":"new"})),
            true,
            "observed",
            "matching_state",
        ),
        (
            Some(json!({"id":8,"project":"P","version":2,"owner":"new"})),
            true,
            "unverified",
            "object_or_scope_mismatch",
        ),
        (
            Some(json!({"id":7,"project":"P","version":1,"owner":"old"})),
            true,
            "unverified",
            "stale_or_incomparable_version",
        ),
        (
            Some(json!({"id":7,"project":"P","version":3,"owner":"other"})),
            true,
            "conflict",
            "different_state",
        ),
        (None, false, "unverified", "read_tool_unavailable"),
        (None, true, "unverified", "read_timeout"),
        (
            Some(Value::Null),
            true,
            "unverified",
            "read_failed_or_denied",
        ),
    ] {
        let (tool, calls, peer) = fixture(
            Outcome::Success,
            json!({"readOnlyHint":false}),
            json!({}),
            false,
        )
        .await;
        calls.lock().unwrap().observation = response;
        let mut output = invoke(&tool, "save", args.clone()).await.unwrap();
        assert!(calls.lock().unwrap().reads.is_empty());
        let resolve: effects::ResolveRead =
            Arc::new(move |name| available.then(|| name.to_owned()));
        let start = tokio::time::Instant::now();
        let reader = peer.clone();
        effects::observe_with(
            &rule,
            &resolve,
            "save",
            &args,
            &mut output,
            |tool, args, signal| {
                Box::pin(async move {
                    let options = McpRequestOptions {
                        signal: Some(signal),
                        ..Default::default()
                    };
                    let reply = reader
                        .call_tool(&tool, args.clone(), &options)
                        .await
                        .unwrap();
                    let result = convert_mcp_result("scripted", &tool, reply, Default::default())
                        .await
                        .unwrap();
                    AgentToolCallOutcome {
                        tool_call: serde_json::from_value(
                            json!({"type":"toolCall","id":"verify","name":tool,"arguments":args}),
                        )
                        .unwrap(),
                        is_error: result.is_error == Some(true),
                        result,
                        duration_ms: None,
                    }
                })
            },
            None,
        )
        .await;
        let receipt = &output.details["remoteEffect"];
        assert_eq!(receipt["status"], state);
        assert_eq!(receipt["reason"], reason);
        assert_eq!(receipt["writeCallId"], "save");
        assert!(output_text(&output).contains(reason));
        assert_eq!(
            start.elapsed(),
            Duration::from_millis(if reason == "read_timeout" { 50 } else { 0 })
        );
        {
            let seen = calls.lock().unwrap();
            assert_eq!(seen.committed.len(), 1);
            assert_eq!(seen.requests.len(), 1);
            assert_eq!(seen.reads.len(), usize::from(available));
            if available {
                assert_eq!(seen.reads[0], json!({"project":"P","id":7}));
            }
        }
        peer.0.close().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn test_runner_progress_uses_the_real_mcp_callback_and_keeps_final_failure() {
    let (tool, _, client) = fixture(
        Outcome::Reports,
        json!({"readOnlyHint":true}),
        json!({}),
        false,
    )
    .await;
    let updates = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&updates);
    let result = tool
        .execute
        .execute(
            "fixture-tests",
            json!({}),
            None,
            Some(Arc::new(move |update| {
                sink.lock()
                    .unwrap()
                    .push(update.details["workProgress"].clone())
            })),
            kiana_tools::definition::missing_tool_context(),
        )
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        *updates.lock().unwrap(),
        vec![
            json!({"source":"mcp","phase":"starting","current":0,"total":10}),
            json!({"source":"mcp","phase":"running","current":4,"total":10}),
            json!({"source":"mcp","phase":"finalizing","current":10,"total":10}),
        ]
    );
    client.0.close().await.unwrap();
}
