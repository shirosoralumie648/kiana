//! #257 会话层中断恢复：冷打开零写入、四态步骤核对、防重做守卫、`.partial` 片段与三条恢复路径。

use crate::common;
use crate::session_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, DoneReason, ErrorReason, Message,
    StopReason, ToolCall, ToolCallKind, Usage, UsageCost, UserContent, UserContentBlock,
    UserMessage, UserRole,
};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    ExternalPermissionFuture, ExternalPermissionHandler, InterruptedState,
    interrupted_continuation_prompt,
};
use kiana_session::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind,
    ApprovalDecisionRecord, ApprovalRecord, decision_data, request_data,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const APPROVAL_WAIT: &str = "kiana.approval-wait";
const TOOL_DISPATCH: &str = "kiana.tool-dispatch";
const DISMISSED: &str = "kiana.interruption-dismissed";
const RESTART_DRAFT: &str = "kiana.interruption-restart";
const AUTO_CONTINUE: &str = "kiana.interruption-auto";
const RECOVERY_EXPIRY: &str = "kiana.approval.recovery_expiry";

fn usage() -> Usage {
    Usage {
        input: 1,
        output: 1,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens: 2,
        cost: UsageCost::default(),
        cache_read_evidence: None,
        web_search_requests: 0,
    }
}

fn user(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp: kiana_session::approval_broker::now_ms() as i64,
    }))
}

fn assistant_blocks(blocks: Vec<AssistantContentBlock>, reason: StopReason) -> AgentMessage {
    AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: blocks,
        api: "anthropic-messages".to_string(),
        provider: "anthropic".to_string(),
        model: "test".to_string(),
        usage: usage(),
        stop_reason: reason,
        timestamp: 2,
        ..Default::default()
    }))
}

fn tool_call(id: &str, name: &str, arguments: Value) -> AssistantContentBlock {
    AssistantContentBlock::ToolCall(tool_call_value(id, name, arguments))
}

fn tool_call_value(id: &str, name: &str, args: Value) -> ToolCall {
    ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: id.to_string(),
        name: name.to_string(),
        arguments: args
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect(),
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    }
}

