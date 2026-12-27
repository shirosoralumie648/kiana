//! 子代理生产入口（`AgentSession::spawn_subagent` / `run_subagent`）。
//!
//! 覆盖 audit 发现 5：运行时之外必须有一个驱动模型循环的生产入口。这里用 faux
//! provider 走真实的 `Agent` 循环（工具调用 → 结果 → 下一轮），并断言：
//! * 终态、transcript、usage、receipts 都来自真实事件，而不是测试手工写入；
//! * `maxTurns` 超限会中止 run 并写 `turn_capped`；
//! * yield 契约的装配输出进入终态；
//! * `spawn_named_subagent` 能从内建定义加载并完成一次 run。

use crate::common;
#[path = "subagent_runner/worker_background.rs"]
mod worker_background;

use std::sync::Arc;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, BoxFuture,
};
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message, faux_text, faux_tool_call,
};
use kiana_ai::types::{
    AssistantContentBlock, JsonObject, JsonValue, Model, StopReason, TextContent, TextKind,
    UserContentBlock,
};
use kiana_config::settings::schema::Settings;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::stream_simple_stream_fn;
use kiana_session::subagent::{
    FollowUpInbox, IsolationMode, IsolationOptions, MemoryWorkStore, SubagentError,
    SubagentParentContext, SubagentRunOptions, SubagentRunOutcome, SubagentRuntime,
    SubagentRuntimeOptions, SubagentStopReason, SubagentTerminal, SubagentTerminalState, ToolPool,
    WorkOptions, YieldContract, encode_work_result, run_subagent,
};
use serde_json::json;

struct EchoExecute;

impl AgentToolExecute for EchoExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: format!("echo: {params}"),
                    text_signature: None,
                })],
                details: params,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn echo_tool() -> AgentTool {
    AgentTool {
        name: "echo".to_string(),
        label: "Echo".to_string(),
        description: "echo back the arguments".to_string(),
        parameters: json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(EchoExecute),
    }
}

fn registration() -> (Arc<kiana_ai::providers::faux::FauxCore>, Model) {
    let core = create_faux_core(RegisterFauxProviderOptions {
        ..Default::default()
    });
    let faux = Arc::new(core.clone());
    register_api_provider(ApiProvider::from_streams(faux.api(), Arc::new(core)), None);
    let model = faux.models().first().cloned().expect("faux model");
    (faux, model)
}

fn tool_call_message(name: &str, arguments: JsonValue) -> FauxResponseStep {
    let arguments: JsonObject = serde_json::from_value(arguments).expect("object");
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(text, Default::default()))
}

fn general_purpose() -> kiana_session::agent_definition::AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin general-purpose")
}

fn runtime_with_tools(
    options: SubagentRuntimeOptions,
    tools: Vec<AgentTool>,
) -> Arc<SubagentRuntime> {
    let parent = SubagentParentContext::new(
        "parent-session",
        std::env::temp_dir().join("kiana-runner-parent"),
        ToolPool::new(tools),
    );
    Arc::new(SubagentRuntime::prepare(general_purpose(), parent, options).expect("prepare"))
}

fn runtime_with_echo_tool(options: SubagentRuntimeOptions) -> Arc<SubagentRuntime> {
    runtime_with_tools(options, vec![echo_tool()])
}

fn echo_tool_named(name: &str) -> AgentTool {
    let mut tool = echo_tool();
    tool.name = name.to_string();
    tool
}

fn run_options(model: Model, prompt: &str) -> SubagentRunOptions {
    SubagentRunOptions {
        model,
        thinking_level: None,
        stream_fn: Some(stream_simple_stream_fn()),
        prompt: prompt.to_string(),
        cancel: None,
        session_id: None,
    }
}

async fn assert_completed(outcome: &SubagentRunOutcome) {
    assert_eq!(
        outcome.terminal.terminal,
        SubagentTerminal::Completed,
        "{:?}",
        outcome.terminal
    );
}

