use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_agent_core::agent_loop::{AgentEventSink, run_agent_loop};
use kiana_agent_core::types::{BeforeToolCallResult, BoxFuture, JsonValue};
use kiana_agent_core::{
    AgentContext, AgentEvent, AgentLoopConfig, AgentMessage, AgentTool, AgentToolError,
    AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, ConcurrencySafety, StreamFn,
    ToolExecutionMode,
};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, DoneReason, Message,
    StopReason, TextContent, TextKind, ToolCall, ToolResultMessage, UserContent, UserContentBlock,
    UserMessage,
};
use serde_json::json;
use tokio::sync::{Barrier, watch};
use tokio_util::sync::CancellationToken;

type ToolFuture = BoxFuture<'static, Result<AgentToolResult<JsonValue>, AgentToolError>>;

struct TestExecutor<F>(F);

impl<F: Fn(String, JsonValue) -> ToolFuture + Send + Sync> AgentToolExecute for TestExecutor<F> {
    fn execute<'a>(
        &'a self,
        id: &'a str,
        params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        (self.0)(id.to_owned(), params)
    }
}

fn test_tool(
    name: &str,
    execute: impl Fn(String, JsonValue) -> ToolFuture + Send + Sync + 'static,
) -> AgentTool {
    AgentTool {
        name: name.to_owned(),
        label: name.to_owned(),
        description: "Workspace fixture".to_owned(),
        parameters: json!({"type": "object", "properties": {"write": {"type": "boolean"}}, "required": ["write"]}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(TestExecutor(execute)),
    }
}

fn successful_tool() -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: Vec::new(),
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn text_result(text: &str) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_owned(),
            text_signature: None,
        })],
        ..successful_tool()
    }
}

fn call(id: &str, name: &str) -> (String, String, JsonValue) {
    (id.to_owned(), name.to_owned(), json!({"write": false}))
}

