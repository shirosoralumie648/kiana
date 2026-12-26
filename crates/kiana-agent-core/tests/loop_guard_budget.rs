//! agent loop 的 loop guard / budget / context report 集成测试。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use kiana_agent_core::agent_loop::{AgentEventSink, AgentLoopError, run_agent_loop};
use kiana_agent_core::budget::{
    BudgetConfig, BudgetController, BudgetStatus, BudgetStopReason, model_cost_known,
};
use kiana_agent_core::context_report::{
    CondensationPhase, ContextReportOptions, build_context_report, observe_condensation,
    observe_condensation_with_signal,
};
use kiana_agent_core::loop_guard::{
    DetectorThreshold, LoopDetectorKind, LoopGuard, LoopGuardConfig, LoopGuardOutcome,
};
use kiana_agent_core::types::{
    AgentContext, AgentEvent, AgentLoopConfig, AgentLoopTurnUpdate, AgentMessage, AgentTool,
    AgentToolResult, StreamFn,
};
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, AssistantRole, Context,
    DoneReason, Message, Model, SimpleStreamOptions, StopReason, TextContent, TextKind, ToolCall,
    ToolCallKind, ToolChoice, TranscriptContext, Usage, UserContentBlock, UserMessage, UserRole,
};
use kiana_ai::utils::transcript::{get_current_tools, normalize_context};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// 测试夹具
// ---------------------------------------------------------------------------

fn model() -> Model {
    Model {
        id: "test-model".to_string(),
        name: "Test".to_string(),
        api: "test".to_string(),
        provider: "test".to_string(),
        context_window: Some(100_000),
        max_tokens: Some(8_000),
        ..Model::default()
    }
}

fn usage(total: u64) -> Usage {
    Usage {
        input: total,
        total_tokens: total,
        ..Usage::default()
    }
}

fn text_block(text: &str) -> AssistantContentBlock {
    AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: text.to_string(),
        text_signature: None,
    })
}

fn tool_call(name: &str, arguments: Value) -> AssistantContentBlock {
    let arguments: IndexMap<String, Value> = match arguments {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("expected object, got {other}"),
    };
    AssistantContentBlock::ToolCall(ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: format!("call-{name}"),
        name: name.to_string(),
        arguments,
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    })
}

fn assistant(blocks: Vec<AssistantContentBlock>, stop: StopReason, total: u64) -> AssistantMessage {
    AssistantMessage {
        role: AssistantRole::Assistant,
        content: blocks,
        api: "test".to_string(),
        provider: "test".to_string(),
        model: "test-model".to_string(),
        usage: usage(total),
        stop_reason: stop,
        timestamp: 1,
        ..Default::default()
    }
}

fn done_reason(reason: StopReason) -> DoneReason {
    match reason {
        StopReason::Length => DoneReason::Length,
        StopReason::ToolUse => DoneReason::ToolUse,
        StopReason::Deferred => DoneReason::Deferred,
        _ => DoneReason::Stop,
    }
}

fn stream_for(message: AssistantMessage) -> kiana_ai::event_stream::AssistantMessageEventStream {
    let stream = create_assistant_message_event_stream();
    let reason = done_reason(message.stop_reason);
    let _ = stream.push(AssistantMessageEvent::Done {
        reason,
        message: Box::new(message.clone()),
    });
    stream.end(message);
    stream
}

type Script = Arc<Mutex<VecDeque<AssistantMessage>>>;
type Requests = Arc<Mutex<Vec<TranscriptContext>>>;

fn scripted_stream(script: Script, requests: Requests) -> StreamFn {
    Arc::new(move |_model, context, _options| {
        requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(context.clone());
        let message = script
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
            .unwrap_or_else(|| assistant(vec![text_block("done")], StopReason::Stop, 1));
        Box::pin(async move { Ok(stream_for(message)) })
    })
}

fn simple_tool(
    name: &str,
    schema: Value,
    execute: Arc<dyn Fn(Value) -> AgentToolResult<Value> + Send + Sync>,
) -> AgentTool {
    struct Exec {
        f: Arc<dyn Fn(Value) -> AgentToolResult<Value> + Send + Sync>,
    }
    impl kiana_agent_core::types::AgentToolExecute for Exec {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            params: Value,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        ) -> kiana_agent_core::types::BoxFuture<
            'a,
            Result<AgentToolResult<Value>, kiana_agent_core::types::AgentToolError>,
        > {
            let result = (self.f)(params);
            Box::pin(async move { Ok(result) })
        }
    }
    AgentTool {
        name: name.to_string(),
        label: name.to_string(),
        description: format!("{name} tool"),
        parameters: schema,
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(Exec { f: execute }),
    }
}

fn result_text(text: &str) -> AgentToolResult<Value> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        details: Value::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn bash_tool(counter: Arc<AtomicUsize>, outputs: Arc<Mutex<Vec<String>>>) -> AgentTool {
    simple_tool(
        "bash",
        json!({
            "type": "object",
            "properties": {"command": {"type": "string"}},
            "required": ["command"]
        }),
        Arc::new(move |_params| {
            let index = counter.fetch_add(1, Ordering::SeqCst);
            let output = outputs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("output {index}"));
            result_text(&output)
        }),
    )
}

fn read_tool() -> AgentTool {
    simple_tool(
        "read",
        json!({
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"]
        }),
        Arc::new(|params| {
            let path = params.get("path").and_then(Value::as_str).unwrap_or("file");
            result_text(path)
        }),
    )
}

fn user_message(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: kiana_ai::types::UserContent::Text(text.to_string()),
        timestamp: 1,
    }))
}

fn identity_convert() -> Arc<dyn Fn(Vec<AgentMessage>) -> Vec<Message> + Send + Sync> {
    Arc::new(|messages| {
        messages
            .into_iter()
            .filter_map(|message| match message {
                AgentMessage::Standard(message) => Some(message),
                AgentMessage::Custom(_) => None,
            })
            .collect()
    })
}

fn base_config() -> AgentLoopConfig {
    AgentLoopConfig {
        model: model(),
        convert_to_llm: identity_convert(),
        ..Default::default()
    }
}

async fn run(
    context: AgentContext,
    config: AgentLoopConfig,
    stream_fn: StreamFn,
) -> (Result<Vec<AgentMessage>, AgentLoopError>, Vec<AgentEvent>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink_events = events.clone();
    let emit: AgentEventSink = Arc::new(move |event| {
        sink_events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(event);
        Box::pin(async {})
    });
    let result = run_agent_loop(
        vec![user_message("go")],
        context,
        config,
        emit,
        None,
        Some(stream_fn),
    )
    .await;
    let events = events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    (result, events)
}

