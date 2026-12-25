#![cfg(unix)]

use crate::common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run, settings_from_json};
use kiana_agent_core::types::{
    AgentMessage, AgentTool, AgentToolError, AgentToolExecute, AgentToolResult,
    AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, FauxToolCallOptions, faux_assistant_message,
    faux_tool_call_with,
};
use kiana_ai::types::{
    AssistantContentBlock, Message, StopReason, TextContent, TextKind, ToolResultMessage,
    UserContentBlock,
};
use kiana_policy::hooks::{DEFAULT_MAX_DENIES_PER_TURN, HookAuditOutcome, HookError, HookEvent};
use kiana_policy::{PermissionRule, RuleDecision};
use kiana_session::agent_definition::{AgentDefinition, builtin_agent_definitions};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::approval_broker::{ApprovalBinding, args_digest, fold_executions};
use kiana_session::subagent::{SubagentError, SubagentRuntime, SubagentRuntimeOptions};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const RECORD_INPUT: &str = "cat >> hooks.jsonl";
const PRE_COMMAND: &str =
    "cat >> hooks.jsonl; if test -f pre-output.json; then cat pre-output.json; fi";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum ProbeBehavior {
    Echo,
    ErrorResult,
    ExecutorError,
    Nested,
}

struct Probe {
    calls: Arc<AtomicUsize>,
    behavior: ProbeBehavior,
}

impl AgentToolExecute for Probe {
    fn execute<'a>(
        &'a self,
        _id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (text, is_error) = match self.behavior {
                ProbeBehavior::Echo => {
                    let command = params["command"].as_str().unwrap_or("ok");
                    (command.strip_prefix("echo ").unwrap_or(command), false)
                }
                ProbeBehavior::ErrorResult => ("returned tool failure", true),
                ProbeBehavior::ExecutorError => {
                    return Err(AgentToolError {
                        message: "executor failed".to_owned(),
                        name: None,
                        stack: None,
                    });
                }
                ProbeBehavior::Nested => {
                    let scope =
                        kiana_extensions::current_nested_tool_scope().expect("nested scope");
                    return scope
                        .dispatcher
                        .execute("inner-call", "inner_probe", params, signal, None)
                        .await;
                }
            };
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: text.to_owned(),
                    text_signature: None,
                })],
                details: Value::Null,
                structured_content: None,
                usage: None,
                is_error: is_error.then_some(true),
                terminate: None,
            })
        })
    }
}

fn probe(name: &str, calls: &Arc<AtomicUsize>, behavior: ProbeBehavior) -> AgentTool {
    AgentTool {
        name: name.to_owned(),
        label: name.to_owned(),
        description: name.to_owned(),
        parameters: json!({"type": "object", "additionalProperties": true}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(Probe {
            calls: Arc::clone(calls),
            behavior,
        }),
    }
}

fn command_hook(matcher: &str, command: &str) -> Value {
    json!([{"matcher": matcher, "hooks": [{"type": "command", "command": command}]}])
}

fn hook_settings(matcher: &str) -> Value {
    json!({
        "PreToolUse": command_hook(matcher, PRE_COMMAND),
        "PostToolUse": command_hook(matcher, RECORD_INPUT),
        "PostToolUseFailure": command_hook(matcher, RECORD_INPUT),
    })
}

async fn fixture(hooks: Value) -> (Harness, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tools = vec![
        probe("probe", &calls, ProbeBehavior::Echo),
        probe("inner_probe", &calls, ProbeBehavior::Echo),
        probe("nested_probe", &calls, ProbeBehavior::Nested),
        probe("failed_probe", &calls, ProbeBehavior::ErrorResult),
        probe("error_probe", &calls, ProbeBehavior::ExecutorError),
    ];
    let harness = create_harness(HarnessOptions {
        provider: Some(format!("faux-hooks-{}", uuid::Uuid::new_v4())),
        settings: Some(settings_from_json(json!({"hooks": hooks}))),
        initial_active_tool_names: Some(tools.iter().map(|tool| tool.name.clone()).collect()),
        tools: Some(tools),
        ..Default::default()
    })
    .await;
    (harness, calls)
}

fn definition() -> AgentDefinition {
    let mut definition = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("general-purpose");
    definition.name = "general".to_owned();
    definition
}

fn child(harness: &Harness) -> SubagentRuntime {
    harness
        .session
        .prepare_subagent(definition(), SubagentRuntimeOptions::default())
        .unwrap()
}

fn inputs(harness: &Harness) -> Vec<Value> {
    std::fs::read_to_string(harness.temp_dir.path().join("hooks.jsonl"))
        .expect("hook stdin log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("hook stdin JSON"))
        .collect()
}

fn write_hook_output(harness: &Harness, decision: &str, reason: &str, updated: Option<Value>) {
    let mut output = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        },
    });
    if let Some(updated) = updated {
        output["hookSpecificOutput"]["updatedInput"] = updated;
    }
    std::fs::write(
        harness.temp_dir.path().join("pre-output.json"),
        kiana_json::stringify(&output),
    )
    .expect("hook output");
}