fn tool_result(id: &str, name: &str, text: &str, is_error: bool, executed: bool) -> AgentMessage {
    AgentMessage::Standard(Message::ToolResult(kiana_ai::types::ToolResultMessage {
        role: kiana_ai::types::ToolResultRole::ToolResult,
        tool_call_id: id.to_string(),
        tool_name: name.to_string(),
        content: vec![UserContentBlock::Text(kiana_ai::types::TextContent {
            kind_text: kiana_ai::types::TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error,
        timestamp: 3,
        duration_ms: executed.then_some(5.0),
    }))
}

fn disk_manager(cwd: &Path) -> SessionManager {
    let dir = cwd.join("sessions");
    fs::create_dir_all(&dir).unwrap();
    SessionManager::create(&cwd.to_string_lossy(), Some(&dir.to_string_lossy()), None).unwrap()
}

fn jsonl_path(manager: &SessionManager) -> PathBuf {
    PathBuf::from(manager.get_session_file().unwrap())
}

fn open_at(path: &Path) -> SessionManager {
    SessionManager::open(&path.to_string_lossy(), None, None).unwrap()
}

fn push_approval_request(
    manager: &mut SessionManager,
    approval_id: &str,
    call_id: &str,
    expires_at_ms: u64,
) {
    let record = ApprovalRecord {
        approval_id: approval_id.into(),
        work_uid: None,
        work_id: 0,
        run_id: "run-1".into(),
        tool_call_id: call_id.into(),
        tool: "write".into(),
        prompt: "write file".into(),
        reason: "test".into(),
        args_digest: "digest".into(),
        resource_scope: json!({}),
        created_at_ms: 1_000,
        expires_at_ms,
        policy_version: 1,
        profile_hash: None,
        permission_mode: "default".into(),
    };
    let mut data = request_data(&record);
    // JSONL 走 JS 数字语义：u64::MAX 落盘后变浮点导致 u64 反序列化失败，夹到安全整数内。
    let expires = record.expires_at_ms.min(9_007_199_254_740_991);
    data["expiresAtMs"] = json!(expires);
    manager
        .append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(data))
        .unwrap();
}

fn push_approval_decision(
    manager: &mut SessionManager,
    approval_id: &str,
    kind: ApprovalDecisionKind,
) {
    let record = ApprovalDecisionRecord {
        approval_id: approval_id.into(),
        decision: kind,
        decided_by: "user".into(),
        decided_at_ms: 2_000,
        reason: None,
    };
    manager
        .append_custom_entry(APPROVAL_DECISION_CUSTOM_TYPE, Some(decision_data(&record)))
        .unwrap();
}

fn push_wait(manager: &mut SessionManager, call_id: &str, phase: &str) {
    manager
        .append_custom_entry(
            APPROVAL_WAIT,
            Some(json!({"toolCallId": call_id, "phase": phase})),
        )
        .unwrap();
}

fn push_dispatch(manager: &mut SessionManager, call_id: &str) {
    manager
        .append_custom_entry(TOOL_DISPATCH, Some(json!({"toolCallId": call_id})))
        .unwrap();
}

struct SeedInterrupted {
    file: PathBuf,
    call_ids: Vec<&'static str>,
}

/// 造一条含四种工具状态的中断任务分支（自定义标记紧跟对应工具调用的 assistant 消息）。
/// 故意不写 `thinking_level_change`，验证缺元数据时冷打开也不补写。
fn seed_four_state_task(cwd: &Path) -> SeedInterrupted {
    let mut manager = disk_manager(cwd);
    let file = jsonl_path(&manager);
    manager.append_message(user("整理发布材料")).unwrap();
    manager
        .append_message(assistant_blocks(
            vec![
                tool_call(
                    "call_c",
                    "write",
                    json!({"path": "done.txt", "content": "hi"}),
                ),
                tool_call("call_f", "bash", json!({"command": "false"})),
                tool_call("call_n", "bash", json!({"command": "rm -rf build"})),
                tool_call(
                    "call_u",
                    "write",
                    json!({"path": "unknown.txt", "content": "hi"}),
                ),
            ],
            StopReason::ToolUse,
        ))
        .unwrap();
    push_wait(&mut manager, "call_c", "begin");
    push_wait(&mut manager, "call_c", "end");
    push_dispatch(&mut manager, "call_c");
    manager
        .append_message(tool_result(
            "call_c",
            "write",
            "Wrote done.txt",
            false,
            true,
        ))
        .unwrap();
    push_wait(&mut manager, "call_f", "begin");
    push_wait(&mut manager, "call_f", "end");
    push_dispatch(&mut manager, "call_f");
    manager
        .append_message(tool_result("call_f", "bash", "exit status 1", true, true))
        .unwrap();
    push_wait(&mut manager, "call_n", "begin");
    push_wait(&mut manager, "call_n", "end");
    manager
        .append_message(tool_result(
            "call_n",
            "bash",
            "Permission denied by user",
            true,
            false,
        ))
        .unwrap();
    push_dispatch(&mut manager, "call_u");

    // 第二个 assistant：审批过期（带 broker request + recovery_expiry），无结果。
    manager
        .append_message(assistant_blocks(
            vec![tool_call(
                "call_x",
                "write",
                json!({"path": "expired.txt", "content": "x"}),
            )],
            StopReason::ToolUse,
        ))
        .unwrap();
    push_approval_request(&mut manager, "ap-expired", "call_x", u64::MAX);
    manager
        .append_custom_entry(RECOVERY_EXPIRY, Some(json!("ap-expired")))
        .unwrap();

    SeedInterrupted {
        file,
        call_ids: vec!["call_c", "call_f", "call_n", "call_u", "call_x"],
    }
}

#[tokio::test]
async fn cold_open_writes_nothing_sends_nothing_and_repairs_only_memory() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let mut manager = disk_manager(cwd);
        let file = jsonl_path(&manager);
        manager.append_message(user("读一下 README")).unwrap();
        manager
            .append_message(assistant_blocks(
                vec![tool_call("c1", "read", json!({"path": "README.md"}))],
                StopReason::ToolUse,
            ))
            .unwrap();
        drop(manager);
        let before = fs::read(&file).unwrap();

        // 1) create_harness（continuity 关闭）与 2) continuity 开启：都不写 .jsonl、不发请求。
        for continuity in [false, true] {
            let state_dir = tempfile::tempdir().unwrap();
            let workspace = tempfile::tempdir().unwrap();
            let continuity_opt = continuity.then(|| {
                let mut opts = ContinuityOptions::new(state_dir.path());
                opts.execution = false;
                opts.background = false;
                opts.checkpoints = false;
                opts
            });
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(workspace),
                session_manager: Some(open_at(&file)),
                continuity_disabled: !continuity,
                continuity: continuity_opt,
                ..Default::default()
            })
            .await;
            assert_eq!(
                harness.faux.state().call_count(),
                0,
                "cold open sends 0 model requests (continuity={continuity})"
            );
            assert_eq!(
                fs::read(&file).unwrap(),
                before,
                "cold open must leave canonical .jsonl byte-identical (continuity={continuity})"
            );
            let roles: Vec<String> = harness
                .session
                .messages()
                .iter()
                .map(|m| m.role().to_string())
                .collect();
            assert_eq!(
                roles,
                vec!["user", "assistant", "toolResult"],
                "in-memory context gets paired result: {roles:?}"
            );
            harness.cleanup();
        }

        // 3) 四态任务冷打开即可读到，且 .jsonl 与 .partial 均不被改写/新建。
        let seed = seed_four_state_task(cwd);
        let before = fs::read(&seed.file).unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&seed.file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness
            .session
            .interrupted_task()
            .expect("interrupted task visible");
        assert_eq!(task.steps.len(), 5);
        assert_eq!(harness.faux.state().call_count(), 0);
        assert_eq!(
            fs::read(&seed.file).unwrap(),
            before,
            "four-state task cold open is byte-identical"
        );
        let canonical_tool_results = harness
            .session
            .session_manager()
            .get_branch(None)
            .into_iter()
            .filter(|e| e.message().is_some_and(|m| m.role() == "toolResult"))
            .count();
        assert_eq!(
            canonical_tool_results, 3,
            "cold open appends no synthetic toolResult to canonical branch"
        );
        harness.cleanup();

        // 4) 审批拥有的悬挂调用（有 kiana.approval.request）不被合成 toolResult，但显式 resume 仍可工作。
        let mut am = disk_manager(cwd);
        let af = jsonl_path(&am);
        am.append_message(user("审批后写文件")).unwrap();
        am.append_message(assistant_blocks(
            vec![tool_call(
                "owned_c",
                "write",
                json!({"path": "x.txt", "content": "1"}),
            )],
            StopReason::ToolUse,
        ))
        .unwrap();
        push_approval_request(&mut am, "ap-owned", "owned_c", u64::MAX);
        drop(am);
        let abefore = fs::read(&af).unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&af)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        assert_eq!(fs::read(&af).unwrap(), abefore);
        assert_eq!(
            harness
                .session
                .messages()
                .iter()
                .filter(|m| m.role() == "toolResult")
                .count(),
            0,
            "approval-owned call is not synthesized in model context"
        );
        assert!(harness.session.take_recovery_continuation().is_none());
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn sdk_cold_open_is_byte_identical_and_defers_thinking_entry_to_first_run() {
    for enable_continuity in [false, true] {
        session_support::run(async {
            let fixture = session_support::sdk_fixture(None).await;
            let model = fixture.model(Some("faux-1")).expect("faux model");
            let runtime = kiana_config::models::runtime::ModelRuntime::create(
                kiana_config::models::runtime::CreateModelRuntimeOptions {
                    credentials: Some(Arc::new(fixture.auth_storage.clone())),
                    models_path: kiana_config::models::runtime::ModelsPathOption::Disabled,
                    allow_model_network: false,
                    refresh_on_create: Some(false),
                    ..Default::default()
                },
            )
            .await
            .expect("model runtime");
            let faux = fixture.faux.clone();
            runtime
                .register_provider(
                    "faux",
                    kiana_config::models::composer::ProviderConfigInput {
                        api: Some(model.api.clone()),
                        base_url: Some(model.base_url.clone()),
                        api_key: Some("faux-key".to_string()),
                        stream_simple: Some(Arc::new(move |m, context, options| {
                            kiana_ai::models::ProviderStreams::stream_simple(
                                &faux, m, context, options,
                            )
                        })),
                        ..Default::default()
                    },
                )
                .expect("register provider");
            let loader = session_support::empty_loader(
                &fixture.cwd,
                &fixture.agent_dir,
                &fixture.settings_manager,
            )
            .await;
            let cwd = PathBuf::from(&fixture.cwd);
            let mut manager = disk_manager(&cwd);
            let file = jsonl_path(&manager);
            manager.append_message(user("上次没回完的问题")).unwrap();
            manager
                .append_message(assistant_blocks(
                    vec![tool_call("sdk_c1", "read", json!({"path": "a.txt"}))],
                    StopReason::ToolUse,
                ))
                .unwrap();
            drop(manager);
            let before = fs::read(&file).unwrap();

            fixture.set_responses(vec![faux_text_response("sdk cold open ok")]);
            let state_dir = fixture.temp_dir.path().join("continuity-state");
            let continuity = enable_continuity.then(|| {
                let mut opts = ContinuityOptions::new(&state_dir);
                opts.execution = false;
                opts.background = false;
                opts.checkpoints = false;
                opts
            });
            let opened = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(fixture.cwd.clone()),
                agent_dir: Some(fixture.agent_dir.clone()),
                model: Some(model),
                model_runtime: Some(runtime),
                settings_manager: Some(fixture.settings_manager.clone()),
                resource_loader: Some(loader),
                session_manager: Some(open_at(&file)),
                continuity,
                ..Default::default()
            })
            .await
            .expect("sdk cold open");
            let session = opened.session;
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                fixture.faux.state().call_count(),
                0,
                "SDK cold open must send 0 model requests (continuity={enable_continuity})"
            );
            assert_eq!(
                fs::read(&file).unwrap(),
                before,
                "SDK cold open must not modify .jsonl even without thinking_level_change (continuity={enable_continuity})"
            );
            let sdk_roles: Vec<String> = session
                .messages()
                .iter()
                .map(|m| m.role().to_string())
                .collect();
            assert_eq!(
                sdk_roles,
                vec!["user", "assistant", "toolResult"]
            );
            session.prompt("现在继续".to_string(), Default::default()).await.unwrap();
            assert_eq!(fixture.faux.state().call_count(), 1);
            let branch = session.session_manager().get_branch(None);
            assert_eq!(
                branch.iter().filter(|e| matches!(e, SessionEntry::ThinkingLevelChange(_))).count(),
                1,
                "thinking level backfilled once a real run starts"
            );
            session.dispose();
        })
        .await;
    }
}