fn last_message_text(context: &TranscriptContext) -> String {
    context
        .as_context()
        .messages
        .last()
        .map(|message| match message {
            Message::System(system) => kiana_ai::utils::text::get_system_message_text(system),
            Message::User(user) => {
                kiana_ai::utils::text::content_text_user_content(&user.content, "\n")
            }
            Message::Assistant(assistant) => {
                kiana_ai::utils::text::content_text_assistant(&assistant.content, "\n")
            }
            Message::ToolResult(result) => {
                kiana_ai::utils::text::content_text_user(&result.content, "\n")
            }
        })
        .unwrap_or_default()
}

fn tool_result_messages(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::MessageEnd {
                    message: AgentMessage::Standard(Message::ToolResult(_)),
                }
            )
        })
        .count()
}

// ---------------------------------------------------------------------------
// loop guard 集成
// ---------------------------------------------------------------------------

#[tokio::test]
async fn consecutive_bash_calls_warn_at_three_and_stop_at_five() {
    let calls = Arc::new(AtomicUsize::new(0));
    let tool = bash_tool(calls.clone(), Arc::new(Mutex::new(Vec::new())));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![tool]),
    };
    let guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig::default())));
    let config = base_config().with_loop_guard(guard.clone());

    let script: Script = Arc::new(Mutex::new(
        (0..10)
            .map(|_| {
                assistant(
                    vec![tool_call("bash", json!({"command": "echo hi"}))],
                    StopReason::ToolUse,
                    1,
                )
            })
            .collect(),
    ));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests.clone());

    let (result, events) = run(context, config, stream_fn).await;
    let messages = result.expect("loop guard closes the run");
    let detection = guard
        .lock()
        .unwrap()
        .snapshot()
        .stopped
        .expect("loop detected");
    assert_eq!(detection.kind, LoopDetectorKind::ConsecutiveToolCalls);
    assert_eq!(detection.count, 6);
    assert_terminal_turn(&events, StopReason::Error, 1, 1);

    // 6 次 assistant 请求；第 5 次先发最后提醒并执行，第 6 次在工具执行前硬停。
    let requests = requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(requests.len(), 6);
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    assert_eq!(tool_result_messages(&events), 6);
    let last_result = events
        .iter()
        .rev()
        .find_map(|event| match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::ToolResult(result)),
            } => Some(result),
            _ => None,
        })
        .expect("synthetic tool result");
    assert_eq!(last_result.tool_call_id, "call-bash");
    assert!(last_result.is_error);
    let stop_text = kiana_ai::utils::text::content_text_user(&last_result.content, "\n");
    assert!(stop_text.contains("The conversation history is preserved"));
    assert!(stop_text.contains("asking for a different tool or approach"));
    // 第 3 次调用产生的 reminder 出现在第 4 次请求末尾。
    assert!(last_message_text(&requests[3]).contains("loop-guard"));
}

#[tokio::test]
async fn text_loop_reports_how_to_resume_without_a_tool_result() {
    let guard = Arc::new(Mutex::new(LoopGuard::new(
        LoopGuardConfig::default().with_threshold(
            LoopDetectorKind::ContentChanting,
            DetectorThreshold::new(2, 2),
        ),
    )));
    let chunk = format!("目{}", "界".repeat(63));
    let text = chunk.repeat(2);
    let content = vec![text_block(&text)];
    let script = Arc::new(Mutex::new(VecDeque::from([assistant(
        content.clone(),
        StopReason::Stop,
        1,
    )])));
    let (result, events) = run(
        AgentContext {
            messages: Vec::new(),
            tools: None,
        },
        base_config().with_loop_guard(guard),
        scripted_stream(script, Arc::default()),
    )
    .await;
    assert_terminal_turn(&events, StopReason::Error, 1, 0);
    let messages = result.expect("loop guard closes the run");
    let last = assert_loop_stop_guidance(&messages, "continue from the last useful point");
    assert_eq!(last.content, content);
}

#[tokio::test]
async fn repeated_tool_failures_report_how_to_resume_with_the_results_preserved() {
    let guard = Arc::new(Mutex::new(LoopGuard::new(
        LoopGuardConfig::default().with_threshold(
            LoopDetectorKind::ExecutionFailureRepeat,
            DetectorThreshold::new(2, 2),
        ),
    )));
    let tool = simple_tool(
        "bash",
        json!({"type": "object"}),
        Arc::new(|_| AgentToolResult {
            is_error: Some(true),
            ..result_text("command failed")
        }),
    );
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![tool]),
    };
    let reply = assistant(
        vec![tool_call("bash", json!({"command": "check"}))],
        StopReason::ToolUse,
        1,
    );
    let script = Arc::new(Mutex::new(VecDeque::from([
        reply.clone(),
        reply.clone(),
        reply,
    ])));
    let (result, events) = run(
        context,
        base_config().with_loop_guard(guard),
        scripted_stream(script, Arc::default()),
    )
    .await;
    assert_terminal_turn(&events, StopReason::Error, 1, 1);
    let messages = result.expect("loop guard closes the run");
    assert_loop_stop_guidance(&messages, "Resolve the reported error");
}

fn assert_loop_stop_guidance<'a>(
    messages: &'a [AgentMessage],
    guidance: &str,
) -> &'a AssistantMessage {
    let last = messages
        .iter()
        .rev()
        .find_map(AgentMessage::as_assistant)
        .expect("terminal assistant");
    assert_eq!(last.raw_stop_reason.as_deref(), Some("loopDetected"));
    let error = last.error_message.as_deref().expect("loop stop guidance");
    assert!(
        error.contains("The conversation history is preserved"),
        "{error}"
    );
    assert!(error.contains(guidance), "{error}");
    last
}

#[tokio::test]
async fn twenty_distinct_actions_do_not_warn() {
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![read_tool()]),
    };
    let guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig::default())));
    let config = base_config().with_loop_guard(guard.clone());
    let script: Script = Arc::new(Mutex::new(
        (0..20)
            .map(|index| {
                assistant(
                    vec![tool_call(
                        "read",
                        json!({"path": format!("src/file-{index}.rs")}),
                    )],
                    StopReason::ToolUse,
                    1,
                )
            })
            .collect(),
    ));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests);
    let (result, _) = run(context, config, stream_fn).await;
    assert!(result.is_ok());
    let guard = guard
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(guard.snapshot().pending_reminder.is_none());
    assert!(guard.snapshot().stopped.is_none());
}