fn assert_events(harness: &Harness, expected: &[(HookEvent, &str)]) {
    let inputs = inputs(harness);
    assert_eq!(inputs.len(), expected.len(), "{inputs:?}");
    for (input, (event, id)) in inputs.iter().zip(expected) {
        assert_eq!(input["hook_event_name"], event.as_str(), "{input:?}");
        assert_eq!(input["tool_use_id"], *id);
    }
    assert_eq!(
        harness
            .session
            .hook_audit_records()
            .iter()
            .map(|record| record.event)
            .collect::<Vec<_>>(),
        expected.iter().map(|(event, _)| *event).collect::<Vec<_>>(),
    );
}

fn model_call(id: &str, tool: &str) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(faux_tool_call_with(
        tool,
        Default::default(),
        FauxToolCallOptions {
            id: Some(id.to_owned()),
        },
    ))
}

fn tool_response(calls: Vec<AssistantContentBlock>) -> FauxResponseStep {
    faux_assistant_message(
        calls,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

async fn run_child_model(harness: &Harness, id: &str) -> ToolResultMessage {
    harness.set_responses(vec![
        tool_response(vec![model_call(id, "probe")]),
        faux_assistant_message("done", Default::default()).into(),
    ]);
    let outcome = harness
        .session
        .spawn_subagent(
            definition(),
            SubagentRuntimeOptions::default(),
            "Run the probe",
            None,
        )
        .await
        .expect("child run");
    outcome
        .messages
        .into_iter()
        .find_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .expect("model tool result")
}

#[tokio::test]
async fn subagent_hook_input_carries_agent_identity() {
    run(async {
        let (harness, _) = fixture(hook_settings("probe")).await;
        let result = run_child_model(&harness, "sub_call_1").await;
        assert!(!result.is_error, "{result:?}");
        assert_events(&harness, &[
            (HookEvent::PreToolUse, "sub_call_1"),
            (HookEvent::PostToolUse, "sub_call_1"),
        ]);
        let inputs = inputs(&harness);
        let parent_id = harness.session.session_id();
        let permission_mode = harness.session.permission_mode().unwrap().as_str();
        let agent_id = inputs[0]["agent_id"].as_str().expect("agent id");
        assert!(!agent_id.is_empty());
        assert_ne!(agent_id, parent_id);
        for input in &inputs {
            assert_eq!(input["session_id"], parent_id);
            assert_eq!(input["agent_id"], agent_id);
            assert_eq!(input["agent_type"], "general");
            assert_eq!(input["cwd"], harness.temp_dir.path().to_str().unwrap());
            assert_eq!(input["permission_mode"], permission_mode);
        }
        assert!(!harness.session.messages().iter().any(|message| {
            matches!(message, AgentMessage::Standard(Message::ToolResult(result)) if result.tool_call_id == "sub_call_1")
        }));
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn subagent_tool_calls_emit_pre_and_post() {
    run(async {
        let (harness, calls) = fixture(hook_settings("probe")).await;
        assert!(!run_child_model(&harness, "probe-call").await.is_error);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_events(
            &harness,
            &[
                (HookEvent::PreToolUse, "probe-call"),
                (HookEvent::PostToolUse, "probe-call"),
            ],
        );
        assert_eq!(
            inputs(&harness)[1]["tool_response"]["content"][0]["text"],
            "ok"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn subagent_tool_failure_emits_post_tool_use_failure() {
    run(async {
        let (harness, calls) = fixture(hook_settings("failed_probe|error_probe")).await;
        let runtime = child(&harness);
        let result = runtime
            .dispatch_tool("failed-result", "failed_probe", json!({}))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        let error = runtime
            .dispatch_tool("failed-executor", "error_probe", json!({}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("executor failed"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_events(
            &harness,
            &[
                (HookEvent::PreToolUse, "failed-result"),
                (HookEvent::PostToolUseFailure, "failed-result"),
                (HookEvent::PreToolUse, "failed-executor"),
                (HookEvent::PostToolUseFailure, "failed-executor"),
            ],
        );
        let inputs = inputs(&harness);
        for (index, text) in [(1, "returned tool failure"), (3, "executor failed")] {
            assert!(
                inputs[index]["tool_response"]
                    .as_str()
                    .unwrap()
                    .contains(text)
            );
            assert!(inputs[index]["error"].as_str().unwrap().contains(text));
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn nested_scope_tool_emits_pre_and_post() {
    run(async {
        let (harness, calls) = fixture(hook_settings("^(probe|failed_probe|inner_probe)$")).await;
        let runtime = child(&harness);
        for (id, tool) in [
            ("a", "probe"),
            ("b", "failed_probe"),
            ("outer-call", "nested_probe"),
        ] {
            runtime.dispatch_tool(id, tool, json!({})).await.unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_events(
            &harness,
            &[
                (HookEvent::PreToolUse, "a"),
                (HookEvent::PostToolUse, "a"),
                (HookEvent::PreToolUse, "b"),
                (HookEvent::PostToolUseFailure, "b"),
                (HookEvent::PreToolUse, "inner-call"),
                (HookEvent::PostToolUse, "inner-call"),
            ],
        );
        let inputs = inputs(&harness);
        assert_eq!(inputs[3]["tool_response"], "returned tool failure");
        assert_eq!(inputs[4]["agent_id"], inputs[0]["agent_id"]);
        assert_eq!(inputs[5]["agent_id"], inputs[0]["agent_id"]);
        assert_eq!(inputs[4]["agent_type"], "general");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn subagent_pre_tool_use_deny_blocks_before_permission() {
    run(async {
        let (harness, calls) = fixture(hook_settings("probe")).await;
        harness.session.set_permission_rules(vec![
            PermissionRule::tool("probe", RuleDecision::Deny).with_reason("policy denial"),
        ]);
        write_hook_output(&harness, "deny", "blocked by the child hook", None);

        let result = run_child_model(&harness, "denied-call").await;
        assert!(result.is_error, "{result:?}");
        let text = kiana_json::stringify(&serde_json::to_value(&result.content).unwrap());
        assert!(text.contains("blocked by the child hook"), "{text}");
        assert!(!text.contains("policy denial"), "{text}");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_events(
            &harness,
            &[
                (HookEvent::PreToolUse, "denied-call"),
                (HookEvent::PostToolUseFailure, "denied-call"),
            ],
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn subagent_updated_input_reaches_tool() {
    run(async {
        let (harness, calls) = fixture(hook_settings("probe")).await;
        write_hook_output(&harness, "allow", "", Some(json!({"command": "echo b"})));
        child(&harness)
            .dispatch_tool("rewrite-call", "probe", json!({"command": "echo a"}))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let recorded = inputs(&harness);
        assert_eq!(recorded[0]["tool_input"]["command"], "echo a");
        assert_eq!(recorded[1]["tool_input"]["command"], "echo b");
        assert_eq!(recorded[1]["tool_response"]["content"][0]["text"], "b");
        harness.cleanup();

        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({"hooks": hook_settings("bash")}))),
            initial_active_tool_names: Some(vec!["bash".to_owned()]),
            ..Default::default()
        })
        .await;
        harness.session.set_permission_rules(vec![
            PermissionRule::command(vec!["echo".into(), "b".into()], RuleDecision::Deny)
                .with_reason("rewritten command denied"),
            PermissionRule::command(vec!["echo".into(), "a".into()], RuleDecision::Allow),
        ]);
        write_hook_output(&harness, "allow", "", Some(json!({"command": "echo b"})));
        let error = child(&harness)
            .dispatch_tool("denied-rewrite", "bash", json!({"command": "echo a"}))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("rewritten command denied"),
            "{error}"
        );
        assert_eq!(inputs(&harness)[1]["tool_input"]["command"], "echo b");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn subagent_pre_tool_use_ask_uses_broker() {
    run(async {
        let mut hooks = hook_settings("probe|inner_probe");
        hooks["PermissionRequest"] = command_hook("probe|inner_probe", RECORD_INPUT);
        let (harness, calls) = fixture(hooks).await;
        let args = json!({"command": "approved"});
        write_hook_output(
            &harness,
            "ask",
            "review child parameters",
            Some(args.clone()),
        );
        let runtime = harness
            .session
            .prepare_subagent(
                definition(),
                SubagentRuntimeOptions {
                    approval_broker: Some(harness.session.approval_broker()),
                    approval_binding: Some(ApprovalBinding {
                        work_uid: None,
                        work_id: 1,
                        run_id: "test-run".into(),
                        profile_hash: None,
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        for (outer_id, tool, approved_id, approved_tool, execution_count) in [
            ("ask-call", "probe", "ask-call", "probe", 0),
            ("outer-ask", "nested_probe", "inner-call", "inner_probe", 2),
        ] {
            let dispatch = runtime.dispatch_tool(outer_id, tool, json!({"command": "original"}));
            let approve = async {
                let record = loop {
                    let pending = harness.session.pending_approvals(false).await;
                    if let Some(view) = pending.first() {
                        assert_eq!(pending.len(), 1);
                        break view.record.clone();
                    }
                    tokio::task::yield_now().await;
                };
                assert_eq!(record.tool_call_id, approved_id);
                assert_eq!(record.tool, approved_tool);
                assert_eq!(record.args_digest, args_digest(&args));
                assert_eq!(calls.load(Ordering::SeqCst), execution_count);
                let recorded = inputs(&harness);
                let approval_input = recorded.last().unwrap();
                assert_eq!(approval_input["hook_event_name"], "PermissionRequest");
                assert_eq!(approval_input["tool_input"], args);
                harness
                    .session
                    .approve_work(&record.approval_id)
                    .await
                    .unwrap();
            };
            let (result, ()) =
                tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(dispatch, approve) })
                    .await
                    .unwrap();
            let result = result.unwrap();
            assert_eq!(result.is_error, None);
            assert!(matches!(&result.content[..], [UserContentBlock::Text(text)] if text.text == "approved"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(harness.session.pending_approvals(true).await.len(), 2);
        let execution_facts =
            fold_executions(&harness.session.session_manager().get_branch(None));
        assert_eq!(execution_facts.len(), 2);
        assert!(execution_facts.values().all(|facts| facts.dispatched && facts.result_recorded));
        assert_events(
            &harness,
            &[
                (HookEvent::PreToolUse, "ask-call"),
                (HookEvent::PermissionRequest, "ask-call"),
                (HookEvent::PostToolUse, "ask-call"),
                (HookEvent::PreToolUse, "inner-call"),
                (HookEvent::PermissionRequest, "inner-call"),
                (HookEvent::PostToolUse, "inner-call"),
            ],
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn subagent_pre_tool_use_ask_without_broker_is_denied() {
    run(async {
        let (harness, calls) = fixture(hook_settings("probe")).await;
        write_hook_output(&harness, "ask", "review child parameters", None);
        let result = run_child_model(&harness, "headless-ask").await;
        assert!(result.is_error, "{result:?}");
        let text = kiana_json::stringify(&serde_json::to_value(&result.content).unwrap());
        assert!(
            text.contains("requires approval") && text.contains("review child parameters"),
            "{text}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(harness.session.pending_approvals(true).await.is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn deny_cap_is_shared_across_subagent_boundary() {
    run(async {
        let (harness, calls) = fixture(hook_settings("probe")).await;
        write_hook_output(&harness, "deny", "shared deny", None);
        assert_eq!(DEFAULT_MAX_DENIES_PER_TURN, 8);
        harness.set_responses(vec![
            tool_response(
                (1..8)
                    .map(|i| model_call(&format!("parent-{i}"), "probe"))
                    .collect(),
            ),
            faux_assistant_message("done", Default::default()).into(),
        ]);
        harness
            .session
            .prompt("Use seven probes".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        let child = child(&harness);
        let eighth = child
            .dispatch_tool("eighth", "probe", json!({}))
            .await
            .unwrap_err();
        assert!(
            eighth.to_string().contains("shared deny")
                && !eighth.to_string().contains("requires approval"),
            "{eighth}"
        );
        let ninth = child
            .dispatch_tool("ninth", "probe", json!({}))
            .await
            .unwrap_err();
        assert!(ninth.to_string().contains("requires approval"), "{ninth}");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let pre_records: Vec<_> = harness
            .session
            .hook_audit_records()
            .into_iter()
            .filter(|record| record.event == HookEvent::PreToolUse)
            .collect();
        assert_eq!(pre_records.len(), 9);
        assert!(
            pre_records[..8]
                .iter()
                .all(|record| record.warnings.is_empty())
        );
        assert!(
            pre_records[8]
                .warnings
                .iter()
                .any(|warning| warning.contains("per-turn deny cap (8)"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn hook_depth_includes_subagent_depth() {
    use kiana_policy::hooks::HOOK_DEPTH_ENV;
    const WORKER: &str = "KIANA_TEST_SUBAGENT_HOOK_DEPTH";
    if let Ok(depth) = std::env::var(WORKER) {
        run(async {
            let (harness, calls) = fixture(json!({
                "PreToolUse": command_hook("probe", "cat >/dev/null; printf '%s' \"$KIANA_HOOK_DEPTH\" > observed-depth"),
            })).await;
            let runtime = child(&harness);
            let result = runtime.dispatch_tool("depth-call", "probe", json!({})).await;
            if depth == "4" {
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(std::fs::read_to_string(harness.temp_dir.path().join("observed-depth")).unwrap(), "5");
                assert_eq!(calls.load(Ordering::SeqCst), 1);
            } else {
                assert!(matches!(result, Err(SubagentError::Hook(HookError::RecursionLimit { depth: 6, limit: 5 }))), "{result:?}");
                assert_eq!(calls.load(Ordering::SeqCst), 0);
                assert!(!harness.temp_dir.path().join("observed-depth").exists());
                assert!(harness.events.lock().unwrap().iter().any(|event| matches!(
                    event,
                    AgentSessionEvent::HookNotification { message, level, hook_event }
                        if hook_event == "PreToolUse" && level == "warning" && message.contains("depth 6")
                )));
            }
            harness.cleanup();
        }).await;
        return;
    }
    // 独立进程继承 hook 深度，避免修改并行测试的全局环境。
    for depth in ["4", "6"] {
        let output = tokio::time::timeout(
            TEST_TIMEOUT,
            tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    test_name!("hook_depth_includes_subagent_depth"),
                    "--nocapture",
                ])
                .env(WORKER, depth)
                .env(HOOK_DEPTH_ENV, depth)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            output.status.success(),
            "depth {depth}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

async fn wait_for_file(path: &Path) {
    tokio::time::timeout(TEST_TIMEOUT, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn once_hook_runs_once_across_subagents() {
    run(async {
        let (harness, calls) = fixture(json!({
            "PreToolUse": [{"matcher": "probe", "hooks": [
                {
                    "type": "command",
                    "command": "cat >> once.jsonl; touch once-started; while ! test -f release-once; do sleep 0.05; done",
                    "once": true,
                },
                {"type": "command", "command": RECORD_INPUT},
            ]}],
        })).await;
        harness.set_responses(vec![
            tool_response(vec![model_call("parent-first", "probe")]),
            tool_response(vec![model_call("parent-second", "probe")]),
            faux_assistant_message("done", Default::default()).into(),
        ]);
        let parent = Box::pin(harness.session.prompt("Run two probes".to_owned(), PromptOptions::default()));
        let children = Box::pin(async {
            wait_for_file(&harness.temp_dir.path().join("once-started")).await;
            let first = child(&harness);
            let second = child(&harness);
            let mut first_call = Box::pin(first.dispatch_tool("child-first", "probe", json!({})));
            let mut second_call = Box::pin(second.dispatch_tool("child-second", "probe", json!({})));
            // 父会话的 once hook 仍在运行时，两个子代理都必须等待同一把锁。
            let wait = Duration::from_millis(50);
            let (first_wait, second_wait) = tokio::join!(
                tokio::time::timeout(wait, &mut first_call),
                tokio::time::timeout(wait, &mut second_call),
            );
            assert!(first_wait.is_err() && second_wait.is_err());
            std::fs::write(harness.temp_dir.path().join("release-once"), "").unwrap();
            let (first_result, second_result) = tokio::join!(first_call, second_call);
            first_result.unwrap();
            second_result.unwrap();
        });
        let (parent_result, ()) = tokio::time::timeout(TEST_TIMEOUT, async {
            tokio::join!(parent, children)
        }).await.unwrap();
        parent_result.unwrap();

        let all_inputs = inputs(&harness);
        let mut ids: Vec<_> = all_inputs.iter().map(|input| input["tool_use_id"].as_str().unwrap()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["child-first", "child-second", "parent-first", "parent-second"]);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let once_log = std::fs::read_to_string(harness.temp_dir.path().join("once.jsonl")).unwrap();
        let once_inputs: Vec<_> = once_log.lines().map(|line| kiana_json::parse(line).unwrap()).collect();
        assert_eq!(once_inputs.len(), 1);
        assert_eq!(once_inputs[0]["tool_use_id"], "parent-first");
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn subagent_hook_wait_can_be_cancelled_while_parent_holds_lock() {
    run(async {
        let (harness, calls) = fixture(json!({
            "PreToolUse": command_hook("probe", "cat > hook-input.json; touch hook-started; while ! test -f release-hook; do sleep 0.05; done"),
        })).await;
        harness.set_responses(vec![
            tool_response(vec![model_call("parent-blocking", "probe")]),
            faux_assistant_message("done", Default::default()).into(),
        ]);
        let parent = Box::pin(harness.session.prompt("Run the parent tool".to_owned(), PromptOptions::default()));
        let exercise_child = Box::pin(async {
            wait_for_file(&harness.temp_dir.path().join("hook-started")).await;
            let runtime = child(&harness);
            let token = CancellationToken::new();
            let call = runtime.dispatch_tool_with("child-waiting", "probe", json!({}), Some(&token), None);
            tokio::pin!(call);
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut call).await.is_err());
            token.cancel();
            let error = tokio::time::timeout(TEST_TIMEOUT, &mut call).await.unwrap().unwrap_err();
            assert!(error.to_string().contains("cancelled"), "{error}");
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            std::fs::write(harness.temp_dir.path().join("release-hook"), "").unwrap();
        });
        let (parent, ()) = tokio::time::timeout(TEST_TIMEOUT, async { tokio::join!(parent, exercise_child) }).await.unwrap();
        parent.unwrap();
        child(&harness).dispatch_tool("after-cancel", "probe", json!({})).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn timed_out_subagent_hook_releases_lock() {
    run(async {
        let (harness, calls) = fixture(json!({
            "PreToolUse": [{"matcher": "probe", "hooks": [{
                "type": "command", "command": "cat > hook-input.json; sleep 30", "timeout": 0.1,
            }]}],
            "PostToolUse": command_hook("probe", RECORD_INPUT),
        }))
        .await;
        tokio::time::timeout(
            TEST_TIMEOUT,
            child(&harness).dispatch_tool("timed-out", "probe", json!({})),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            harness.session.hook_audit_records()[0].outcome,
            HookAuditOutcome::Timeout
        );
        assert_eq!(inputs(&harness)[0]["hook_event_name"], "PostToolUse");
        assert_eq!(inputs(&harness)[0]["tool_use_id"], "timed-out");
        harness.cleanup();
    })
    .await;
}