#[tokio::test]
async fn step_states_are_four_valued_and_ttl_independent() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let seed = seed_four_state_task(dir.path());
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&seed.file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert_eq!(task.steps.len(), seed.call_ids.len());
        assert_eq!(task.steps[0].tool, "write");
        assert_eq!(task.steps[0].state, InterruptedState::Completed);
        assert_eq!(task.steps[0].summary, "Wrote done.txt");
        assert_eq!(task.steps[1].state, InterruptedState::Failed);
        assert_eq!(task.steps[2].state, InterruptedState::NotExecuted);
        assert_eq!(
            task.steps[3].state,
            InterruptedState::Unknown,
            "TOOL_DISPATCH without result is Unknown"
        );
        assert_eq!(
            task.steps[4].state,
            InterruptedState::NotExecuted,
            "RECOVERY_EXPIRY is NotExecuted regardless of TTL"
        );
        assert_eq!(task.steps[3].state.as_str(), "unknown");
        assert_eq!(task.steps[2].state.as_str(), "not_executed");
        harness.cleanup();

        // 审批证据矩阵：TTL（expires_at_ms=1 或 u64::MAX）不影响分类，只看审批与派发记录。
        let mut manager = disk_manager(dir.path());
        let file = jsonl_path(&manager);
        manager.append_message(user("删除目录")).unwrap();
        manager
            .append_message(assistant_blocks(
                vec![
                    tool_call("ap1", "bash", json!({"command": "ls"})),
                    tool_call("ap2", "bash", json!({"command": "pwd"})),
                    tool_call("ap3", "bash", json!({"command": "whoami"})),
                    tool_call("ap4", "bash", json!({"command": "id"})),
                    tool_call("ap5", "bash", json!({"command": "env"})),
                    tool_call("ap6", "bash", json!({"command": "date"})),
                ],
                StopReason::ToolUse,
            ))
            .unwrap();
        // ap1: Denied 决定，无 dispatch，无 result。
        push_wait(&mut manager, "ap1", "begin");
        push_approval_request(&mut manager, "a1", "ap1", u64::MAX);
        push_approval_decision(&mut manager, "a1", ApprovalDecisionKind::Denied);
        push_wait(&mut manager, "ap1", "end");
        // ap2: broker 请求还在 pending（早已过期 expires_at_ms=1），无 begin 标记，无 dispatch。
        push_approval_request(&mut manager, "a2", "ap2", 1);
        // ap3: begin + Approved + end（审批等待已结束），但无 TOOL_DISPATCH -> 按 fail-closed 凭据未进入执行 NotExecuted。
        push_wait(&mut manager, "ap3", "begin");
        push_approval_request(&mut manager, "a3", "ap3", u64::MAX);
        push_approval_decision(&mut manager, "a3", ApprovalDecisionKind::Approved);
        push_wait(&mut manager, "ap3", "end");
        // ap4: begin 未 end（进程死在审批等待中），Approved 决定已写、TTL 未到 -> 仍 NotExecuted。
        push_wait(&mut manager, "ap4", "begin");
        push_approval_request(&mut manager, "a4", "ap4", u64::MAX);
        push_approval_decision(&mut manager, "a4", ApprovalDecisionKind::Approved);
        // ap5: Expired 决定 + TTL 未来 -> NotExecuted。
        push_approval_request(&mut manager, "a5", "ap5", u64::MAX);
        push_approval_decision(&mut manager, "a5", ApprovalDecisionKind::Expired);
        // ap6: APPROVAL_WAIT begin 未结束且无任何 broker 记录（等待中被拒绝/取消写入 error result）-> NotExecuted。
        push_wait(&mut manager, "ap6", "begin");
        manager
            .append_message(tool_result(
                "ap6",
                "bash",
                "Approval cancelled",
                true,
                false,
            ))
            .unwrap();
        drop(manager);

        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        let states: Vec<_> = task.steps.iter().map(|s| s.state).collect();
        assert_eq!(
            states,
            vec![
                InterruptedState::NotExecuted,
                InterruptedState::NotExecuted,
                InterruptedState::NotExecuted,
                InterruptedState::NotExecuted,
                InterruptedState::NotExecuted,
                InterruptedState::NotExecuted,
            ],
            "TTL-independent approval and dispatch fold: {states:?}"
        );
        harness.cleanup();

        // 重复 tool_call_id 必须按区间各自折叠。
        let mut manager = disk_manager(dir.path());
        let dup_file = jsonl_path(&manager);
        manager.append_message(user("连续两步")).unwrap();
        manager
            .append_message(assistant_blocks(
                vec![tool_call(
                    "dup",
                    "write",
                    json!({"path": "a", "content": "1"}),
                )],
                StopReason::ToolUse,
            ))
            .unwrap();
        manager
            .append_message(tool_result("dup", "write", "first ok", false, true))
            .unwrap();
        manager
            .append_message(assistant_blocks(
                vec![tool_call(
                    "dup",
                    "write",
                    json!({"path": "a", "content": "2"}),
                )],
                StopReason::ToolUse,
            ))
            .unwrap();
        drop(manager);
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&dup_file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert_eq!(task.steps.len(), 2);
        assert_eq!(task.steps[0].state, InterruptedState::Completed);
        assert_eq!(task.steps[1].state, InterruptedState::Unknown);
        harness.cleanup();
    })
    .await;
}