async fn run_tool_calls(
    tools: Vec<AgentTool>,
    calls: Vec<(String, String, JsonValue)>,
    config: AgentLoopConfig,
    signal: Option<CancellationToken>,
) -> (Vec<ToolResultMessage>, Vec<AgentEvent>, usize) {
    let content = calls
        .into_iter()
        .map(|(id, name, args)| {
            let arguments = args
                .as_object()
                .map(|object| {
                    object
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            AssistantContentBlock::ToolCall(ToolCall {
                id,
                name,
                arguments,
                ..Default::default()
            })
        })
        .collect::<Vec<_>>();
    let requests = Arc::new(AtomicUsize::new(0));
    let requests_for_fn = Arc::clone(&requests);
    let stream_fn: StreamFn = Arc::new(move |_model, _context, _options| {
        let (reason, message) = if requests_for_fn.fetch_add(1, Ordering::SeqCst) == 0 {
            (
                DoneReason::ToolUse,
                AssistantMessage {
                    content: content.clone(),
                    stop_reason: StopReason::ToolUse,
                    ..Default::default()
                },
            )
        } else {
            (
                DoneReason::Stop,
                AssistantMessage {
                    stop_reason: StopReason::Stop,
                    ..Default::default()
                },
            )
        };
        Box::pin(async move {
            let stream = AssistantMessageEventStream::new();
            let _ = stream.push(AssistantMessageEvent::Done {
                reason,
                message: Box::new(message),
            });
            Ok(stream)
        })
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_for_sink = Arc::clone(&events);
    let sink: AgentEventSink = Arc::new(move |event| {
        events_for_sink.lock().unwrap().push(event);
        Box::pin(async {})
    });
    let user = AgentMessage::Standard(Message::User(UserMessage {
        content: UserContent::Text("run tools".to_owned()),
        role: Default::default(),
        timestamp: 0,
    }));
    let messages = tokio::time::timeout(
        Duration::from_secs(2),
        run_agent_loop(
            vec![user],
            AgentContext {
                tools: Some(tools),
                messages: Vec::new(),
            },
            config,
            sink,
            signal,
            Some(stream_fn),
        ),
    )
    .await
    .expect("scheduler did not settle")
    .expect("run succeeded");
    let results = messages
        .into_iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .collect();
    let events = std::mem::take(&mut *events.lock().unwrap());
    (results, events, requests.load(Ordering::SeqCst))
}

async fn run_tools(
    tool: AgentTool,
    ids: &[&str],
    config: AgentLoopConfig,
    signal: Option<CancellationToken>,
) -> (Vec<ToolResultMessage>, Vec<AgentEvent>, usize) {
    let name = tool.name.clone();
    let calls = ids.iter().map(|id| call(*id, &name)).collect();
    run_tool_calls(vec![tool], calls, config, signal).await
}

#[tokio::test]
async fn reclassifies_final_arguments_and_fences_writes_between_bounded_read_groups() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let entries = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Barrier::new(2));
    let tool = test_tool("read", {
        let peak = Arc::clone(&peak);
        let entries = Arc::clone(&entries);
        move |id, params| {
            let (active, peak, entries, gate) =
                (active.clone(), peak.clone(), entries.clone(), gate.clone());
            Box::pin(async move {
                let simultaneous = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(simultaneous, Ordering::SeqCst);
                entries.lock().unwrap().push(id.clone());
                let write = params["write"] == json!(true);
                assert_eq!(write, id == "rewrite");
                if write {
                    assert_eq!(simultaneous, 1);
                } else if id != "read-c" {
                    gate.wait().await;
                }
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(successful_tool())
            })
        }
    })
    .with_concurrency_safety(|args| {
        if args["write"] == json!(false) {
            ConcurrencySafety::Shared
        } else {
            ConcurrencySafety::Exclusive
        }
    });
    let config = AgentLoopConfig {
        max_tool_concurrency: 2,
        before_tool_call: Some(Arc::new(|context, _signal| {
            Box::pin(async move {
                if context.tool_call.id == "rewrite" {
                    context.args.update(|args| args["write"] = json!(true));
                }
                None
            })
        })),
        ..Default::default()
    };
    let ids = ["read-a", "read-b", "read-c", "rewrite", "read-d", "read-e"];
    let (results, _, _) = run_tools(tool, &ids, config, None).await;
    assert!(results.iter().all(|result| !result.is_error));
    assert_eq!(
        results
            .iter()
            .map(|result| result.tool_call_id.as_str())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(peak.load(Ordering::SeqCst), 2);
    assert_eq!(&entries.lock().unwrap()[2..4], ["read-c", "rewrite"]);
}

#[tokio::test]
async fn an_unannotated_tool_stays_exclusive_even_with_a_builtin_read_name() {
    let active = Arc::new(AtomicUsize::new(0));
    let tool = test_tool("read", move |_id, _params| {
        let active = Arc::clone(&active);
        Box::pin(async move {
            assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
            tokio::task::yield_now().await;
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(successful_tool())
        })
    });
    let config = AgentLoopConfig {
        tool_execution: Some(ToolExecutionMode::Parallel),
        ..Default::default()
    };
    let (results, _, _) = run_tools(tool, &["one", "two"], config, None).await;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| !result.is_error));
}

#[tokio::test]
async fn a_panicking_tool_does_not_drop_shared_siblings_or_the_next_group() {
    let tool = test_tool("workspace", |id, _params| {
        Box::pin(async move {
            tokio::task::yield_now().await;
            assert_ne!(id, "panic", "executor panic fixture");
            Ok(successful_tool())
        })
    })
    .with_concurrency_safety(|_args| ConcurrencySafety::Shared);
    let config = AgentLoopConfig {
        max_tool_concurrency: 2,
        ..Default::default()
    };
    let ids = ["panic", "sibling", "next"];
    let (results, events, _) = run_tools(tool, &ids, config, None).await;
    assert_eq!(
        results
            .iter()
            .map(|result| (result.tool_call_id.as_str(), result.is_error))
            .collect::<Vec<_>>(),
        [("panic", true), ("sibling", false), ("next", false)]
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::ToolExecutionEnd { .. }))
            .count(),
        3
    );
}

#[tokio::test]
async fn cancelled_tool_keeps_the_error_from_cooperative_cleanup() {
    let signal = CancellationToken::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let tool = test_tool("cleanup", {
        let started = Arc::clone(&started);
        let signal = signal.clone();
        move |_, _| {
            let started = Arc::clone(&started);
            let signal = signal.clone();
            Box::pin(async move {
                started.notify_one();
                signal.cancelled().await;
                tokio::task::yield_now().await;
                Err(AgentToolError {
                    message: "saved cleanup output".to_owned(),
                    name: None,
                    stack: None,
                })
            })
        }
    });
    let retained = Arc::new(());
    let hook_resource = retained.clone();
    let config = AgentLoopConfig {
        before_tool_call: Some(Arc::new(move |_, _| {
            let lease = kiana_agent_core::agent_loop::ToolHookLease::current().unwrap();
            assert!(lease.retain(hook_resource.clone()));
            Box::pin(async { None })
        })),
        ..Default::default()
    };
    let (results, _, _) = tokio::join!(
        run_tools(tool, &["call"], config, Some(signal.clone())),
        async {
            started.notified().await;
            signal.cancel();
        },
    )
    .0;
    assert_eq!(
        Arc::strong_count(&retained),
        1,
        "cancelled call leaked its lease"
    );
    assert!(results[0].is_error);
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[0]),
        "saved cleanup output"
    );
}