#[tokio::test]
async fn child_startup_sets_the_shared_budget_model_before_requesting() {
    use kiana_agent_core::budget::{BudgetConfig, budget_handle};

    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut model = harness.agent.model();
        model.cost.input = 1.0;
        let budget = budget_handle(
            BudgetConfig::new().with_max_cost_usd(1.0),
            &Model::default(),
        );
        harness.agent.set_budget(Some(Arc::clone(&budget)));
        assert!(budget.lock().unwrap().cost_unknown());

        harness.set_responses(vec![FauxResponseStep::message_factory(move |_| {
            assert!(!budget.lock().unwrap().cost_unknown());
            std::future::ready(faux_assistant_message("done", Default::default()))
        })]);
        let runtime = Arc::new(
            harness
                .session
                .prepare_subagent(general_purpose(), SubagentRuntimeOptions::default())
                .unwrap(),
        );
        let outcome = run_subagent(runtime, run_options(model, "answer"))
            .await
            .unwrap();
        assert_completed(&outcome).await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn runner_drives_the_model_loop_and_collects_terminal_usage_receipts() {
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("echo", json!({"text": "hello"})),
        text_message("all done"),
    ]);
    let session_dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        session_dir: Some(session_dir.path().to_path_buf()),
        session_id: Some("child-runner".to_string()),
        ..Default::default()
    });
    let outcome = run_subagent(runtime.clone(), run_options(model, "use echo please"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(outcome.terminal.result.as_deref(), Some("all done"));
    // 用户消息 + assistant(tool call) + tool result + assistant(final) 都进了 transcript。
    assert!(outcome.messages.len() >= 4, "{:?}", outcome.messages);
    assert!(
        outcome
            .messages
            .iter()
            .any(|message| message
                .as_standard()
                .is_some_and(|message| common::json_text(message)
                    .unwrap_or_default()
                    .contains("echo:"))),
        "tool output missing from transcript"
    );
    assert!(outcome.usage.total_tokens > 0, "usage: {:?}", outcome.usage);
    assert_eq!(outcome.receipts.len(), 1, "{:?}", outcome.receipts);
    assert_eq!(outcome.receipts[0].tool, "echo");
    let session_file = outcome.session_file.clone().expect("persistent session");
    assert!(
        std::path::Path::new(&session_file).exists(),
        "{session_file}"
    );
    // 运行时的 transcript 与返回的消息一致（增量落盘生效）。
    assert_eq!(runtime.messages().len(), outcome.messages.len());
}

#[tokio::test]
async fn runner_aborts_and_terminalizes_when_max_turns_is_exceeded() {
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("echo", json!({"n": 1})),
        tool_call_message("echo", json!({"n": 2})),
        text_message("never reached"),
    ]);
    let mut definition = general_purpose();
    definition.max_turns = Some(1);
    let parent = SubagentParentContext::new(
        "parent-session",
        std::env::temp_dir().join("kiana-runner-parent"),
        ToolPool::new(vec![echo_tool()]),
    );
    let runtime = Arc::new(
        SubagentRuntime::prepare(definition, parent, SubagentRuntimeOptions::default())
            .expect("prepare"),
    );
    let outcome = run_subagent(runtime, run_options(model, "loop"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(
        outcome.terminal.stop_reason,
        Some(SubagentStopReason::TurnCapped)
    );
    // 只有第一轮的工具执行了；第二轮开始前被中止。
    assert_eq!(outcome.receipts.len(), 1, "{:?}", outcome.receipts);
}

#[tokio::test]
async fn runner_warns_near_turn_limit_and_keeps_partial_conclusion_when_capped() {
    let (faux, model) = registration();
    let request_texts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut responses = Vec::new();
    for n in 1..=3 {
        let captured = Arc::clone(&request_texts);
        responses.push(FauxResponseStep::message_factory(move |input| {
            captured
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(common::json_text(&input.context).unwrap_or_default());
            let arguments: JsonObject = serde_json::from_value(json!({"n": n})).expect("object");
            let message = if n == 3 {
                faux_assistant_message(
                    vec![
                        AssistantContentBlock::Text(faux_text("partial conclusion")),
                        AssistantContentBlock::ToolCall(faux_tool_call("echo", arguments)),
                    ],
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                )
            } else {
                faux_assistant_message(
                    faux_tool_call("echo", arguments),
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                )
            };
            std::future::ready(message)
        }));
    }
    responses.push(text_message("never reached"));
    faux.set_responses(responses);
    let mut definition = general_purpose();
    definition.max_turns = Some(3);
    let parent = SubagentParentContext::new(
        "parent-session",
        std::env::temp_dir().join("kiana-runner-parent"),
        ToolPool::new(vec![echo_tool()]),
    );
    let runtime = Arc::new(
        SubagentRuntime::prepare(definition, parent, SubagentRuntimeOptions::default())
            .expect("prepare"),
    );
    let outcome = run_subagent(runtime, run_options(model, "loop"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(
        outcome.terminal.stop_reason,
        Some(SubagentStopReason::TurnCapped)
    );
    let error = outcome.terminal.error.clone().unwrap_or_default();
    assert!(error.starts_with("maxTurns limit (3) exceeded"), "{error}");
    assert!(
        error.contains("last assistant conclusion: partial conclusion"),
        "{error}"
    );
    assert_eq!(outcome.receipts.len(), 3, "{:?}", outcome.receipts);
    assert_eq!(faux.state().call_count(), 3);

    let texts = request_texts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(
        !texts[0].contains("Turn limit warning:"),
        "warning must not be sent before the limit is near: {texts:?}"
    );
    assert!(
        texts[1].contains("Turn limit warning:") && texts[1].contains("2 of 3 turns left"),
        "warning should arrive before the next turn: {texts:?}"
    );
    // 提醒作为一条 user 消息留在上下文里，后续请求仍会带上；关键是只追加一次。
    assert_eq!(
        texts[2].matches("Turn limit warning:").count(),
        1,
        "turn-limit warning must be appended exactly once: {texts:?}"
    );
}

#[tokio::test]
async fn runner_stops_repeated_reads_with_loop_capped_after_reminders() {
    let (faux, model) = registration();
    let request_texts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut responses = Vec::new();
    for _ in 0..6 {
        let captured = Arc::clone(&request_texts);
        responses.push(FauxResponseStep::message_factory(move |input| {
            captured
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(common::json_text(&input.context).unwrap_or_default());
            let arguments: JsonObject =
                serde_json::from_value(json!({"path": "src/repeat.rs"})).expect("object");
            std::future::ready(faux_assistant_message(
                faux_tool_call("read", arguments),
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            ))
        }));
    }
    responses.push(text_message("never reached"));
    faux.set_responses(responses);
    let runtime = runtime_with_tools(
        SubagentRuntimeOptions::default(),
        vec![echo_tool_named("read")],
    );
    let outcome = run_subagent(runtime, run_options(model, "read it"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(
        outcome.terminal.stop_reason,
        Some(SubagentStopReason::LoopCapped)
    );
    let error = outcome.terminal.error.clone().unwrap_or_default();
    assert!(error.contains("loopDetected"), "{error}");
    assert_eq!(faux.state().call_count(), 6);
    // 第 6 次重复在真正执行工具前被硬停，只有前 5 次留下凭证。
    assert_eq!(outcome.receipts.len(), 5, "{:?}", outcome.receipts);

    let texts = request_texts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    // 请求上下文经 JSON 序列化后属性引号会被转义，这里只匹配不含引号的特征片段。
    let reminder_at = texts
        .iter()
        .position(|text| text.contains("<loop-guard") && text.contains("reminder-at"))
        .unwrap_or_else(|| panic!("ordinary loop-guard reminder missing: {texts:?}"));
    let final_warning_at = texts
        .iter()
        .position(|text| text.contains("<loop-guard") && text.contains("final-warning"))
        .unwrap_or_else(|| panic!("final loop-guard warning missing: {texts:?}"));
    assert!(
        reminder_at < final_warning_at,
        "reminder must arrive before the final warning: {reminder_at} vs {final_warning_at}"
    );

    let last_assistant = outcome
        .messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
        .expect("last assistant message");
    assert_eq!(
        last_assistant.raw_stop_reason.as_deref(),
        Some("loopDetected")
    );
    assert_eq!(last_assistant.stop_reason, StopReason::Error);
    assert!(
        last_assistant
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("loopDetected")),
        "{:?}",
        last_assistant.error_message
    );
}

#[tokio::test]
async fn runner_respects_parent_disabled_loop_guard() {
    let (faux, model) = registration();
    let mut responses = Vec::new();
    for _ in 0..6 {
        responses.push(tool_call_message("read", json!({"path": "src/repeat.rs"})));
    }
    responses.push(text_message("done without guard"));
    faux.set_responses(responses);
    let parent = SubagentParentContext::new(
        "parent-session",
        std::env::temp_dir().join("kiana-runner-parent"),
        ToolPool::new(vec![echo_tool_named("read")]),
    )
    .with_loop_guard(kiana_agent_core::LoopGuardConfig {
        enabled: false,
        ..Default::default()
    });
    let runtime = Arc::new(
        SubagentRuntime::prepare(general_purpose(), parent, SubagentRuntimeOptions::default())
            .expect("prepare"),
    );
    let outcome = run_subagent(runtime, run_options(model, "read it"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(
        outcome.terminal.result.as_deref(),
        Some("done without guard")
    );
    assert_eq!(outcome.receipts.len(), 6, "{:?}", outcome.receipts);
}

#[tokio::test]
async fn runner_retries_empty_final_answer_once_then_fails_with_diagnostics() {
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("read", json!({"path": "src/secret.txt"})),
        text_message(""),
        text_message(""),
    ]);
    let runtime = runtime_with_tools(
        SubagentRuntimeOptions::default(),
        vec![echo_tool_named("read")],
    );
    let outcome = run_subagent(runtime, run_options(model, "find the secret"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(
        outcome.terminal.stop_reason,
        Some(SubagentStopReason::Error)
    );
    assert_eq!(faux.state().call_count(), 3);
    let error = outcome.terminal.error.clone().unwrap_or_default();
    assert!(error.contains("没有给出结果"), "{error}");
    assert!(error.contains("turns=3"), "{error}");
    assert!(error.contains("steps=1"), "{error}");
    assert!(error.contains("src/secret.txt"), "{error}");
    assert!(
        outcome.terminal.result.is_none(),
        "empty answer must not fall back to completed: {:?}",
        outcome.terminal
    );
    assert!(
        outcome
            .messages
            .iter()
            .any(|message| common::json_text(message)
                .unwrap_or_default()
                .contains("did not contain a final answer")),
        "retry prompt missing from transcript: {:?}",
        outcome.messages
    );
}

#[tokio::test]
async fn runner_surfaces_yield_output_and_persists_the_session() {
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("yield", json!({"summary": "ok"})),
        text_message("done"),
    ]);
    let session_dir = tempfile::tempdir().expect("temp dir");
    let contract = YieldContract::new(json!({
        "type": "object",
        "required": ["summary"],
        "properties": {"summary": {"type": "string"}}
    }));
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        session_dir: Some(session_dir.path().to_path_buf()),
        session_id: Some("child-yield".to_string()),
        yield_contract: Some(contract),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "yield a summary"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(outcome.output, Some(json!({"summary": "ok"})));
    assert_eq!(
        outcome.terminal.result.as_deref(),
        Some("{\"summary\":\"ok\"}")
    );
}

#[tokio::test]
async fn runner_fails_when_a_yield_contract_is_left_incomplete() {
    let (faux, model) = registration();
    faux.set_responses(vec![
        tool_call_message("yield", json!({"labels": {"findings": ["a"]}})),
        text_message("done"),
    ]);
    let contract = YieldContract::new(json!({
        "type": "object",
        "required": ["summary", "findings"],
        "properties": {
            "summary": {"type": "string"},
            "findings": {"type": "array", "items": {"type": "string"}}
        }
    }));
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(contract),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "yield something"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert!(
        outcome
            .terminal
            .error
            .as_deref()
            .is_some_and(|error| error.contains("schema validation")),
        "incomplete yield must fail the run: {:?}",
        outcome.terminal
    );
}

#[tokio::test]
async fn runner_fails_an_empty_yield_submission_for_a_required_contract() {
    let (faux, model) = registration();
    // `yield {}` 是“调用过 yield 但没给任何字段”，结束时必须按 required 缺失判失败，
    // 不能静默回退成 assistant 文本。
    faux.set_responses(vec![
        tool_call_message("yield", json!({})),
        text_message("done"),
    ]);
    let contract = YieldContract::new(json!({
        "type": "object",
        "required": ["summary"],
        "properties": {"summary": {"type": "string"}}
    }));
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(contract),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "yield something"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert!(
        outcome
            .terminal
            .error
            .as_deref()
            .is_some_and(|error| error.contains("schema validation")),
        "{:?}",
        outcome.terminal
    );
}

#[tokio::test]
async fn runner_reports_a_length_truncated_model_response_as_failed() {
    let (faux, model) = registration();
    faux.set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
        "half an answer",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Length),
            ..Default::default()
        },
    ))]);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions::default());
    let outcome = run_subagent(runtime, run_options(model, "say something"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert_eq!(
        outcome.terminal.stop_reason,
        Some(SubagentStopReason::ModelLengthCapped)
    );
}

#[tokio::test]
async fn agent_session_spawn_named_subagent_runs_a_builtin_definition() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness.set_responses(vec![text_message("subagent finished from the named entry")]);
        let probe = harness.temp_dir.path().join("subagent-done.txt");
        std::fs::write(&probe, "ok").expect("probe");
        let outcome = harness
            .session
            .spawn_named_subagent(
                "general-purpose",
                SubagentRuntimeOptions {
                    session_id: Some("named-child".to_string()),
                    acceptance_criteria: vec!["file:subagent-done.txt exists".to_string()],
                    ..Default::default()
                },
                "say something",
                None,
            )
            .await
            .expect("spawn named subagent");
        assert_completed(&outcome).await;
        assert_eq!(
            outcome.terminal.result.as_deref(),
            Some("subagent finished from the named entry")
        );
        assert!(outcome.usage.total_tokens > 0);
        // 子代理终态自动验收：caller 的 criteria 在 `spawn_subagent` 返回前判定。
        let acceptance = outcome
            .acceptance
            .as_ref()
            .expect("subagent completion carries an acceptance report");
        assert!(acceptance.all_hold(), "{acceptance:?}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn project_subagent_definition_requires_project_trust() {
    common::run(async {
        let write_echoer = |cwd: &std::path::Path| {
            let agents_dir = cwd.join(".kiana").join("agents");
            std::fs::create_dir_all(&agents_dir).expect("project agents directory");
            std::fs::write(
                agents_dir.join("echoer.md"),
                "---\ndescription: Echoes the prompt\n---\nYou echo the user prompt.\n",
            )
            .expect("write project definition");
        };

        let harness = common::create_harness(common::HarnessOptions {
            settings_manager: Some(SettingsManager::in_memory_with_options(
                Settings::default(),
                SettingsManagerCreateOptions {
                    project_trusted: Some(false),
                },
            )),
            ..Default::default()
        })
        .await;
        write_echoer(harness.temp_dir.path());
        harness.set_responses(vec![text_message("must not be consumed")]);
        let error = harness
            .session
            .spawn_named_subagent(
                "echoer",
                SubagentRuntimeOptions::default(),
                "say something",
                None,
            )
            .await
            .expect_err("untrusted project definition is unavailable");
        let SubagentError::Agent { message } = error else {
            panic!("expected agent error, got {error:?}");
        };
        let prefix = "unknown subagent `echoer`; available: ";
        assert!(message.starts_with(prefix), "{message}");
        let available = message.strip_prefix(prefix).expect("available subagents");
        assert!(!available.split(", ").any(|name| name == "echoer"));
        assert_eq!(harness.get_pending_response_count(), 1);
        harness.cleanup();

        let harness = common::create_harness(common::HarnessOptions {
            settings_manager: Some(SettingsManager::in_memory_with_options(
                Settings::default(),
                SettingsManagerCreateOptions {
                    project_trusted: Some(true),
                },
            )),
            ..Default::default()
        })
        .await;
        write_echoer(harness.temp_dir.path());
        harness.set_responses(vec![text_message("project subagent finished")]);
        let outcome = harness
            .session
            .spawn_named_subagent(
                "echoer",
                SubagentRuntimeOptions::default(),
                "say something",
                None,
            )
            .await
            .expect("trusted project definition loads");
        assert_completed(&outcome).await;
        assert_eq!(
            outcome.terminal.result.as_deref(),
            Some("project subagent finished")
        );
        assert_eq!(harness.get_pending_response_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn a_malformed_yield_attempt_does_not_discard_the_final_text() {
    let (faux, model) = registration();
    // 第一次 yield 是畸形 payload（label 不是字符串），从未被装配器接受；
    // 模型随后给出正常回答，不能因为 attempted=true 就丢掉它。
    faux.set_responses(vec![
        tool_call_message("yield", json!({"label": 5})),
        text_message("final answer"),
    ]);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(YieldContract::new(json!({"type": "object"}))),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(outcome.terminal.result.as_deref(), Some("final answer"));
}

#[tokio::test]
async fn an_accepted_empty_yield_still_wins_over_the_final_text() {
    let (faux, model) = registration();
    // `yield {}` 被接受（没有 required 字段）时是显式空结果，不回退到文本。
    faux.set_responses(vec![
        tool_call_message("yield", json!({})),
        text_message("ignored answer"),
    ]);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(YieldContract::new(json!({"type": "object"}))),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(outcome.terminal.result.as_deref(), Some("{}"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_transcript_persist_failure_fails_the_run() {
    use std::os::unix::fs::PermissionsExt;

    let (faux, model) = registration();
    faux.set_responses(vec![text_message("answer")]);
    let temp = tempfile::tempdir().expect("temp dir");
    let session_dir = temp.path().join("sessions");
    std::fs::create_dir_all(&session_dir).expect("session dir");
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        session_dir: Some(session_dir.clone()),
        session_id: Some("child-persist-failure".to_string()),
        ..Default::default()
    });
    // 落盘目标不可写：文件已存在就锁文件，否则锁目录。
    let file = runtime.session_file().expect("session file");
    let file_path = std::path::PathBuf::from(&file);
    let target = if file_path.exists() {
        file_path
    } else {
        session_dir
    };
    let original = std::fs::metadata(&target).expect("metadata").permissions();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o400)).expect("chmod");
    let outcome = run_subagent(runtime, run_options(model, "hello"))
        .await
        .expect("run subagent");
    std::fs::set_permissions(&target, original).expect("restore");

    assert_eq!(
        outcome.terminal.terminal,
        SubagentTerminal::Failed,
        "{:?}",
        outcome.terminal
    );
    assert!(
        outcome
            .terminal
            .error
            .as_deref()
            .is_some_and(|error| error.contains("persist")),
        "{:?}",
        outcome.terminal
    );
}

/// 未使用的导入守卫：`SubagentTerminalState` 在断言失败时用于调试输出。
#[allow(dead_code)]
fn _terminal_type_anchor(state: SubagentTerminalState) -> SubagentTerminalState {
    state
}

fn git(cwd: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?} failed");
}

fn commit_fixture(cwd: &std::path::Path, message: &str) {
    git(
        cwd,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            message,
        ],
    );
}

#[tokio::test]
async fn isolated_work_records_committed_and_untracked_file_changes() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let cwd = harness.temp_dir.path();
        git(cwd, &["init", "-q"]);
        std::fs::write(cwd.join("seed.txt"), "seed\n").expect("seed");
        git(cwd, &["add", "seed.txt"]);
        commit_fixture(cwd, "initial snapshot");
        std::fs::write(cwd.join("parent-only.txt"), "parent\n").expect("parent change");

        let state = tempfile::tempdir().expect("isolation state");
        let id = "isolated-work-delta";
        let checkout = state.path().join("worktrees").join(id);
        let commit_checkout = checkout.clone();
        let FauxResponseStep::Message(done) = text_message("done") else {
            unreachable!();
        };
        harness.set_responses(vec![FauxResponseStep::message_factory(move |_| {
            let checkout = commit_checkout.clone();
            let done = done.clone();
            async move {
                std::fs::write(checkout.join("seed.txt"), "worker\n").expect("tracked edit");
                std::fs::write(checkout.join("worker.txt"), "new\n").expect("untracked edit");
                git(&checkout, &["add", "seed.txt"]);
                commit_fixture(&checkout, "worker change");
                done
            }
        })]);

        let store = Arc::new(MemoryWorkStore::new());
        let run = harness
            .session
            .spawn_subagent_with_work(
                general_purpose(),
                SubagentRuntimeOptions {
                    isolation: Some(IsolationMode::Worktree),
                    isolation_options: IsolationOptions {
                        id: Some(id.into()),
                        state_dir: Some(state.path().into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                "Edit the isolated checkout",
                None,
                WorkOptions::default().with_store(store.clone()),
            )
            .await
            .expect("isolated Work");

        assert_completed(&run.outcome).await;
        let isolation = run.outcome.isolation.as_ref().expect("isolation outcome");
        assert!(isolation.retained, "{isolation:?}");
        assert!(isolation.delta_error.is_none(), "{isolation:?}");
        let delta = isolation.delta.as_ref().expect("captured delta");
        assert_eq!(delta.changed_files, ["seed.txt", "worker.txt"]);
        assert!(delta.base_head.is_some());
        assert_eq!(
            std::fs::read_to_string(cwd.join("seed.txt")).unwrap(),
            "seed\n"
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("seed.txt")).unwrap(),
            "worker\n"
        );
        assert!(!cwd.join("worker.txt").exists());

        let records = store.records().await;
        let stored = &records[0].1;
        assert_eq!(
            stored.isolation.as_ref().unwrap().delta.as_ref(),
            Some(delta)
        );
        let wire = kiana_json::parse_native(&encode_work_result(stored)).expect("Work envelope");
        assert_eq!(
            wire["isolation"]["delta"]["changedFiles"],
            json!(["seed.txt", "worker.txt"])
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn isolated_run_preserves_the_checkout_when_delta_capture_fails() {
    let (faux, model) = registration();
    let temp = tempfile::tempdir().expect("fixture");
    let repo = temp.path().join("repo");
    std::fs::create_dir(&repo).expect("repo");
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("seed.txt"), "seed\n").expect("seed");
    git(&repo, &["add", "seed.txt"]);
    commit_fixture(&repo, "initial snapshot");

    let runtime = SubagentRuntime::prepare(
        general_purpose(),
        SubagentParentContext::new("parent", &repo, ToolPool::new(Vec::new())),
        SubagentRuntimeOptions {
            isolation: Some(IsolationMode::Worktree),
            ..Default::default()
        },
    )
    .expect("isolated runtime");
    let nested = runtime.isolated_workspace().unwrap().root().join("nested");
    let create_nested = nested.clone();
    let FauxResponseStep::Message(done) = text_message("done") else {
        unreachable!();
    };
    faux.set_responses(vec![FauxResponseStep::message_factory(move |_| {
        let nested = create_nested.clone();
        let done = done.clone();
        async move {
            std::fs::create_dir(&nested).expect("nested directory");
            git(&nested, &["init", "-q"]);
            done
        }
    })]);

    let outcome = run_subagent(Arc::new(runtime), run_options(model, "answer"))
        .await
        .expect("run subagent");
    assert_completed(&outcome).await;
    let isolation = outcome.isolation.expect("isolation outcome");
    assert!(isolation.retained, "{isolation:?}");
    assert!(isolation.delta.is_none(), "{isolation:?}");
    let error = isolation.delta_error.expect("delta capture error");
    assert!(error.contains("new nested repository"), "{error}");
    assert!(nested.join(".git").is_dir());
}

#[tokio::test]
async fn spawn_subagent_cleans_an_unchanged_isolated_workspace() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let cwd = harness.temp_dir.path().to_path_buf();
        // worktree 隔离要求 git 仓库至少有一个 commit。
        git(&cwd, &["init", "-q"]);
        std::fs::write(cwd.join("seed.txt"), "seed").expect("seed");
        git(&cwd, &["add", "-A"]);
        git(
            &cwd,
            &[
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        );
        harness.set_responses(vec![text_message("isolated done")]);

        let outcome = harness
            .session
            .spawn_named_subagent(
                "general-purpose",
                SubagentRuntimeOptions {
                    isolation: Some(IsolationMode::Worktree),
                    isolation_options: IsolationOptions::default(),
                    ..Default::default()
                },
                "say something",
                None,
            )
            .await
            .expect("spawn isolated subagent");
        assert_completed(&outcome).await;
        let isolation = outcome.isolation.as_ref().expect("isolation outcome");
        assert!(
            !isolation.retained,
            "a clean worktree must not be retained: {isolation:?}"
        );
        assert!(isolation.delta_error.is_none(), "{isolation:?}");
        let delta = isolation.delta.as_ref().expect("captured delta");
        assert!(delta.changed_files.is_empty(), "{delta:?}");

        // 无改动的隔离工作区在终态后被清理（Drop）。
        let worktrees = cwd.join(".kiana").join("subagents").join("worktrees");
        let leftover = std::fs::read_dir(&worktrees)
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(leftover, 0, "isolated worktree must be cleaned up");
        assert_eq!(
            std::fs::read_to_string(cwd.join("seed.txt")).expect("seed survives"),
            "seed"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn an_exhausted_yield_contract_fails_instead_of_falling_back_to_text() {
    let (faux, model) = registration();
    // 模型调用过 yield，但每次提交都不符合 schema 且重试次数已经用尽：这时不能
    // 静默改用 assistant 文本，否则宿主会以为结构化契约从未被尝试。
    faux.set_responses(vec![
        tool_call_message("yield", json!({"label": "summary", "value": 5})),
        text_message("final answer"),
    ]);
    let contract = YieldContract::new(json!({
        "type": "object",
        "required": ["summary"],
        "properties": {"summary": {"type": "string"}}
    }))
    .with_max_retries(0);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(contract),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert!(
        outcome
            .terminal
            .error
            .as_deref()
            .is_some_and(|error| error.contains("schema validation")),
        "exhausted yield must fail the run: {:?}",
        outcome.terminal
    );
}

#[tokio::test]
async fn run_subagent_itself_evaluates_acceptance_and_reports_isolation() {
    let (faux, model) = registration();
    faux.set_responses(vec![text_message("done")]);
    let probe = std::env::temp_dir()
        .join("kiana-runner-parent")
        .join("acceptance-probe.txt");
    std::fs::create_dir_all(probe.parent().expect("parent")).expect("probe dir");
    std::fs::write(&probe, b"ok").expect("probe file");

    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        acceptance_criteria: vec!["file:acceptance-probe.txt exists".to_string()],
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");
    assert_completed(&outcome).await;

    let acceptance = outcome
        .acceptance
        .as_ref()
        .expect("run_subagent must evaluate the runtime's acceptance criteria");
    assert_eq!(
        acceptance.status,
        kiana_session::acceptance::AcceptanceStatus::Passed,
        "{acceptance:?}"
    );
    assert!(outcome.isolation.is_none());
    let _ = std::fs::remove_file(&probe);
}

#[tokio::test]
async fn a_host_preset_terminal_aborts_the_model_loop() {
    let (faux, model) = registration();
    faux.set_responses(vec![text_message("must not be recorded")]);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions::default());
    // 宿主在运行开始前已经写终态（例如外部超时）：TurnStart 必须中止 agent，
    // 不能继续产生归属不明的消息。
    assert!(runtime.timeout(), "terminal must be unset before the run");
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");
    assert_eq!(
        outcome.terminal.terminal,
        SubagentTerminal::TimedOut,
        "{:?}",
        outcome.terminal
    );
}

#[tokio::test]
async fn a_pool_tool_named_yield_does_not_shadow_the_contract_tool() {
    let (faux, model) = registration();
    // 父工具池里同名的 `yield` 不能遮蔽契约装配器：agent loop 按第一个同名工具解析。
    faux.set_responses(vec![
        tool_call_message("yield", json!({"summary": "structured"})),
        text_message("prose fallback"),
    ]);
    let runtime = runtime_with_tools(
        SubagentRuntimeOptions {
            yield_contract: Some(YieldContract::new(json!({
                "type": "object",
                "required": ["summary"],
                "properties": {"summary": {"type": "string"}}
            }))),
            ..Default::default()
        },
        vec![echo_tool_named("yield")],
    );
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(
        outcome.output,
        Some(json!({"summary": "structured"})),
        "the contract yield tool must win over a same-named pool tool"
    );
}

#[tokio::test]
async fn retention_failure_is_reported_in_the_isolation_outcome() {
    let (faux, model) = registration();
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("seed.txt"), "seed").expect("seed");
    git(&repo, &["add", "-A"]);
    git(
        &repo,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );

    let state = temp.path().join("state");
    let parent = SubagentParentContext::new("parent", &repo, ToolPool::new(vec![echo_tool()]));
    let runtime = SubagentRuntime::prepare(
        general_purpose(),
        parent,
        SubagentRuntimeOptions {
            isolation: Some(IsolationMode::Worktree),
            isolation_options: IsolationOptions {
                state_dir: Some(state.clone()),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect("prepare");
    let workspace = runtime
        .isolated_workspace()
        .expect("isolated")
        .root()
        .to_path_buf();
    // 让工作区产生改动，终态时才会尝试 retain。
    std::fs::write(workspace.join("change.txt"), b"change").expect("dirty workspace");
    // 把 ownership 目录替换成普通文件：记录写入必然失败。
    std::fs::remove_dir_all(state.join("ownership")).expect("remove ownership dir");
    std::fs::write(state.join("ownership"), b"not a dir").expect("blocking file");

    faux.set_responses(vec![text_message("done")]);
    let outcome = run_subagent(Arc::new(runtime), run_options(model, "answer"))
        .await
        .expect("run subagent");
    let isolation = outcome.isolation.as_ref().expect("isolation outcome");
    assert!(!isolation.retained);
    assert!(
        isolation.retain_error.is_some(),
        "a changed workspace whose record could not be written must not look unchanged"
    );
}

#[tokio::test]
async fn an_exhausted_yield_without_required_fields_still_fails() {
    let (faux, model) = registration();
    // 契约没有 required 字段：空对象也能通过 finish()，但模型确实提交过非法
    // yield 且重试耗尽，必须判失败，而不是以 output={} 成功并丢掉正文。
    faux.set_responses(vec![
        tool_call_message("yield", json!({"label": "summary", "value": 5})),
        text_message("final answer"),
    ]);
    let contract = YieldContract::new(json!({
        "type": "object",
        "properties": {"summary": {"type": "string"}}
    }))
    .with_max_retries(0);
    let runtime = runtime_with_echo_tool(SubagentRuntimeOptions {
        yield_contract: Some(contract),
        ..Default::default()
    });
    let outcome = run_subagent(runtime, run_options(model, "answer"))
        .await
        .expect("run subagent");

    assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
    assert!(
        outcome
            .terminal
            .error
            .as_deref()
            .is_some_and(|error| error.contains("schema validation")),
        "exhausted yield must not complete with an empty object: {:?}",
        outcome.terminal
    );
    assert!(outcome.output.is_none());
}

#[tokio::test]
async fn task_reports_and_recreates_clean_isolation_on_continuation() {
    common::run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(kiana_session::continuity::ContinuityOptions {
                execution: false,
                checkpoints: false,
                ..kiana_session::continuity::ContinuityOptions::new(state.path())
            }),
            ..Default::default()
        })
        .await;
        let cwd = harness.temp_dir.path();
        git(cwd, &["init", "-q"]);
        std::fs::write(cwd.join("seed.txt"), "seed").unwrap();
        git(cwd, &["add", "seed.txt"]);
        git(
            cwd,
            &[
                "-c",
                "user.email=fixture@example.com",
                "-c",
                "user.name=fixture",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
            ],
        );
        let mut definition = general_purpose();
        definition.name = "isolated-fixture".into();
        definition.isolation = IsolationMode::Worktree;
        harness.session.set_cli_agent_definitions(vec![definition]);
        harness.set_responses(vec![text_message("first checkout")]);
        let result = harness.session.execute_tool_for_host("task", json!({
            "description": "check task isolation", "prompt": "Read the fixture",
            "subagent_type": "isolated-fixture", "acceptance_criteria": ["file:seed.txt exists"],
            "resumable": true
        }), None).await.unwrap();
        assert_eq!(result.details["status"], "success", "{:?}", result.details);
        let initial = &result.details["isolation"];
        assert_eq!(initial["backend"], "git-worktree");
        assert_eq!(initial["retained"], false);
        let initial_path = initial["path"].as_str().unwrap();
        assert_ne!(std::path::Path::new(initial_path), cwd);
        assert!(!std::path::Path::new(initial_path).exists());

        harness.set_responses(vec![text_message("second checkout")]);
        let continued = harness.session.execute_tool_for_host("task_resume", json!({
            "work_id": result.details["workId"], "run_id": result.details["runId"], "generation": 1,
            "prompt": "Read it again"
        }), None).await.unwrap();
        assert_eq!(
            continued.details["status"], "success",
            "{:?}",
            continued.details
        );
        assert_eq!(continued.details["isolation"]["backend"], "git-worktree");
        assert_eq!(continued.details["isolation"]["retained"], false);
        let continued_path = continued.details["isolation"]["path"].as_str().unwrap();
        assert_ne!(continued_path, initial_path);
        assert!(!std::path::Path::new(continued_path).exists());
        assert_eq!(continued.details["generation"], 2);
        harness.cleanup();
    })
    .await;
}

#[test]
fn default_max_turns_is_thirty() {
    let runtime = runtime_with_tools(SubagentRuntimeOptions::default(), vec![echo_tool()]);
    assert_eq!(runtime.max_turns(), Some(30));
}

struct NoteExecute {
    inbox: Arc<FollowUpInbox>,
}

impl AgentToolExecute for NoteExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            self.inbox
                .push("请在回答里提到：边界情况已覆盖".to_string(), 1);
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: format!("noted: {params}"),
                    text_signature: None,
                })],
                details: params,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn follow_up_tool(inbox: Arc<FollowUpInbox>) -> AgentTool {
    AgentTool {
        name: "note".to_string(),
        label: "Note".to_string(),
        description: "record a follow-up requirement".to_string(),
        parameters: json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(NoteExecute { inbox }),
    }
}