#[tokio::test]
async fn stateful_poll_with_changing_output_does_not_warn() {
    let calls = Arc::new(AtomicUsize::new(0));
    let outputs = Arc::new(Mutex::new(vec![
        "state 1".to_string(),
        "state 2".to_string(),
    ]));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(calls.clone(), outputs)]),
    };
    let guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig::default())));
    let config = base_config().with_loop_guard(guard.clone());
    let script: Script = Arc::new(Mutex::new(
        (0..2)
            .map(|_| {
                assistant(
                    vec![tool_call("bash", json!({"command": "poll status"}))],
                    StopReason::ToolUse,
                    1,
                )
            })
            .chain(std::iter::once(assistant(
                vec![text_block("done")],
                StopReason::Stop,
                1,
            )))
            .collect(),
    ));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests);
    let (result, _) = run(context, config, stream_fn).await;
    assert!(result.is_ok());
    let guard = guard
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(guard.snapshot().pending_reminder.is_none());
    assert!(guard.snapshot().stopped.is_none());
}

// ---------------------------------------------------------------------------
// budget 集成
// ---------------------------------------------------------------------------

fn budget_handle(config: BudgetConfig) -> kiana_agent_core::budget::BudgetHandle {
    Arc::new(Mutex::new(BudgetController::new(config, &model())))
}

#[tokio::test]
async fn max_turns_three_produces_exactly_three_assistant_turns_then_turn_capped() {
    let calls = Arc::new(AtomicUsize::new(0));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(
            calls.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )]),
    };
    let budget = budget_handle(BudgetConfig::new().with_max_turns(3));
    let config = base_config().with_budget(budget.clone());
    let script: Script = Arc::new(Mutex::new(
        (0..10)
            .map(|_| {
                assistant(
                    vec![tool_call("bash", json!({"command": "echo hi"}))],
                    StopReason::ToolUse,
                    1,
                )
            })
            .collect(),
    ));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests.clone());
    let (result, events) = run(context, config, stream_fn).await;
    assert!(result.is_ok());
    assert_eq!(requests.lock().unwrap().len(), 3);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let assistant_messages = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::MessageEnd {
                    message: AgentMessage::Standard(Message::Assistant(_))
                }
            )
        })
        .count();
    assert_eq!(assistant_messages, 3);
    // turn cap 在第 3 个 assistant turn 之后、下一请求之前停止；此时没有新的
    // assistant 消息可写 stop_reason，精确 cap 由控制器快照给出。
    let budget = budget.lock().unwrap();
    assert_eq!(budget.turns(), 3);
    assert_eq!(budget.stop_reason(), Some(BudgetStopReason::TurnCapped));
    assert_eq!(
        budget.snapshot().status,
        BudgetStatus::Capped {
            reason: BudgetStopReason::TurnCapped
        }
    );
}

#[tokio::test]
async fn budget_stop_before_first_request_closes_the_open_turn() {
    let budget = budget_handle(BudgetConfig::new().with_max_wall_clock(std::time::Duration::ZERO));
    let config = base_config().with_budget(budget.clone());
    let requests = Requests::default();
    let stream_fn = scripted_stream(Script::default(), requests.clone());
    let (result, events) = run(AgentContext::default(), config, stream_fn).await;

    assert_eq!(result.unwrap(), vec![user_message("go")]);
    assert!(requests.lock().unwrap().is_empty());
    let lifecycle: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::AgentStart
                    | AgentEvent::TurnStart
                    | AgentEvent::TurnEnd { .. }
                    | AgentEvent::AgentEnd { .. }
            )
        })
        .collect();
    assert!(matches!(
        lifecycle.as_slice(),
        [AgentEvent::AgentStart, AgentEvent::TurnStart, AgentEvent::TurnEnd { message, tool_results }, AgentEvent::AgentEnd { .. }]
            if tool_results.is_empty() && message.as_assistant().is_some_and(|m| m.stop_reason == StopReason::TimeCapped)
    ));
    let budget = budget.lock().unwrap();
    assert_eq!(budget.turns(), 0);
    assert_eq!(budget.stop_reason(), Some(BudgetStopReason::TimeCapped));
}

#[tokio::test]
async fn budget_prices_assistant_tokens_without_provider_cost() {
    let mut config = base_config();
    config.model.cost.input = 2.0;
    let budget = Arc::new(Mutex::new(BudgetController::new(
        BudgetConfig::new().with_max_cost_usd(0.000001),
        &config.model,
    )));
    config.budget = Some(Arc::clone(&budget));
    let mut first = assistant(Vec::new(), StopReason::Stop, 10);
    first.usage.total_tokens = 0;
    let script = Arc::new(Mutex::new(VecDeque::from([first])));
    let (result, _) = run(
        AgentContext::default(),
        config,
        scripted_stream(script, Requests::default()),
    )
    .await;
    assert!(result.is_ok());
    let budget = budget.lock().unwrap();
    assert_eq!(budget.tokens(), 10);
    assert!((budget.cost_usd() - 0.00002).abs() < f64::EPSILON);
}

#[test]
fn agent_model_changes_refresh_the_attached_budget_price() {
    use kiana_agent_core::agent::{Agent, AgentOptions};

    let budget = budget_handle(BudgetConfig::new().with_max_cost_usd(1.0));
    let agent = Agent::new(AgentOptions {
        budget: Some(Arc::clone(&budget)),
        stream_fn: Some(scripted_stream(Script::default(), Requests::default())),
        ..Default::default()
    })
    .unwrap();
    assert!(budget.lock().unwrap().cost_unknown());

    let mut priced = model();
    priced.cost.output = 1.0;
    agent.set_model(priced);
    assert!(!budget.lock().unwrap().cost_unknown());

    agent.set_model(model());
    assert!(budget.lock().unwrap().cost_unknown());
}

