use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_agent_core::agent_loop::{AgentEventSink, run_agent_loop};
use kiana_agent_core::types::{BoxFuture, JsonValue};
use kiana_agent_core::{
    AgentContext, AgentEvent, AgentLoopConfig, AgentMessage, AgentTool, AgentToolError,
    AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, ConcurrencySafety, StreamFn,
    ToolExecutionMode,
};
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, DoneReason, Message,
    StopReason, ToolCall, ToolResultMessage, UserContent, UserMessage,
};
use serde_json::json;
use tokio::sync::Barrier;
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

async fn run_tools(
    tool: AgentTool,
    ids: &[&str],
    config: AgentLoopConfig,
    signal: Option<CancellationToken>,
) -> (Vec<ToolResultMessage>, Vec<AgentEvent>) {
    let content = ids
        .iter()
        .map(|id| {
            AssistantContentBlock::ToolCall(ToolCall {
                id: (*id).to_owned(),
                name: tool.name.clone(),
                arguments: [("write".to_owned(), json!(false))].into_iter().collect(),
                ..Default::default()
            })
        })
        .collect::<Vec<_>>();
    let requests = AtomicUsize::new(0);
    let stream_fn: StreamFn = Arc::new(move |_model, _context, _options| {
        let (reason, message) = if requests.fetch_add(1, Ordering::SeqCst) == 0 {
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
                tools: Some(vec![tool]),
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
    (results, events)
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
    let (results, _) = run_tools(tool, &ids, config, None).await;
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
    let (results, _) = run_tools(tool, &["one", "two"], config, None).await;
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
    let (results, events) = run_tools(tool, &ids, config, None).await;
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
    let (results, _) = tokio::join!(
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
    let (results, _) = run_tools(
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