#[tokio::test]
async fn runner_delivers_follow_up_at_the_next_turn_boundary() {
    let (faux, model) = registration();
    let request_texts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let inbox = Arc::new(FollowUpInbox::new());
    let follow_up_text = "请在回答里提到：边界情况已覆盖";

    let captured = Arc::clone(&request_texts);
    let first = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        let arguments: JsonObject =
            serde_json::from_value(json!({"text": "first"})).expect("object");
        std::future::ready(faux_assistant_message(
            faux_tool_call("note", arguments),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        ))
    });
    let captured = Arc::clone(&request_texts);
    let second = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        std::future::ready(faux_assistant_message("done", Default::default()))
    });
    faux.set_responses(vec![first, second]);

    let runtime = runtime_with_tools(
        SubagentRuntimeOptions {
            follow_up: Some(Arc::clone(&inbox)),
            ..Default::default()
        },
        vec![follow_up_tool(Arc::clone(&inbox))],
    );
    let outcome = run_subagent(runtime, run_options(model, "do the task"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    assert_eq!(outcome.receipts.len(), 1, "{:?}", outcome.receipts);
    let texts = request_texts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        !texts[0].contains(follow_up_text),
        "follow-up must not be in the request before the tool ran: {texts:?}"
    );
    assert!(
        texts[1].contains(follow_up_text),
        "follow-up must reach the next turn boundary: {texts:?}"
    );
    assert!(
        outcome
            .messages
            .iter()
            .any(|message| message
                .as_standard()
                .is_some_and(|message| common::json_text(message)
                    .unwrap_or_default()
                    .contains(follow_up_text))),
        "follow-up message missing from transcript: {:?}",
        outcome.messages
    );
    assert!(
        inbox.drain().is_empty(),
        "inbox must be drained exactly once"
    );
}