#[tokio::test]
async fn token_budget_disables_final_tool_calls_without_changing_the_prefix() {
    let calls = Arc::new(AtomicUsize::new(0));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(
            calls.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )]),
    };
    let budget = budget_handle(BudgetConfig::new().with_max_tokens(100));
    let guard = Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig {
        soft_tool_calls_per_turn: 2,
        hard_tool_call_multiplier: 1,
        ..Default::default()
    })));
    let mut config = base_config()
        .with_budget(budget.clone())
        .with_loop_guard(guard.clone());
    let attested = Arc::new(Mutex::new(None));
    let signing = attested.clone();
    config.transform_context = Some(Arc::new(move |messages, _signal| {
        *signing.lock().unwrap() = Some(identity_convert()(messages.clone()));
        Box::pin(async move { messages })
    }));
    let script: Script = Arc::new(Mutex::new(VecDeque::from(vec![
        assistant(
            vec![tool_call("bash", json!({"command": "step 1"}))],
            StopReason::ToolUse,
            60,
        ),
        assistant(
            vec![tool_call("bash", json!({"command": "step 2"}))],
            StopReason::ToolUse,
            60,
        ),
        assistant(
            vec![
                tool_call("bash", json!({"command": "must not run"})),
                tool_call("read", json!({"path": "must not read"})),
            ],
            StopReason::ToolUse,
            5,
        ),
    ])));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests.clone());
    let choices = Arc::new(Mutex::new(Vec::new()));
    let recorded = choices.clone();
    let stream_fn: StreamFn = Arc::new(move |model, context, options| {
        let prepared = attested
            .lock()
            .unwrap()
            .take()
            .expect("transform attested the request");
        assert_eq!(prepared, context.as_context().messages);
        recorded
            .lock()
            .unwrap()
            .push(options.as_ref().and_then(|options| options.tool_choice));
        stream_fn(model, context, options)
    });
    let (result, events) = run(context, config, stream_fn).await;
    let result = result.unwrap();
    let reminders: Vec<_> = result
        .iter()
        .filter(|message| is_reminder(message))
        .collect();
    assert_eq!(reminders.len(), 2);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for pair in requests.windows(2) {
        let previous = &pair[0].as_context().messages;
        let next = &pair[1].as_context().messages;
        assert_eq!(&next[..previous.len()], previous.as_slice());
    }
    assert_eq!(
        *choices.lock().unwrap(),
        [None, None, Some(ToolChoice::None)]
    );
    // 50% 提醒在第 2 次请求末尾注入；100% 的 final 指令在第 3 次请求末尾。
    assert!(last_message_text(&requests[1]).contains("budget-warning"));
    assert!(last_message_text(&requests[2]).contains("budget-exhausted"));
    let first = &requests[0].as_context().messages;
    for request in requests.iter().skip(1) {
        let history = &request.as_context().messages;
        assert!(matches!(&history[0], Message::System(_)));
        assert_eq!(
            serde_json::to_vec(&history[0]).unwrap(),
            serde_json::to_vec(&first[0]).unwrap()
        );
        assert_eq!(get_current_tools(history), get_current_tools(first));
        assert!(matches!(history.last(), Some(Message::User(_))));
        assert!(last_message_text(request).starts_with("<system-reminder>"));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(guard.lock().unwrap().stopped().is_none());
    let [
        ..,
        AgentEvent::TurnEnd { tool_results, .. },
        AgentEvent::AgentEnd { .. },
    ] = events.as_slice()
    else {
        panic!("budget should close the turn and run");
    };
    assert_eq!(tool_results.len(), 2);
    for result in tool_results {
        assert!(result.is_error);
        assert!(events.windows(2).any(|pair| matches!(
            pair,
            [
                AgentEvent::MessageStart { message: AgentMessage::Standard(Message::ToolResult(start)) },
                AgentEvent::MessageEnd { message: AgentMessage::Standard(Message::ToolResult(end)) }
            ] if start == result && end == result
        )));
    }
    // final turn 的 assistant 消息以精确的 cap 变体收尾；rawStopReason 保留同一原因的
    // camelCase 文本，供只读字符串的消费方使用。
    let last_assistant = events
        .iter()
        .rev()
        .find_map(|event| match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::Assistant(assistant)),
            } => Some(assistant.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(last_assistant.stop_reason, StopReason::TokenCapped);
    assert_eq!(
        last_assistant.raw_stop_reason.as_deref(),
        Some("tokenCapped")
    );
    assert_eq!(
        budget.lock().unwrap().stop_reason(),
        Some(BudgetStopReason::TokenCapped)
    );
}

#[test]
fn budget_never_overrides_completed_or_failed() {
    let mut controller = BudgetController::new(BudgetConfig::new().with_max_tokens(1), &model());
    let decision = controller.begin_turn();
    // 首次 begin_turn 尚未超限；手工塞入用量后进入 final turn。
    assert!(decision.force_final.is_none());
    controller.record_usage(&usage(10));
    let decision = controller.begin_turn();
    assert_eq!(decision.force_final, Some(BudgetStopReason::TokenCapped));
    // failed / aborted 不被预算覆盖。
    assert_eq!(controller.finalize(StopReason::Error), None);
    assert_eq!(controller.finalize(StopReason::Aborted), None);
    // completed（Stop）才采用 cap。
    assert_eq!(
        controller.finalize(StopReason::Stop),
        Some(BudgetStopReason::TokenCapped)
    );
    assert_eq!(
        controller.stop_reason(),
        Some(BudgetStopReason::TokenCapped)
    );
}

#[test]
fn budget_stop_reasons_map_to_typed_stop_reasons() {
    assert_eq!(
        BudgetStopReason::TurnCapped.stop_reason(),
        StopReason::TurnCapped
    );
    assert_eq!(
        BudgetStopReason::TokenCapped.stop_reason(),
        StopReason::TokenCapped
    );
    assert_eq!(
        BudgetStopReason::CostCapped.stop_reason(),
        StopReason::CostCapped
    );
    assert_eq!(
        BudgetStopReason::TimeCapped.stop_reason(),
        StopReason::TimeCapped
    );
    assert_eq!(BudgetStopReason::TurnCapped.as_str(), "turnCapped");
}

#[test]
fn unknown_price_reports_cost_unknown_instead_of_zero() {
    let free_model = Model {
        cost: Default::default(),
        ..model()
    };
    assert!(!model_cost_known(&free_model));
    let mut controller =
        BudgetController::new(BudgetConfig::new().with_max_cost_usd(1.0), &free_model);
    let decision = controller.begin_turn();
    assert!(decision.cost_unknown);
    assert_eq!(controller.snapshot().status, BudgetStatus::CostUnknown);
    controller.record_usage(&usage(1_000));
    let snapshot = controller.snapshot();
    assert!(snapshot.cost_unknown);
    assert_eq!(snapshot.cost_usd, 0.0);
    assert_eq!(controller.stop_reason(), None);

    let priced = Model {
        cost: kiana_ai::types::ModelCost {
            input: 3.0,
            output: 15.0,
            ..Default::default()
        },
        ..model()
    };
    assert!(model_cost_known(&priced));
    let mut priced_controller =
        BudgetController::new(BudgetConfig::new().with_max_cost_usd(0.000001), &priced);
    let decision = priced_controller.begin_turn();
    assert!(!decision.cost_unknown);
    let mut expensive = usage(1_000_000);
    expensive.cost.total = 0.02;
    priced_controller.record_usage(&expensive);
    let decision = priced_controller.begin_turn();
    assert_eq!(decision.force_final, Some(BudgetStopReason::CostCapped));
}

// ---------------------------------------------------------------------------
// context report
// ---------------------------------------------------------------------------