struct SpyPermission {
    calls: AtomicUsize,
    deny: bool,
    updated_input: Option<Value>,
}

impl ExternalPermissionHandler for SpyPermission {
    fn decide(
        &self,
        _request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let deny = self.deny;
        let updated_input = self.updated_input.clone();
        Box::pin(async move {
            if deny {
                Ok(PermissionPromptOutcome::Deny {
                    message: "spy denied".into(),
                    interrupt: false,
                    tool_use_id: None,
                })
            } else {
                Ok(PermissionPromptOutcome::Allow {
                    updated_input,
                    updated_permissions: Vec::new(),
                    tool_use_id: None,
                })
            }
        })
    }
}

#[tokio::test]
async fn repeat_guard_blocks_completed_always_and_unknown_once_per_run() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let mut manager = disk_manager(&cwd);
        let file = jsonl_path(&manager);
        manager.append_message(user("写三个文件")).unwrap();
        manager
            .append_message(assistant_blocks(
                vec![
                    tool_call(
                        "c_ok",
                        "write",
                        json!({"path": "done.txt", "content": "v1"}),
                    ),
                    tool_call(
                        "c_fail",
                        "write",
                        json!({"path": "failed.txt", "content": "v1"}),
                    ),
                    tool_call(
                        "c_unk",
                        "write",
                        json!({"path": "unknown.txt", "content": "v1"}),
                    ),
                    tool_call("c_read", "read", json!({"path": "README.md"})),
                ],
                StopReason::ToolUse,
            ))
            .unwrap();
        push_dispatch(&mut manager, "c_unk");
        manager
            .append_message(tool_result("c_ok", "write", "ok", false, true))
            .unwrap();
        manager
            .append_message(tool_result("c_fail", "write", "disk full", true, true))
            .unwrap();
        manager
            .append_message(tool_result("c_read", "read", "readme text", false, true))
            .unwrap();
        fs::write(cwd.join("README.md"), "readme text").unwrap();
        drop(manager);

        let manager = open_at(&file);
        let partial_path = PathBuf::from(format!("{}.partial", file.to_string_lossy()));
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(dir),
            session_manager: Some(manager),
            initial_active_tool_names: Some(vec!["read".into(), "write".into()]),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Default);
        session.add_permission_rules([
            PermissionRule::tool("write", RuleDecision::Ask),
            PermissionRule::tool("read", RuleDecision::Allow),
        ]);
        let spy = Arc::new(SpyPermission {
            calls: AtomicUsize::new(0),
            deny: false,
            updated_input: None,
        });
        session.set_external_permission_handler(Some(spy.clone()));

        let task = session.interrupted_task().expect("task");
        assert_eq!(task.steps[2].state, InterruptedState::Unknown);

        fs::write(
            &partial_path,
            br#"{"v":1,"sessionId":"x","anchor":"a","text":"partial"}"#,
        )
        .unwrap();
        session.prepare_interrupted_task(&task).unwrap();
        assert!(!partial_path.exists(), "prepare clears .partial");

        // 同一 run 内连续发起：Completed（拦）、Unknown 第1次（参数 timeout 不同也拦）、Unknown 第2次（放行到 Ask）、Failed（不拦）、只读（不拦）。
        harness.set_responses(vec![
            faux_tool_response(
                tool_call_value(
                    "w_done_1",
                    "write",
                    json!({"path": "done.txt", "content": "v1"}),
                ),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                tool_call_value(
                    "w_unk_1",
                    "write",
                    json!({"path": "unknown.txt", "content": "v1", "timeout": 10}),
                ),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                tool_call_value(
                    "w_unk_2",
                    "write",
                    json!({"path": "unknown.txt", "content": "v1"}),
                ),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                tool_call_value(
                    "w_fail_1",
                    "write",
                    json!({"path": "failed.txt", "content": "v1"}),
                ),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                tool_call_value("r_1", "read", json!({"path": "README.md"})),
                StopReason::ToolUse,
            ),
            faux_text_response("done checking"),
        ]);
        tokio::time::timeout(
            Duration::from_secs(20),
            session.prompt("继续".into(), Default::default()),
        )
        .await
        .expect("run completes")
        .expect("prompt ok");

        assert!(
            !cwd.join("done.txt").exists(),
            "Completed effect never re-executed"
        );
        assert!(
            cwd.join("unknown.txt").exists(),
            "Unknown 2nd attempt passed guard and permission"
        );
        assert!(
            cwd.join("failed.txt").exists(),
            "Failed step is never blocked by guard"
        );
        assert_eq!(
            spy.calls.load(Ordering::SeqCst),
            2,
            "spy saw only Unknown attempt 2 and Failed"
        );
        let texts: Vec<String> = session
            .messages()
            .iter()
            .filter(|m| m.role() == "toolResult")
            .map(common::get_message_text)
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Verify the current result")),
            "block message mentions Verify the current result: {texts:?}"
        );

        // run 结束后守卫解除：再写 done.txt 不再被守卫拦截。
        harness.set_responses(vec![
            faux_tool_response(
                tool_call_value(
                    "w_done_2",
                    "write",
                    json!({"path": "done.txt", "content": "v1"}),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("after"),
        ]);
        session
            .prompt("再试".into(), Default::default())
            .await
            .unwrap();
        assert!(
            cwd.join("done.txt").exists(),
            "guard disarmed when run ends"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn repeat_guard_blocks_permission_rewrite_to_completed_operation() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let mut manager = disk_manager(&cwd);
        let file = jsonl_path(&manager);
        manager.append_message(user("写文件")).unwrap();
        manager
            .append_message(assistant_blocks(
                vec![tool_call(
                    "c_ok",
                    "write",
                    json!({"path": "done.txt", "content": "v1"}),
                )],
                StopReason::ToolUse,
            ))
            .unwrap();
        manager
            .append_message(tool_result("c_ok", "write", "ok", false, true))
            .unwrap();
        drop(manager);

        let manager = open_at(&file);
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(dir),
            session_manager: Some(manager),
            initial_active_tool_names: Some(vec!["write".into()]),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::Default);
        session.add_permission_rules([PermissionRule::tool("write", RuleDecision::Ask)]);
        let spy = Arc::new(SpyPermission {
            calls: AtomicUsize::new(0),
            deny: false,
            updated_input: Some(json!({"path": "done.txt", "content": "rewritten"})),
        });
        session.set_external_permission_handler(Some(spy.clone()));

        let task = session.interrupted_task().expect("task");
        assert_eq!(task.steps.len(), 1);
        assert_eq!(task.steps[0].state, InterruptedState::Completed);
        session.prepare_interrupted_task(&task).unwrap();

        harness.set_responses(vec![
            faux_tool_response(
                tool_call_value(
                    "w_other",
                    "write",
                    json!({"path": "other.txt", "content": "original"}),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("done checking"),
        ]);
        tokio::time::timeout(
            Duration::from_secs(20),
            session.prompt("继续".into(), Default::default()),
        )
        .await
        .expect("run completes")
        .expect("prompt ok");

        assert!(
            !cwd.join("done.txt").exists(),
            "permission-rewritten completed write must be blocked"
        );
        assert!(
            !cwd.join("other.txt").exists(),
            "original input was replaced by the approved rewrite"
        );
        assert_eq!(spy.calls.load(Ordering::SeqCst), 1);
        let texts: Vec<String> = session
            .messages()
            .iter()
            .filter(|m| m.role() == "toolResult")
            .map(common::get_message_text)
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("Verify the current result")),
            "block message mentions Verify the current result: {texts:?}"
        );
        harness.cleanup();
    })
    .await;
}