#[tokio::test]
async fn nested_tool_reusing_model_call_id_has_no_model_provenance() {
    use kiana_agent_core::agent_loop::{RunToolCallOptions, ToolExecutionScope, run_tool_call};

    let outer = test_tool("outer", |id, _| {
        Box::pin(async move {
            let scope = ToolExecutionScope::current().expect("model scope");
            assert_eq!(scope.tool_call_id(), id);
            assert!(scope.model_assistant().is_some());
            let inner = test_tool("inner", |inner_id, _| {
                Box::pin(async move {
                    let scope = ToolExecutionScope::current().expect("nested scope");
                    assert_eq!(scope.tool_call_id(), inner_id);
                    assert!(scope.model_assistant().is_none());
                    Ok(successful_tool())
                })
            });
            let outcome = run_tool_call(
                ToolCall {
                    id,
                    name: "inner".into(),
                    arguments: serde_json::from_value(json!({"write": false})).unwrap(),
                    ..Default::default()
                },
                RunToolCallOptions {
                    tools: vec![inner],
                    assistant_message: AssistantMessage::default(),
                    context: AgentContext {
                        messages: vec![],
                        tools: None,
                    },
                    signal: None,
                    on_update: None,
                    before_tool_call: None,
                    after_tool_call: None,
                },
            )
            .await;
            assert!(!outcome.is_error);
            Ok(successful_tool())
        })
    });
    let (results, _, _) = run_tools(outer, &["reused"], AgentLoopConfig::default(), None).await;
    assert_eq!(results.len(), 1);
    assert!(!results[0].is_error);
}

#[tokio::test]
async fn tool_usage_counts_in_the_run_budget_once() {
    use kiana_agent_core::agent_loop::ToolExecutionScope;
    use kiana_agent_core::budget::{BudgetConfig, BudgetStopReason, budget_handle, with_budget};
    use kiana_ai::types::{Model, Usage};

    let budget = budget_handle(BudgetConfig::new().with_max_tokens(10), &Model::default());
    let tool = test_tool("accounting", |id, _| {
        Box::pin(async move {
            let usage = Usage {
                total_tokens: 6,
                ..Default::default()
            };
            if id == "prepaid" {
                let scope = ToolExecutionScope::current().expect("agent tool scope");
                assert_eq!(scope.additional_model_call_stop_reason(), None);
                scope.record_model_usage(&usage);
            }
            Ok(AgentToolResult {
                usage: Some(usage),
                ..successful_tool()
            })
        })
    });
    let (results, _, _) = run_tools(
        tool,
        &["prepaid", "reported"],
        AgentLoopConfig::default().with_budget(budget.clone()),
        None,
    )
    .await;
    assert_eq!(results.len(), 2);
    assert_eq!(with_budget(&budget, |budget| budget.tokens()), 12);
    assert_eq!(
        with_budget(&budget, |budget| budget.forced_final()),
        Some(BudgetStopReason::TokenCapped)
    );
}

#[tokio::test]
async fn three_shared_read_only_calls_run_at_the_same_time() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(3));
    let tool = test_tool("read", {
        let active = Arc::clone(&active);
        let peak = Arc::clone(&peak);
        let barrier = Arc::clone(&barrier);
        move |id, _params| {
            let (active, peak, barrier) = (active.clone(), peak.clone(), barrier.clone());
            Box::pin(async move {
                let simultaneous = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(simultaneous, Ordering::SeqCst);
                barrier.wait().await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(text_result(&id))
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Shared);
    let calls = ["read-a", "read-b", "read-c"]
        .into_iter()
        .map(|id| call(id, "read"))
        .collect();
    let config = AgentLoopConfig {
        max_tool_concurrency: 3,
        ..Default::default()
    };
    let (results, events, _) = run_tool_calls(vec![tool], calls, config, None).await;
    assert_eq!(peak.load(Ordering::SeqCst), 3);
    assert_eq!(
        results
            .iter()
            .map(|result| result.tool_call_id.as_str())
            .collect::<Vec<_>>(),
        ["read-a", "read-b", "read-c"]
    );
    assert!(results.iter().all(|result| !result.is_error));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::ToolExecutionEnd { .. }))
            .count(),
        3
    );
}