#[tokio::test]
async fn context_report_matches_provider_reported_input_within_ten_percent() {
    let context = AgentContext {
        messages: vec![
            user_message("first request"),
            AgentMessage::Standard(Message::Assistant(assistant(
                vec![text_block("first answer")],
                StopReason::Stop,
                120,
            ))),
            user_message("second request with some more text"),
        ],
        tools: Some(vec![read_tool()]),
    };
    let report = build_context_report(
        &context,
        &model(),
        &ContextReportOptions::new("stand-in prompt for the next request"),
    );
    assert!(report.total_tokens > 0);
    assert!(!report.prompt.is_empty() || report.prompt_tokens > 0);

    // 用 mock provider 记录同一份「下一次请求」的 provider-reported input。
    let admin = kiana_ai::providers::mock::MockLlmAdmin::new();
    admin.register(
        "report",
        kiana_ai::providers::mock::MockTrajectory::new().then_text("ok"),
    );
    let handle = admin
        .provider("report", Default::default())
        .expect("mock provider");
    use kiana_ai::models::ProviderStreams;
    let mut messages: Vec<Message> = context
        .messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(message) => Some(message.clone()),
            AgentMessage::Custom(_) => None,
        })
        .collect();
    messages.push(Message::User(UserMessage {
        role: UserRole::User,
        content: kiana_ai::types::UserContent::Text(
            "stand-in prompt for the next request".to_string(),
        ),
        timestamp: 2,
    }));
    let normalized = normalize_context(&Context {
        system_prompt: None,
        messages,
        tools: None,
    });
    let stream =
        handle
            .core
            .stream_simple(&handle.model, &normalized, SimpleStreamOptions::default());
    let provider_message = stream.result().await.expect("mock result");
    let provider_input = provider_message.usage.input;
    assert!(provider_input > 0);
    let difference = (report.total_tokens as f64 - provider_input as f64).abs();
    assert!(
        difference / (provider_input as f64) < 0.10,
        "report {} vs provider {}",
        report.total_tokens,
        provider_input
    );
}

#[tokio::test(start_paused = true)]
async fn manual_condensation_settles_after_token_drop() {
    let mut values = vec![1000u64, 900, 900, 900].into_iter();
    let event = observe_condensation(
        1000,
        move || {
            let value = values.next().unwrap_or(900);
            std::future::ready(Some(value))
        },
        kiana_agent_core::context_report::CondensationConfig::default(),
    )
    .await;
    assert_eq!(event.phase, CondensationPhase::Settled);
    assert_eq!(event.before_tokens, 1000);
    assert_eq!(event.after_tokens, 900);
    assert_eq!(event.saved_tokens, 100);
    assert!(event.is_settled());
}

#[tokio::test(start_paused = true)]
async fn rising_token_counts_reset_the_settle_window() {
    let mut polls = 0u64;
    let event = observe_condensation(
        1000,
        move || {
            polls += 1;
            let value = if polls == 1 { 900 } else { 1200 };
            std::future::ready(Some(value))
        },
        kiana_agent_core::context_report::CondensationConfig::default(),
    )
    .await;
    assert_eq!(
        event.phase,
        CondensationPhase::Failed,
        "回落后又回升不能算收敛"
    );
}

#[tokio::test(start_paused = true)]
async fn manual_condensation_timeout_is_failed() {
    let event = observe_condensation(
        1000,
        || std::future::ready(Some(1000)),
        kiana_agent_core::context_report::CondensationConfig::default(),
    )
    .await;
    assert_eq!(event.phase, CondensationPhase::Failed);
    assert_eq!(event.saved_tokens, 0);
    assert!(event.error.is_some());
}

// ---------------------------------------------------------------------------
// round-20 回归
// ---------------------------------------------------------------------------

/// round-20 #1/#15：budget final turn 的合成 tool result 必须成对发 `message_start` /
/// `message_end`（否则 state / 会话文件只看到没有回复的 assistant(tool_calls)），并且
/// `finishTurn` 不能因为预算收尾被跳过。
#[tokio::test]
async fn force_final_synthetic_results_are_persisted_and_finish_turn_runs() {
    let calls = Arc::new(AtomicUsize::new(0));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(
            calls.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )]),
    };
    let budget = budget_handle(BudgetConfig::new().with_max_tokens(100));
    let finished = Arc::new(AtomicUsize::new(0));
    let finished_for = finished.clone();
    let mut config = base_config().with_budget(budget.clone());
    config.finish_turn = Some(Arc::new(move |_turn, _signal| {
        let finished = finished_for.clone();
        Box::pin(async move {
            finished.fetch_add(1, Ordering::SeqCst);
            None
        })
    }));
    let script: Script = Arc::new(Mutex::new(VecDeque::from(vec![
        assistant(
            vec![tool_call("bash", json!({"command": "step 1"}))],
            StopReason::ToolUse,
            150,
        ),
        assistant(
            vec![tool_call("bash", json!({"command": "step 2"}))],
            StopReason::ToolUse,
            5,
        ),
    ])));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests);
    let (result, events) = run(context, config, stream_fn).await;
    let messages = result.expect("capped run succeeds");

    // 历史工具只执行一次；final turn 的工具调用没有执行。
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(finished.load(Ordering::SeqCst), 2);

    let tool_result_ends: Vec<kiana_ai::types::ToolResultMessage> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::ToolResult(result)),
            } => Some(result.clone()),
            _ => None,
        })
        .collect();
    // 1 条实际执行结果 + 1 条预算合成结果。
    assert_eq!(tool_result_ends.len(), 2, "{tool_result_ends:?}");
    let synthetic = tool_result_ends
        .iter()
        .find(|result| result.is_error)
        .expect("synthetic failure result");
    assert!(
        tool_result_ends
            .iter()
            .any(|result| result.tool_call_id == synthetic.tool_call_id)
    );
    let text = kiana_ai::utils::text::content_text_user(&synthetic.content, "\n");
    assert!(text.contains("budget is exhausted"), "{text}");
    // 返回值（agent_end.messages）与事件保持一致。
    assert!(messages.iter().any(|message| matches!(
        message,
        AgentMessage::Standard(Message::ToolResult(result)) if result.is_error
    )));
}