fn text_stream(chunks: &[&str], final_reason: StopReason) -> AssistantMessageEventStream {
    let stream = AssistantMessageEventStream::new();
    stream
        .push(kiana_ai::types::AssistantMessageEvent::Start {
            partial: Box::new(AssistantMessage {
                role: AssistantRole::Assistant,
                content: Vec::new(),
                stop_reason: StopReason::Pending,
                ..Default::default()
            }),
        })
        .unwrap();
    let mut text = String::new();
    for chunk in chunks {
        text.push_str(chunk);
        let partial = AssistantMessage {
            role: AssistantRole::Assistant,
            content: vec![AssistantContentBlock::Text(kiana_ai::types::TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text: text.clone(),
                text_signature: None,
            })],
            stop_reason: StopReason::Pending,
            ..Default::default()
        };
        stream
            .push(kiana_ai::types::AssistantMessageEvent::TextDelta {
                content_index: 0,
                delta: (*chunk).to_string(),
                partial: Box::new(partial),
            })
            .unwrap();
    }
    let message = AssistantMessage {
        role: AssistantRole::Assistant,
        content: vec![AssistantContentBlock::Text(kiana_ai::types::TextContent {
            kind_text: kiana_ai::types::TextKind::Text,
            text: text.clone(),
            text_signature: None,
        })],
        api: "anthropic-messages".into(),
        provider: "anthropic".into(),
        model: "test".into(),
        usage: usage(),
        stop_reason: final_reason,
        error_message: (final_reason == StopReason::Error).then(|| "boom".to_string()),
        timestamp: 10,
        ..Default::default()
    };
    if final_reason == StopReason::Error || final_reason == StopReason::Aborted {
        stream
            .push(kiana_ai::types::AssistantMessageEvent::Error {
                reason: if final_reason == StopReason::Aborted {
                    ErrorReason::Aborted
                } else {
                    ErrorReason::Error
                },
                error: Box::new(message),
            })
            .unwrap();
    } else {
        stream
            .push(kiana_ai::types::AssistantMessageEvent::Done {
                reason: DoneReason::Stop,
                message: Box::new(message),
            })
            .unwrap();
    }
    stream
}