#[tokio::test]
async fn follow_up_after_the_final_answer_runs_another_turn() {
    let (faux, model) = registration();
    let request_texts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let inbox = Arc::new(FollowUpInbox::new());
    let follow_up_text = "请在回答里提到：最后一步之后到达";

    let captured = Arc::clone(&request_texts);
    let inbox_for_step = Arc::clone(&inbox);
    let first = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        inbox_for_step.push(follow_up_text.to_string(), 1);
        std::future::ready(faux_assistant_message("first answer", Default::default()))
    });
    let captured = Arc::clone(&request_texts);
    let second = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        std::future::ready(faux_assistant_message("done", Default::default()))
    });
    faux.set_responses(vec![first, second]);

    let runtime = runtime_with_tools(
        SubagentRuntimeOptions {
            follow_up: Some(Arc::clone(&inbox)),
            ..Default::default()
        },
        vec![echo_tool()],
    );
    let outcome = run_subagent(runtime, run_options(model, "do the task"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    let texts = request_texts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[1].contains(follow_up_text), "{texts:?}");
    assert!(inbox.drain().is_empty());
}

#[tokio::test]
async fn follow_ups_arriving_together_keep_their_order() {
    let (faux, model) = registration();
    let request_texts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let inbox = Arc::new(FollowUpInbox::new());

    let captured = Arc::clone(&request_texts);
    let inbox_for_step = Arc::clone(&inbox);
    let first = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        inbox_for_step.push("第一条追加要求".to_string(), 1);
        inbox_for_step.push("第二条追加要求".to_string(), 2);
        std::future::ready(faux_assistant_message("first answer", Default::default()))
    });
    let captured = Arc::clone(&request_texts);
    let second = FauxResponseStep::message_factory(move |input| {
        captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(common::json_text(&input.context).unwrap_or_default());
        std::future::ready(faux_assistant_message("done", Default::default()))
    });
    faux.set_responses(vec![first, second]);

    let runtime = runtime_with_tools(
        SubagentRuntimeOptions {
            follow_up: Some(Arc::clone(&inbox)),
            ..Default::default()
        },
        vec![echo_tool()],
    );
    let outcome = run_subagent(runtime, run_options(model, "do the task"))
        .await
        .expect("run subagent");

    assert_completed(&outcome).await;
    let texts = request_texts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(texts.len(), 2, "{texts:?}");
    let first_at = texts[1].find("第一条追加要求").expect("first follow-up");
    let second_at = texts[1].find("第二条追加要求").expect("second follow-up");
    assert!(first_at < second_at, "{texts:?}");
    assert!(inbox.drain().is_empty());
}