#[tokio::test]
async fn prepare_next_turn_keeps_tool_declarations_stable_for_the_budget_final_turn() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_prepare = calls.clone();
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(
            calls.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )]),
    };
    let budget = budget_handle(BudgetConfig::new().with_max_tokens(100));
    let mut config = base_config().with_budget(budget);
    config.prepare_next_turn = Some(Arc::new(move |turn| {
        let tools = vec![bash_tool(
            calls_for_prepare.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )];
        Box::pin(async move {
            Some(AgentLoopTurnUpdate {
                context: Some(AgentContext {
                    messages: turn.context.messages,
                    tools: Some(tools),
                }),
                ..Default::default()
            })
        })
    }));
    let script: Script = Arc::new(Mutex::new(VecDeque::from(vec![
        assistant(
            vec![tool_call("bash", json!({"command": "step 1"}))],
            StopReason::ToolUse,
            150,
        ),
        assistant(vec![text_block("final answer")], StopReason::Stop, 5),
    ])));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let stream_fn = scripted_stream(script, requests.clone());
    let (result, _events) = run(context, config, stream_fn).await;
    assert!(result.is_ok());
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let first = requests[0].as_context();
    let second = requests[1].as_context();
    assert_eq!(
        get_current_tools(&first.messages),
        get_current_tools(&second.messages)
    );
    assert_eq!(get_current_tools(&second.messages).len(), 1);
    assert!(second.messages.iter().all(|message| match message {
        Message::System(system) => system.tools_removed.is_none(),
        _ => true,
    }));
}

/// round-20 #3 / round-21 #1、#6：预算在请求前停止时，已 drain 的 steering 消息必须
/// 写入 transcript（而不是回填粘性的 steering 队列，导致自动 continuation 死循环）。
#[tokio::test]
async fn cancellation_preserves_dequeued_follow_up() {
    let signal = CancellationToken::new();
    let cancel = signal.clone();
    let mut config = base_config();
    config.get_follow_up_messages = Some(Arc::new(move || {
        cancel.cancel();
        Box::pin(async { vec![user_message("queued follow up")] })
    }));
    let script = Arc::new(Mutex::new(VecDeque::from([assistant(
        vec![text_block("done")],
        StopReason::Stop,
        1,
    )])));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let stream = kiana_agent_core::agent_loop::agent_loop(
        vec![user_message("go")],
        context_with_tools(),
        config,
        Some(signal),
        Some(scripted_stream(script, requests)),
    );
    let messages = tokio::time::timeout(Duration::from_secs(2), stream.result())
        .await
        .unwrap();
    assert_eq!(messages.last(), Some(&user_message("queued follow up")));
}

#[tokio::test]
async fn budget_stop_persists_already_drained_steering_messages() {
    let polls = Arc::new(AtomicUsize::new(0));
    let polls_for = polls.clone();
    let mut config =
        base_config().with_budget(budget_handle(BudgetConfig::new().with_max_turns(1)));
    config.get_steering_messages = Some(Arc::new(move || {
        let index = polls_for.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            // 第一次（run 开始前）为空；第一次请求结束后才返回 steering。
            if index == 0 {
                Vec::new()
            } else {
                vec![user_message("steer me")]
            }
        })
    }));
    let script: Script = Arc::new(Mutex::new(VecDeque::from(vec![assistant(
        vec![text_block("done")],
        StopReason::Stop,
        1,
    )])));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let (result, events) = run(
        context_with_tools(),
        config,
        scripted_stream(script, requests),
    )
    .await;
    let messages = result.expect("capped run succeeds");
    let persisted = messages.iter().rev().find_map(|message| match message {
        AgentMessage::Standard(Message::User(user)) => Some(
            kiana_ai::utils::text::content_text_user_content(&user.content, "\n"),
        ),
        _ => None,
    });
    assert_eq!(
        persisted.as_deref(),
        Some("steer me"),
        "steering message must be persisted instead of disappearing"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::MessageEnd {
            message: AgentMessage::Standard(Message::User(user)),
        } if kiana_ai::utils::text::content_text_user_content(&user.content, "\n")
            == "steer me"
    )));
}

fn context_with_tools() -> AgentContext {
    AgentContext {
        messages: Vec::new(),
        tools: None,
    }
}

/// round-20 #4/#6：guard 硬停要为 open tool calls 补合成结果；下一次 run 必须重置
/// `stopped` 与历史，而不是让后续每个 prompt 都失败。
#[tokio::test]
async fn loop_guard_stop_emits_synthetic_results_and_resets_between_runs() {
    let guard: kiana_agent_core::loop_guard::LoopGuardHandle =
        Arc::new(Mutex::new(LoopGuard::new(LoopGuardConfig {
            soft_tool_calls_per_turn: 1,
            hard_tool_call_multiplier: 1,
            ..Default::default()
        })));
    let calls = Arc::new(AtomicUsize::new(0));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![bash_tool(
            calls.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )]),
    };
    let config = base_config().with_loop_guard(guard.clone());
    let script: Script = Arc::new(Mutex::new(VecDeque::from(vec![assistant(
        vec![tool_call("bash", json!({"command": "loop"}))],
        StopReason::ToolUse,
        1,
    )])));
    let requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let (result, events) = run(context, config, scripted_stream(script, requests)).await;
    let messages = result.expect("loop guard closes the run");
    let detection = guard
        .lock()
        .unwrap()
        .snapshot()
        .stopped
        .expect("loop detected");
    assert_eq!(detection.kind, LoopDetectorKind::TurnToolCallLimit);
    assert_terminal_turn(&events, StopReason::Error, 1, 1);
    assert!(messages.iter().any(|message| {
        message
            .as_assistant()
            .is_some_and(|assistant| assistant.raw_stop_reason.as_deref() == Some("loopDetected"))
    }));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "tool must not execute");
    let ended_tool_results: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::ToolResult(result)),
            } => Some(result.clone()),
            _ => None,
        })
        .collect();
    let Some(AgentEvent::AgentEnd { messages }) = events.last() else {
        panic!("hard stop must end the stream");
    };
    assert!(matches!(
        messages.last(),
        Some(AgentMessage::Standard(Message::ToolResult(_)))
    ));
    assert_eq!(ended_tool_results.len(), 1);
    assert!(ended_tool_results[0].is_error);
    let text = kiana_ai::utils::text::content_text_user(&ended_tool_results[0].content, "\n");
    assert!(
        text.contains("loop guard") && text.contains("loopDetected"),
        "{text}"
    );

    // 同一 guard 句柄的下一次 run：reset 之后正常完成。
    let second_script: Script = Arc::new(Mutex::new(VecDeque::from(vec![assistant(
        vec![text_block("fresh run")],
        StopReason::Stop,
        1,
    )])));
    let second_requests: Requests = Arc::new(Mutex::new(Vec::new()));
    let second_config = base_config().with_loop_guard(guard.clone());
    let (second_result, _) = run(
        AgentContext {
            messages: Vec::new(),
            tools: None,
        },
        second_config,
        scripted_stream(second_script, second_requests),
    )
    .await;
    assert!(second_result.is_ok(), "{second_result:?}");
    assert!(guard.lock().unwrap().stopped().is_none());
}