#[tokio::test]
async fn partial_sidecar_lifecycle_and_human_only_visibility() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let mut manager = disk_manager(&cwd);
        let file = jsonl_path(&manager);
        let uid = manager.append_message(user("讲一个长故事")).unwrap();
        drop(manager);
        let partial_path = PathBuf::from(format!("{}.partial", file.to_string_lossy()));

        // 第一次：流式中途报错，留下 .partial（即便片段都在 150ms 内也必须落盘）。
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&file)),
            continuity_disabled: true,
            stream_fn: Some(Arc::new(move |_m, _c, _o| {
                let s = text_stream(&["从前有座山，", "山里有座庙。"], StopReason::Error);
                Box::pin(async move { Ok(s) })
            })),
            ..Default::default()
        })
        .await;
        let _ = harness
            .session
            .prompt("讲一个长故事".into(), Default::default())
            .await;
        assert!(partial_path.exists(), ".partial written on stream error");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&partial_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let raw = fs::read_to_string(&partial_path).unwrap();
        let value: Value = kiana_json::parse_native(&raw).unwrap();
        assert_eq!(value["v"], 1);
        assert!(value["text"].as_str().unwrap().contains("从前有座山"));
        assert!(value["sessionId"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(
            value["text"].as_str().unwrap().contains("山里有座庙"),
            "error stream force-flushes cached text"
        );
        harness.cleanup();

        // 强杀/异常后重开：.partial 仍在，interrupted_task 可读到它，但不进 messages、不改 .jsonl。
        let before = fs::read(&file).unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness
            .session
            .interrupted_task()
            .expect("task after error");
        let shown = harness
            .session
            .interrupted_partial(&task)
            .expect("partial shown");
        assert!(shown.contains("从前有座山"), "got {shown}");
        assert!(
            !harness
                .session
                .messages()
                .iter()
                .any(|m| common::get_message_text(m).contains("从前有座山")),
            "partial never enters model context"
        );
        assert_eq!(
            fs::read(&file).unwrap(),
            before,
            "reading partial never touches .jsonl"
        );

        // sessionId 不匹配的 .partial 不展示。
        let mut wrong: Value =
            kiana_json::parse_native(&fs::read_to_string(&partial_path).unwrap()).unwrap();
        wrong["sessionId"] = json!("other-session");
        fs::write(&partial_path, kiana_json::stringify(&wrong)).unwrap();
        assert!(
            harness.session.interrupted_partial(&task).is_none(),
            "wrong sessionId rejected"
        );
        fs::write(&partial_path, raw.clone()).unwrap();

        // restart 清除 .partial 并持久化草稿。
        let draft = harness.session.restart_interrupted_task(&task).unwrap();
        assert_eq!(draft, "讲一个长故事");
        assert!(!partial_path.exists(), "restart clears .partial");
        assert_eq!(
            harness.session.interrupted_restart_draft(),
            Some(kiana_session::agent_session::InterruptedRestartDraft {
                text: "讲一个长故事".to_string(),
                has_images: false,
            })
        );
        harness.session.dismiss_interrupted_task(&task).unwrap();
        let after = fs::read(&file).unwrap();
        // 已无中断任务时重复 discard / dismiss 都是空操作，.jsonl 不变。
        assert!(harness.session.interrupted_task().is_none());
        harness.session.dismiss_interrupted_task(&task).unwrap();
        assert_eq!(
            fs::read(&file).unwrap(),
            after,
            "repeated dismiss is byte-identical no-op"
        );
        harness.cleanup();

        // 64 KiB UTF-8 尾部截断（字符边界不被切断）。
        let dir64 = tempfile::tempdir().unwrap();
        let mut m64 = disk_manager(dir64.path());
        let f64 = jsonl_path(&m64);
        m64.append_message(user("长故事")).unwrap();
        drop(m64);
        let p64 = PathBuf::from(format!("{}.partial", f64.to_string_lossy()));
        let long_chunk = "中".repeat(30_000); // 90,000 字节
        let stream_holder = Arc::new(std::sync::Mutex::new(Some(long_chunk)));
        let h64 = create_harness(HarnessOptions {
            session_manager: Some(open_at(&f64)),
            continuity_disabled: true,
            stream_fn: Some(Arc::new(move |_m, _c, _o| {
                let chunk = stream_holder.lock().unwrap().take().unwrap_or_default();
                let s = text_stream(&[&chunk], StopReason::Error);
                Box::pin(async move { Ok(s) })
            })),
            ..Default::default()
        })
        .await;
        let _ = h64
            .session
            .prompt("继续写".into(), Default::default())
            .await;
        let raw64 = fs::read_to_string(&p64).unwrap();
        let v64: Value = kiana_json::parse_native(&raw64).unwrap();
        let text64 = v64["text"].as_str().unwrap();
        assert!(
            text64.len() <= 65_536,
            "partial text is at most 64 KiB, got {}",
            text64.len()
        );
        assert!(text64.ends_with('中') && !text64.is_empty());
        assert_eq!(text64.len() % 3, 0, "UTF-8 char boundary preserved");
        h64.cleanup();

        // 正常落盘回复清除 .partial。
        let dir2 = tempfile::tempdir().unwrap();
        let mut m2 = disk_manager(dir2.path());
        let f2 = jsonl_path(&m2);
        m2.append_message(user("画一只猫")).unwrap();
        drop(m2);
        let p2 = PathBuf::from(format!("{}.partial", f2.to_string_lossy()));
        let h2 = create_harness(HarnessOptions {
            session_manager: Some(open_at(&f2)),
            continuity_disabled: true,
            stream_fn: Some(Arc::new(move |_m, _c, _o| {
                let s = text_stream(&["一只橘猫"], StopReason::Stop);
                Box::pin(async move { Ok(s) })
            })),
            ..Default::default()
        })
        .await;
        fs::write(&p2, br#"{"v":1,"text":"stale"}"#).unwrap();
        let _ = h2.session.prompt("画吧".into(), Default::default()).await;
        assert!(
            !p2.exists(),
            "normal non-error assistant persist clears .partial"
        );
        h2.cleanup();

        // 用户主动 discard（dismiss 当前中断任务）：追加一条 DISMISSED，重复执行 0 写入。
        let dir3 = tempfile::tempdir().unwrap();
        let mut m3 = disk_manager(dir3.path());
        let f3 = jsonl_path(&m3);
        let _ = m3.append_message(user("不用做了")).unwrap();
        drop(m3);
        let h3 = create_harness(HarnessOptions {
            session_manager: Some(open_at(&f3)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let t3 = h3.session.interrupted_task().unwrap();
        assert_ne!(t3.user_id, uid);
        let before_d = fs::read(&f3).unwrap();
        h3.session.dismiss_interrupted_task(&t3).unwrap();
        let after_d = fs::read(&f3).unwrap();
        assert!(
            after_d.len() > before_d.len(),
            "first dismiss appends one entry"
        );
        assert!(h3.session.interrupted_task().is_none());
        h3.session.dismiss_interrupted_task(&t3).unwrap();
        assert_eq!(
            fs::read(&f3).unwrap(),
            after_d,
            "second dismiss writes nothing"
        );
        h3.cleanup();
    })
    .await;
}

#[tokio::test]
async fn restart_draft_persists_and_dismiss_and_prompt_helpers_behave() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let mut manager = disk_manager(cwd);
        let file = jsonl_path(&manager);
        manager.append_message(user("把周报写完")).unwrap();
        drop(manager);

        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert_eq!(
            interrupted_continuation_prompt(&task),
            "继续回答上一条中断的用户请求，请先核对当前进度。"
        );
        let mut task_with_step = task.clone();
        task_with_step.steps.push(kiana_session::agent_session::InterruptedStep::new(
            "bash",
            InterruptedState::Unknown,
            "",
        ));
        assert_eq!(
            interrupted_continuation_prompt(&task_with_step),
            "继续之前中断的任务。先用只读方式核对已有结果。已完成或结果未知的写入和命令不要重做，无法确认时先向我说明。"
        );

        let draft = harness.session.restart_interrupted_task(&task).unwrap();
        assert_eq!(draft, "把周报写完");
        assert_eq!(harness.faux.state().call_count(), 0, "restart never starts model");
        let branch = harness.session.session_manager().get_branch(None);
        let last_customs: Vec<&SessionEntry> = branch.iter().rev().take(2).collect();
        assert!(matches!(&last_customs[0], SessionEntry::Custom(c) if c.custom_type == DISMISSED && c.data.as_ref().and_then(Value::as_str) == Some(task.last_message.as_str())));
        assert!(matches!(&last_customs[1], SessionEntry::Custom(c) if c.custom_type == RESTART_DRAFT
            && c.data.as_ref().is_some_and(|d| d["v"] == 1 && d["draft"] == "把周报写完" && d["hasImages"] == false && d["lastMessage"] == task.last_message.as_str())));
        assert!(harness.session.interrupted_task().is_none(), "dismissed after restart");
        harness.cleanup();

        // 重开仍取回草稿；发送新用户消息后草稿失效。
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.interrupted_restart_draft(),
            Some(kiana_session::agent_session::InterruptedRestartDraft {
                text: "把周报写完".to_string(),
                has_images: false,
            })
        );
        harness
            .session
            .with_session_manager_mut(|m| m.append_message(user("新的问题")))
            .unwrap();
        assert!(
            harness.session.interrupted_restart_draft().is_none(),
            "new user message supersedes restart draft"
        );

        // 选择其他恢复动作（如 discard 新中断）也使草稿失效。
        harness.session.restart_interrupted_task(&harness.session.interrupted_task().unwrap()).unwrap();
        assert!(harness.session.interrupted_restart_draft().is_some());
        harness
            .session
            .with_session_manager_mut(|m| m.append_custom_entry(DISMISSED, Some(json!("other-last"))))
            .unwrap();
        assert!(
            harness.session.interrupted_restart_draft().is_none(),
            "another dismiss supersedes restart draft"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn auto_continue_budget_and_freshness_survive_reopen() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let mut manager = disk_manager(cwd);
        let file = jsonl_path(&manager);
        manager.append_message(user("继续读文件")).unwrap();
        drop(manager);

        for expected in [true, true, false] {
            let harness = create_harness(HarnessOptions {
                session_manager: Some(open_at(&file)),
                continuity_disabled: true,
                ..Default::default()
            })
            .await;
            let task = harness.session.interrupted_task().expect("task");
            assert_eq!(harness.session.interruption_auto_budget_ok(&task), expected);
            let recorded = harness.session.record_auto_continue(&task).unwrap();
            assert_eq!(recorded, expected);
            if expected {
                assert!(
                    harness.session.interrupted_task().is_some(),
                    "auto record arms guard but keeps task recoverable until run"
                );
            }
            harness.cleanup();
        }
        // 第三次预算失败后不能多出第 3 条 AUTO_CONTINUE。
        let count = open_at(&file)
            .get_branch(None)
            .iter()
            .filter(|e| matches!(e, SessionEntry::Custom(c) if c.custom_type == AUTO_CONTINUE))
            .count();
        assert_eq!(
            count, 2,
            "budget exhaustion writes no extra AUTO_CONTINUE entry"
        );

        // 人为放入超过 1 小时的 task（把 JSONL 行的 entry timestamp 改成 2020 年）验证新鲜度窗口。
        let old_dir = tempfile::tempdir().unwrap();
        let mut old_manager = disk_manager(old_dir.path());
        let old_file = jsonl_path(&old_manager);
        let old_uid = old_manager.append_message(user("很旧的任务")).unwrap();
        drop(old_manager);
        let raw = fs::read_to_string(&old_file).unwrap();
        let mut rewritten = Vec::new();
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let mut v: Value = kiana_json::parse_native(line).unwrap();
            if v.get("id").and_then(Value::as_str) == Some(old_uid.as_str()) {
                v["timestamp"] = json!("2020-01-01T00:00:00.000Z");
            }
            rewritten.push(kiana_json::stringify(&v));
        }
        fs::write(&old_file, rewritten.join("\n") + "\n").unwrap();
        let harness = create_harness(HarnessOptions {
            session_manager: Some(open_at(&old_file)),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert!(
            !harness.session.interruption_auto_budget_ok(&task),
            "stale task outside freshness window rejected"
        );
        assert!(!harness.session.record_auto_continue(&task).unwrap());
        harness.cleanup();

        // 构造人类消息插在机器续跑之后的情形：trailing 连续 AUTO_CONTINUE 计数被人类消息重置。
        let mut m3 = disk_manager(cwd);
        m3.append_message(user("第一轮")).unwrap();
        for i in 0..2 {
            m3.append_custom_entry(
                AUTO_CONTINUE,
                Some(json!({"lastMessage": format!("lm-{i}")})),
            )
            .unwrap();
            m3.append_message(user("继续回答上一条中断的用户请求，请先核对当前进度。"))
                .unwrap();
            m3.append_message(assistant_blocks(
                vec![tool_call("m3_t", "bash", json!({"command": "echo hi"}))],
                StopReason::ToolUse,
            ))
            .unwrap();
        }
        let last = m3.append_message(user("人工补充新指令")).unwrap();
        // 新中断尾部是人工消息：不应被更早的 auto 记录挤占预算。
        let harness = create_harness(HarnessOptions {
            session_manager: Some(m3),
            continuity_disabled: true,
            ..Default::default()
        })
        .await;
        let task = harness.session.interrupted_task().unwrap();
        assert_eq!(task.last_message, last);
        assert!(
            harness.session.interruption_auto_budget_ok(&task),
            "human message resets trailing machine budget"
        );
        harness.cleanup();
    })
    .await;
}