#[tokio::test]
async fn read_write_read_on_the_same_file_sees_the_new_content() {
    let file = Arc::new(Mutex::new("old".to_owned()));
    let active = Arc::new(AtomicUsize::new(0));
    let reads_active = Arc::new(AtomicUsize::new(0));
    let read_tool = test_tool("read", {
        let (file, active, reads_active) = (file.clone(), active.clone(), reads_active.clone());
        move |_, _| {
            let (file, active, reads_active) = (file.clone(), active.clone(), reads_active.clone());
            Box::pin(async move {
                let simultaneous = active.fetch_add(1, Ordering::SeqCst) + 1;
                assert_eq!(simultaneous, 1, "read overlapped another call");
                reads_active.fetch_add(1, Ordering::SeqCst);
                let content = file.lock().unwrap().clone();
                tokio::task::yield_now().await;
                reads_active.fetch_sub(1, Ordering::SeqCst);
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(text_result(&content))
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Shared);
    let write_tool = test_tool("write", {
        let (file, active, reads_active) = (file.clone(), active.clone(), reads_active.clone());
        move |_, _| {
            let (file, active, reads_active) = (file.clone(), active.clone(), reads_active.clone());
            Box::pin(async move {
                let simultaneous = active.fetch_add(1, Ordering::SeqCst) + 1;
                assert_eq!(simultaneous, 1, "write overlapped another call");
                assert_eq!(reads_active.load(Ordering::SeqCst), 0);
                tokio::task::yield_now().await;
                *file.lock().unwrap() = "new".to_owned();
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(successful_tool())
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Exclusive);
    let calls = vec![
        call("read-before", "read"),
        call("write", "write"),
        call("read-after", "read"),
    ];
    let config = AgentLoopConfig {
        max_tool_concurrency: 4,
        ..Default::default()
    };
    let (results, _, _) = run_tool_calls(vec![read_tool, write_tool], calls, config, None).await;
    assert_eq!(
        results
            .iter()
            .map(|result| result.tool_call_id.as_str())
            .collect::<Vec<_>>(),
        ["read-before", "write", "read-after"]
    );
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[0]),
        "old"
    );
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[2]),
        "new"
    );
}

#[tokio::test]
async fn a_failing_shared_call_does_not_cancel_siblings() {
    let failed = Arc::new(tokio::sync::Notify::new());
    let tool = test_tool("workspace", {
        let failed = Arc::clone(&failed);
        move |id, _params| {
            let failed = Arc::clone(&failed);
            Box::pin(async move {
                if id == "fail" {
                    failed.notify_one();
                    return Err(AgentToolError {
                        message: "boom".to_owned(),
                        name: None,
                        stack: None,
                    });
                }
                if id == "slow" {
                    failed.notified().await;
                    tokio::task::yield_now().await;
                    return Ok(text_result("slow ok"));
                }
                Ok(text_result(&id))
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Shared);
    let calls = ["fail", "slow", "after"]
        .into_iter()
        .map(|id| call(id, "workspace"))
        .collect();
    let config = AgentLoopConfig {
        max_tool_concurrency: 3,
        ..Default::default()
    };
    let (results, events, _) = run_tool_calls(vec![tool], calls, config, None).await;
    assert_eq!(
        results
            .iter()
            .map(|result| result.tool_call_id.as_str())
            .collect::<Vec<_>>(),
        ["fail", "slow", "after"]
    );
    assert!(results[0].is_error);
    assert!(!results[1].is_error);
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[1]),
        "slow ok"
    );
    assert!(!results[2].is_error);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::ToolExecutionEnd { .. }))
            .count(),
        3
    );
}

#[tokio::test]
async fn cancellation_stops_running_and_waiting_shared_calls() {
    let signal = CancellationToken::new();
    let started = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let tool = test_tool("web_search", {
        let (signal, started, active) = (signal.clone(), started.clone(), active.clone());
        move |_, _| {
            let (signal, started, active) = (signal.clone(), started.clone(), active.clone());
            Box::pin(async move {
                started.fetch_add(1, Ordering::SeqCst);
                active.fetch_add(1, Ordering::SeqCst);
                signal.cancelled().await;
                active.fetch_sub(1, Ordering::SeqCst);
                Err(AgentToolError {
                    message: "stopped".to_owned(),
                    name: None,
                    stack: None,
                })
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Shared);
    let calls = (0..5)
        .map(|index| call(&format!("web-{index}"), "web_search"))
        .collect();
    let config = AgentLoopConfig {
        max_tool_concurrency: 8,
        ..Default::default()
    };
    let (results, events, _) = tokio::join!(
        run_tool_calls(vec![tool], calls, config, Some(signal.clone())),
        async {
            while active.load(Ordering::SeqCst) < 4 {
                tokio::task::yield_now().await;
            }
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
            signal.cancel();
        },
    )
    .0;
    assert_eq!(started.load(Ordering::SeqCst), 4);
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(|result| result.is_error));
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[4]),
        "Operation aborted"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::ToolExecutionEnd { .. }))
            .count(),
        5
    );
}

#[tokio::test]
async fn same_service_shared_calls_are_capped_at_four() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (release_tx, release_rx) = watch::channel(false);
    let tool = test_tool("web_search", {
        let (active, peak) = (active.clone(), peak.clone());
        move |_, _| {
            let (active, peak, mut release) = (active.clone(), peak.clone(), release_rx.clone());
            Box::pin(async move {
                let simultaneous = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(simultaneous, Ordering::SeqCst);
                loop {
                    if *release.borrow() {
                        break;
                    }
                    if release.changed().await.is_err() {
                        break;
                    }
                }
                tokio::task::yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(successful_tool())
            })
        }
    })
    .with_concurrency_safety(|_| ConcurrencySafety::Shared);
    let calls = (0..6)
        .map(|index| call(&format!("web-{index}"), "web_search"))
        .collect();
    let config = AgentLoopConfig {
        max_tool_concurrency: 8,
        ..Default::default()
    };
    let (results, _, _) = tokio::join!(run_tool_calls(vec![tool], calls, config, None), async {
        while active.load(Ordering::SeqCst) < 4 {
            tokio::task::yield_now().await;
        }
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert_eq!(peak.load(Ordering::SeqCst), 4);
        release_tx.send(true).unwrap();
    },)
    .0;
    assert_eq!(peak.load(Ordering::SeqCst), 4);
    assert_eq!(results.len(), 6);
    assert!(results.iter().all(|result| !result.is_error));
}

#[tokio::test]
async fn different_services_do_not_share_the_service_cap() {
    let barrier = Arc::new(Barrier::new(16));
    let make_tool = |name: &str| {
        let barrier = Arc::clone(&barrier);
        test_tool(name, move |_, _| {
            let barrier = Arc::clone(&barrier);
            Box::pin(async move {
                barrier.wait().await;
                Ok(successful_tool())
            })
        })
        .with_concurrency_safety(|_| ConcurrencySafety::Shared)
    };
    let tools = vec![
        make_tool("web_search"),
        make_tool("web_fetch"),
        make_tool("mcp__alpha__lookup"),
        make_tool("mcp__beta__lookup"),
    ];
    let mut calls = Vec::new();
    for (prefix, name) in [
        ("search", "web_search"),
        ("fetch", "web_fetch"),
        ("alpha", "mcp__alpha__lookup"),
        ("beta", "mcp__beta__lookup"),
    ] {
        for index in 0..4 {
            calls.push(call(&format!("{prefix}-{index}"), name));
        }
    }
    let config = AgentLoopConfig {
        max_tool_concurrency: 16,
        ..Default::default()
    };
    let (results, _, _) = run_tool_calls(tools, calls, config, None).await;
    assert_eq!(results.len(), 16);
    assert!(results.iter().all(|result| !result.is_error));
}

#[tokio::test]
async fn stop_turn_marker_stops_after_blocked_call_and_keeps_sibling_result() {
    let executed = Arc::new(Mutex::new(Vec::new()));
    let tool = test_tool("bash", {
        let executed = Arc::clone(&executed);
        move |id, _params| {
            let executed = Arc::clone(&executed);
            Box::pin(async move {
                executed.lock().unwrap().push(id);
                Ok(successful_tool())
            })
        }
    });
    let config = AgentLoopConfig {
        before_tool_call: Some(Arc::new(|context, _signal| {
            Box::pin(async move {
                if context.tool_call.id == "reject" {
                    return Some(BeforeToolCallResult {
                        block: Some(true),
                        reason: Some(
                            "\0kiana-stop-turn\0Permission denied by the user.".to_string(),
                        ),
                        terminate: Some(false),
                    });
                }
                None
            })
        })),
        ..Default::default()
    };
    let (results, _, requests) = run_tools(tool, &["reject", "later"], config, None).await;
    assert_eq!(requests, 1, "stop_turn 后不应再请求模型");
    assert_eq!(results.len(), 2, "同批每个调用都要有结果");
    assert!(results[0].is_error);
    assert_eq!(
        kiana_agent_core::loop_guard::tool_result_text(&results[0]),
        "Permission denied by the user."
    );
    assert!(!results[1].is_error);
    assert_eq!(*executed.lock().unwrap(), ["later"]);
}