/// round-20 #10 / round-21 #5：手工压缩的收敛等待必须响应**等待期间**的取消，而不是
/// 只检查进入时的状态，更不是轮询到 settle/timeout。
#[tokio::test]
async fn observe_condensation_can_be_cancelled_while_waiting() {
    let token = CancellationToken::new();
    let cancel = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let event = tokio::time::timeout(
        Duration::from_secs(1),
        observe_condensation_with_signal(
            1_000,
            || async { Some(900) },
            kiana_agent_core::context_report::CondensationConfig::default()
                .with_settle(std::time::Duration::from_secs(10)),
            Some(&token),
        ),
    )
    .await
    .expect("cancellation must interrupt the wait");
    assert_eq!(event.phase, CondensationPhase::Failed);
    assert_eq!(event.error.as_deref(), Some("compaction cancelled"));
}

/// round-20 #2 / round-21 #9：流结束但没有提交结果时，`result()` 永远 pending；取消必须
/// 能打断它，并用一条 `aborted` assistant 消息正常收尾（闭合 message_start、走
/// `finishTurn` 与 turn_end/agent_end），而不是留下未闭合的 assistant start。
#[tokio::test]
async fn a_stream_without_a_result_can_be_cancelled() {
    let token = CancellationToken::new();
    let cancel = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let stream_fn: StreamFn = Arc::new(|_model, _context, _options| {
        Box::pin(async move {
            let stream = create_assistant_message_event_stream();
            // 先发一个 start partial，再结束但不提交结果。
            let _ = stream.push(AssistantMessageEvent::Start {
                partial: Box::new(assistant(vec![text_block("partial")], StopReason::Stop, 1)),
            });
            stream.end_without_result();
            Ok(stream)
        })
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink_events = events.clone();
    let sink: AgentEventSink = Arc::new(move |event| {
        sink_events.lock().unwrap().push(event);
        Box::pin(async {})
    });
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        run_agent_loop(
            vec![user_message("go")],
            AgentContext {
                messages: Vec::new(),
                tools: None,
            },
            base_config(),
            sink,
            Some(token),
            Some(stream_fn),
        ),
    )
    .await
    .expect("the run must not hang on a result that never arrives");
    assert!(outcome.is_ok(), "{outcome:?}");
    let events = events.lock().unwrap();
    let starts = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::MessageStart {
                    message: AgentMessage::Standard(Message::Assistant(_))
                }
            )
        })
        .count();
    let ends = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::MessageEnd {
                    message: AgentMessage::Standard(Message::Assistant(_))
                }
            )
        })
        .count();
    assert_eq!(starts, ends, "assistant message_start must be closed");
    let aborted = events.iter().rev().find_map(|event| match event {
        AgentEvent::MessageEnd {
            message: AgentMessage::Standard(Message::Assistant(assistant)),
        } => Some(assistant.clone()),
        _ => None,
    });
    let aborted = aborted.expect("aborted assistant message_end");
    assert_eq!(aborted.stop_reason, StopReason::Aborted);
    assert_eq!(aborted.error_message.as_deref(), Some("Request aborted"));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::TurnEnd { .. })),
        "aborted run must still emit turn_end"
    );
}

/// round-20 #12：被取消而未执行的调用不能留下过期的 `pending_result`。
#[test]
fn discarding_a_pending_result_prevents_stale_matches() {
    let mut config = LoopGuardConfig::default();
    config.thresholds.insert(
        LoopDetectorKind::ShellStagnation,
        DetectorThreshold::new(1, 2),
    );
    let mut guard = LoopGuard::new(config);
    let arguments: IndexMap<String, Value> = match json!({"command": "echo hi"}) {
        Value::Object(map) => map.into_iter().collect(),
        _ => unreachable!(),
    };
    let mut skipped = tool_call("bash", json!({"command": "echo hi"}));
    let AssistantContentBlock::ToolCall(call) = &mut skipped else {
        unreachable!();
    };
    call.id = "call-skipped".to_owned();
    let assistant = assistant(
        vec![tool_call("bash", json!({"command": "echo hi"})), skipped],
        StopReason::ToolUse,
        1,
    );
    assert_eq!(
        guard.observe_assistant(&assistant),
        LoopGuardOutcome::Continue
    );
    guard.discard_pending_result("call-skipped", "bash", &arguments);
    assert_eq!(
        guard.observe_tool_result_for_call("call-skipped", "bash", &arguments, "output", false),
        LoopGuardOutcome::Continue
    );
    let LoopGuardOutcome::Warn(detection) =
        guard.observe_tool_result("bash", &arguments, "output", false)
    else {
        panic!("the non-discarded call should reach the one-result warning threshold");
    };
    assert_eq!(detection.kind, LoopDetectorKind::ShellStagnation);
    assert_eq!(detection.count, 1);
    assert_eq!(
        guard.observe_tool_result("bash", &arguments, "output", false),
        LoopGuardOutcome::Continue
    );
}

fn is_reminder(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::Standard(Message::User(user))
        if kiana_ai::utils::text::content_text_user_content(&user.content, "\n")
            .starts_with("<system-reminder>"))
}

fn assert_terminal_turn(events: &[AgentEvent], reason: StopReason, tokens: u64, tool_count: usize) {
    let [
        ..,
        AgentEvent::TurnEnd {
            message,
            tool_results,
        },
        AgentEvent::AgentEnd { .. },
    ] = events
    else {
        panic!("expected one finished terminal turn");
    };
    let assistant = message.as_assistant().expect("assistant");
    assert_eq!(assistant.stop_reason, reason);
    assert_eq!(assistant.usage.total_tokens, tokens);
    assert_eq!(tool_results.len(), tool_count);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, AgentEvent::AgentEnd { .. }))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn wall_clock_interrupts_an_open_provider_stream_and_keeps_the_partial_usage() {
    let budget = budget_handle(BudgetConfig::new().with_max_wall_clock(Duration::from_millis(500)));
    let stream_fn: StreamFn = Arc::new(|_, _, _| {
        Box::pin(async {
            let stream = create_assistant_message_event_stream();
            let _ = stream.push(AssistantMessageEvent::Start {
                partial: Box::new(assistant(
                    vec![text_block("partial")],
                    StopReason::Pending,
                    7,
                )),
            });
            Ok(stream)
        })
    });
    let (result, events) = tokio::time::timeout(
        Duration::from_secs(2),
        run(
            context_with_tools(),
            base_config().with_budget(budget.clone()),
            stream_fn,
        ),
    )
    .await
    .expect("wall-clock deadline must wake recv");
    let messages = result.expect("timeout closes normally");
    assert_eq!(
        messages
            .last()
            .and_then(AgentMessage::as_assistant)
            .unwrap()
            .stop_reason,
        StopReason::TimeCapped
    );
    assert_terminal_turn(&events, StopReason::TimeCapped, 7, 0);
    assert_eq!(
        budget.lock().unwrap().stop_reason(),
        Some(BudgetStopReason::TimeCapped)
    );
}

#[tokio::test(start_paused = true)]
async fn wall_clock_interrupts_a_noncooperative_tool_and_pairs_every_call() {
    struct NeverReturns;

    impl kiana_agent_core::types::AgentToolExecute for NeverReturns {
        fn execute<'a>(
            &'a self,
            _id: &'a str,
            _params: Value,
            _signal: Option<&'a CancellationToken>,
            _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        ) -> kiana_agent_core::types::BoxFuture<
            'a,
            Result<AgentToolResult<Value>, kiana_agent_core::types::AgentToolError>,
        > {
            Box::pin(std::future::pending())
        }
    }

    let mut slow_tool = bash_tool(
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(Vec::new())),
    );
    slow_tool.execute = Arc::new(NeverReturns);
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![slow_tool, read_tool()]),
    };
    let script = Arc::new(Mutex::new(VecDeque::from([assistant(
        vec![
            tool_call("bash", json!({"command": "test"})),
            tool_call("read", json!({"path": "test"})),
        ],
        StopReason::ToolUse,
        12,
    )])));
    let budget = budget_handle(BudgetConfig::new().with_max_wall_clock(Duration::from_millis(500)));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (result, events) = tokio::time::timeout(
        Duration::from_secs(2),
        run(
            context,
            base_config().with_budget(budget.clone()),
            scripted_stream(script, requests.clone()),
        ),
    )
    .await
    .expect("wall-clock deadline must stop both running and queued calls");
    let messages = result.expect("timeout closes normally");
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(tool_result_messages(&events), 2);
    assert_terminal_turn(&events, StopReason::TimeCapped, 12, 2);
    assert_eq!(
        budget.lock().unwrap().stop_reason(),
        Some(BudgetStopReason::TimeCapped)
    );
    let message = messages
        .iter()
        .find_map(AgentMessage::as_assistant)
        .unwrap();
    assert_eq!(message.raw_stop_reason.as_deref(), Some("timeCapped"));
    assert!(
        messages
            .iter()
            .filter_map(|message| match message {
                AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
                _ => None,
            })
            .all(|result| result.is_error)
    );
}

#[tokio::test(start_paused = true)]
async fn user_cancellation_interrupts_an_open_provider_stream_without_a_budget() {
    let token = CancellationToken::new();
    let cancel = token.clone();
    let stream_fn: StreamFn = Arc::new(move |_, _, _| {
        let cancel = cancel.clone();
        Box::pin(async {
            let stream = create_assistant_message_event_stream();
            let _ = stream.push(AssistantMessageEvent::Start {
                partial: Box::new(assistant(
                    vec![
                        text_block("partial"),
                        tool_call("read", json!({"path": "demo"})),
                    ],
                    StopReason::Pending,
                    4,
                )),
            });
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                cancel.cancel();
            });
            Ok(stream)
        })
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = events.clone();
    let emit: AgentEventSink = Arc::new(move |event| {
        recorded.lock().unwrap().push(event);
        Box::pin(async {})
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        run_agent_loop(
            vec![user_message("go")],
            context_with_tools(),
            base_config(),
            emit,
            Some(token),
            Some(stream_fn),
        ),
    )
    .await
    .expect("user cancellation must wake recv")
    .expect("cancelled run closes normally");
    let events = events.lock().unwrap();
    assert_terminal_turn(&events, StopReason::Aborted, 4, 1);
    assert!(events.iter().any(|event| matches!(event,
        AgentEvent::MessageEnd { message: AgentMessage::Standard(Message::ToolResult(result)) }
            if result.tool_call_id == "call-read" && result.is_error
    )));
}

#[tokio::test]
async fn dynamic_model_updates_refresh_budget_prices_before_dispatch() {
    let priced = Model {
        cost: kiana_ai::types::ModelCost {
            input: 1.0,
            ..Default::default()
        },
        ..model()
    };
    let budget = Arc::new(Mutex::new(BudgetController::new(
        BudgetConfig::new().with_max_cost_usd(1.0),
        &priced,
    )));
    let mut config = base_config().with_budget(budget.clone());
    config.model = priced.clone();
    config.prepare_next_turn = Some(Arc::new(move |turn| {
        Box::pin(async move {
            (turn.message.usage.total_tokens == 1).then(|| AgentLoopTurnUpdate {
                model: Some(Model {
                    id: "unpriced".into(),
                    ..model()
                }),
                ..Default::default()
            })
        })
    }));
    let counter = Arc::new(AtomicUsize::new(0));
    config.prepare_request = Some(Arc::new(move |_, _| {
        let is_third = counter.fetch_add(1, Ordering::SeqCst) == 2;
        let priced = priced.clone();
        Box::pin(async move {
            is_third.then_some(kiana_agent_core::types::AgentRequestUpdate {
                model: Some(priced),
                ..Default::default()
            })
        })
    }));
    let context = AgentContext {
        messages: Vec::new(),
        tools: Some(vec![read_tool()]),
    };
    let answers = (1..=3)
        .map(|turn| {
            let mut message = if turn <= 2 {
                assistant(
                    vec![tool_call("read", json!({"path": format!("file-{turn}")}))],
                    StopReason::ToolUse,
                    turn,
                )
            } else {
                assistant(vec![text_block("done")], StopReason::Stop, turn)
            };
            message.usage.cost.total = match turn {
                1 => 0.01,
                3 => 0.02,
                _ => 0.0,
            };
            message
        })
        .collect::<VecDeque<_>>();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = requests.clone();
    let answers = Mutex::new(answers);
    let budget_for_request = budget.clone();
    let stream_fn: StreamFn = Arc::new(move |model, context, _| {
        let cost_unknown = budget_for_request.lock().unwrap().cost_unknown();
        recorded
            .lock()
            .unwrap()
            .push((context, model.id, cost_unknown));
        let answer = answers.lock().unwrap().pop_front().unwrap();
        Box::pin(async move { Ok(stream_for(answer)) })
    });
    let (result, _) = run(context, config, stream_fn).await;
    assert_eq!(
        result
            .unwrap()
            .iter()
            .filter(|message| is_reminder(message))
            .count(),
        1
    );
    let requests = requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .map(|(_, model, unknown)| (model.as_str(), *unknown))
            .collect::<Vec<_>>(),
        [
            ("test-model", false),
            ("unpriced", true),
            ("test-model", false)
        ]
    );
    assert!(last_message_text(&requests[1].0).contains("Model pricing is unavailable"));
    assert!(!last_message_text(&requests[2].0).contains("Model pricing is unavailable"));
    assert!((budget.lock().unwrap().cost_usd() - 0.03).abs() < f64::EPSILON);
}
