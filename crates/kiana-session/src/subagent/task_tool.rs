//! 模型可见 `task` 工具（ADR-007）：把一次自包含任务委派给命名子代理 Worker。
//!
//! # 边界
//!
//! - 工具只是入口：真正的执行仍由 [`crate::agent_session::AgentSession::spawn_named_subagent_with_work`]
//!   与现有 `SubagentRuntime` 完成，不新建运行时；
//! - 新会话默认启用委派工具族，显式工具选择优先；
//! - 子代理的工具表排除整个委派工具族；
//! - 有 durable Work store 时写入权威 Work 账本（`profile_hash`/`parent_turn_id`），
//!   没有时仍保留 Work 身份但结果不落账（W-05 会把产品路径收紧为必须持久化）；
//! - `run_in_background = true` 走 W-03 的有界后台执行：立即返回 task/Work 身份，
//!   终态由后台 journal 通知；没有 continuity.background 或 durable Work 账本时
//!   返回明确错误，不静默改成前台执行。
//!
//! TS 参照：`reference_project/ClaudeCode/src/tools/AgentTool/`（wire name 采用
//! oh-my-pi 的 `task`，见 ADR-007）。

use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::{AgentToolError, AgentToolResult, BoxFuture};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_session::AgentSession;
use crate::subagent::work::{RunId, WorkEvent, WorkEventSink, WorkId, WorkOptions, WorkTerminal};

/// `task` 工具名。
pub const TASK_TOOL_NAME: &str = "task";
pub const TASK_SEND_TOOL_NAME: &str = "task_send";
pub const TASK_WAIT_TOOL_NAME: &str = "task_wait";
pub const TASK_INTERRUPT_TOOL_NAME: &str = "task_interrupt";
pub const TASK_RESUME_TOOL_NAME: &str = "task_resume";
pub const TASK_TOOL_FAMILY: [&str; 5] = [
    TASK_TOOL_NAME,
    TASK_SEND_TOOL_NAME,
    TASK_WAIT_TOOL_NAME,
    TASK_INTERRUPT_TOOL_NAME,
    TASK_RESUME_TOOL_NAME,
];

/// Bind a control operation to a run in the current conversation's Work ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskHandle {
    pub work_id: WorkId,
    pub run_id: RunId,
    /// Optional attempt fence for the Work tool's run handle.
    pub generation: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSendMode {
    Steer,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskControl {
    Send { mode: TaskSendMode, message: String },
    Wait { timeout: Duration },
    Interrupt,
    Resume { prompt: String },
}

/// A synchronous, best-effort sender for a consumer running on the session LocalSet.
pub struct ChannelWorkEventSink(mpsc::UnboundedSender<WorkEvent>);

impl ChannelWorkEventSink {
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<WorkEvent>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self(sender), receiver)
    }

    pub(crate) fn send(&self, event: &WorkEvent) -> bool {
        self.0.send(event.clone()).is_ok()
    }
}

impl WorkEventSink for ChannelWorkEventSink {
    fn emit(&self, event: &WorkEvent) {
        self.send(event);
    }
}

/// 一次委派请求（模型参数）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRequest {
    /// 给 UI/日志的短描述。
    pub description: String,
    /// 交给子代理的任务正文（子代理没有父会话上下文）。
    pub prompt: String,
    /// agent profile 名；缺省 `general-purpose`。
    pub subagent_type: Option<String>,
    /// 是否后台执行（W-03）。
    pub run_in_background: bool,
    /// 验收标准（与 Work acceptance 同一词汇）；为空时拒绝委派。
    pub acceptance_criteria: Vec<String>,
}

/// 委派结果（已脱敏、可直接进入工具结果）。
#[derive(Debug, Clone)]
pub struct TaskOutcome {
    /// 模型可见文本。
    pub content: String,
    /// 结构化详情（Work 身份、终态、验收、持久化状态）。
    pub details: Value,
    /// 是否按失败上报。
    pub is_error: bool,
}

/// 会话线程桥：工具执行运行在 `Send` 上下文，这里把 `!Send` 的会话工作投回
/// 常驻 `LocalSet`，只 await 一个 `oneshot`。
pub trait TaskDelegator: Send + Sync {
    /// 执行一次委派。
    fn delegate(
        &self,
        request: TaskRequest,
        cancel: Option<CancellationToken>,
    ) -> BoxFuture<'static, Result<TaskOutcome, AgentToolError>>;

    fn control(
        &self,
        _handle: TaskHandle,
        _operation: TaskControl,
        _cancel: Option<CancellationToken>,
    ) -> BoxFuture<'static, Result<TaskOutcome, AgentToolError>> {
        Box::pin(async { Err(tool_error("task_control_unavailable")) })
    }

    fn subscribe_work_events(&self) -> Option<mpsc::UnboundedReceiver<WorkEvent>> {
        None
    }
}

struct TaskToolExecute {
    name: &'static str,
    delegator: Arc<dyn TaskDelegator>,
}

impl ToolDefinitionExecute for TaskToolExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        let delegator = Arc::clone(&self.delegator);
        let cancel = signal.cloned();
        let name = self.name;
        Box::pin(async move {
            if kiana_extensions::current_nested_tool_scope().is_some() {
                return Err(tool_error("nested_delegation_denied"));
            }
            let outcome = if name == TASK_TOOL_NAME {
                delegator.delegate(parse_request(&params)?, cancel).await?
            } else {
                let (handle, operation) = parse_control(name, &params)?;
                delegator.control(handle, operation, cancel).await?
            };
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: outcome.content,
                    text_signature: None,
                })],
                details: outcome.details,
                structured_content: None,
                usage: None,
                is_error: Some(outcome.is_error).filter(|error| *error),
                terminate: None,
            })
        })
    }
}

fn parse_request(params: &Value) -> Result<TaskRequest, AgentToolError> {
    let description = params
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let prompt = params
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if prompt.trim().is_empty() {
        return Err(tool_error("task requires a non-empty prompt"));
    }
    let subagent_type = params
        .get("subagent_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string);
    let run_in_background = params
        .get("run_in_background")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let acceptance_criteria = params
        .get("acceptance_criteria")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|criterion| !criterion.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if acceptance_criteria.is_empty() {
        return Err(tool_error(
            "acceptance_criteria is required: state deterministic checks (e.g.              `tests_passed:cargo test`, `file:src/lib.rs exists`) so the result can be verified",
        ));
    }
    Ok(TaskRequest {
        description,
        prompt,
        subagent_type,
        run_in_background,
        acceptance_criteria,
    })
}

fn parse_control(name: &str, params: &Value) -> Result<(TaskHandle, TaskControl), AgentToolError> {
    let text = |key: &str| {
        params[key]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| tool_error(format!("{name} requires a non-empty {key}")))
    };
    let work_id = params["work_id"]
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or_else(|| tool_error(format!("{name} requires a positive work_id")))?;
    let generation = params
        .get("generation")
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or_else(|| tool_error("generation must be a positive 32-bit integer"))
        })
        .transpose()?;
    let handle = TaskHandle {
        work_id: WorkId(work_id),
        run_id: RunId(text("run_id")?),
        generation,
    };
    let operation = match name {
        TASK_SEND_TOOL_NAME => TaskControl::Send {
            mode: match params["mode"].as_str() {
                Some("steer") => TaskSendMode::Steer,
                Some("follow_up") => TaskSendMode::FollowUp,
                _ => return Err(tool_error("task_send mode must be steer or follow_up")),
            },
            message: text("message")?,
        },
        TASK_WAIT_TOOL_NAME => TaskControl::Wait {
            timeout: Duration::from_millis(
                params
                    .get("timeout_ms")
                    .map(|value| {
                        value
                            .as_u64()
                            .ok_or_else(|| tool_error("timeout_ms must be a non-negative integer"))
                    })
                    .transpose()?
                    .unwrap_or(30_000),
            ),
        },
        TASK_INTERRUPT_TOOL_NAME => TaskControl::Interrupt,
        TASK_RESUME_TOOL_NAME => TaskControl::Resume {
            prompt: text("prompt")?,
        },
        _ => return Err(tool_error("unknown task control")),
    };
    Ok((handle, operation))
}

/// 构造 `task` 工具的会话级内建定义。
pub fn create_task_tool_definition(delegator: Arc<dyn TaskDelegator>) -> ToolDefinition {
    create_definition(TASK_TOOL_NAME, delegator)
}

pub(crate) fn create_task_tool_family(
    delegator: Arc<dyn TaskDelegator>,
) -> impl Iterator<Item = ToolDefinition> {
    TASK_TOOL_FAMILY
        .into_iter()
        .map(move |name| create_definition(name, Arc::clone(&delegator)))
}

fn create_definition(name: &'static str, delegator: Arc<dyn TaskDelegator>) -> ToolDefinition {
    let (description, parameters) = match name {
        TASK_TOOL_NAME => (TASK_TOOL_DESCRIPTION, task_parameters_schema()),
        TASK_SEND_TOOL_NAME => (
            "Send steering or a follow-up message to a running delegated task.",
            control_schema(&[
                (
                    "mode",
                    json!({"type":"string","enum":["steer","follow_up"]}),
                    true,
                ),
                ("message", json!({"type":"string","minLength":1}), true),
            ]),
        ),
        TASK_WAIT_TOOL_NAME => (
            "Wait for the delegated run to finish. A timeout leaves the run active.",
            control_schema(&[(
                "timeout_ms",
                json!({
                    "type":"integer","minimum":0,"default":30000
                }),
                false,
            )]),
        ),
        TASK_INTERRUPT_TOOL_NAME => (
            "Request cancellation of a delegated run.",
            control_schema(&[]),
        ),
        TASK_RESUME_TOOL_NAME => (
            "Continue an interrupted, resumable Work in a new run.",
            control_schema(&[("prompt", json!({"type":"string","minLength":1}), true)]),
        ),
        _ => unreachable!("task definition requested for {name}"),
    };
    ToolDefinition {
        name: name.to_string(),
        label: name.to_string(),
        description: description.to_string(),
        prompt_snippet: (name == TASK_TOOL_NAME).then(|| {
            "Delegate a self-contained task to a named subagent Worker; choose general-purpose, \
             explore, plan, or reviewer by task nature"
                .to_string()
        }),
        prompt_guidelines: (name == TASK_TOOL_NAME).then(|| {
            TASK_TOOL_GUIDELINES
                .iter()
                .map(|guideline| (*guideline).to_string())
                .collect()
        }),
        parameters,
        constrained_sampling: None,
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(TaskToolExecute { name, delegator }),
        render_call: None,
        render_result: None,
    }
}

fn control_schema(fields: &[(&str, Value, bool)]) -> Value {
    let mut schema = json!({
        "type": "object",
        "required": ["work_id", "run_id"],
        "properties": {
            "work_id": {"type":"integer","minimum":1},
            "run_id": {"type":"string","minLength":1},
            "generation": {"type":"integer","minimum":1,"maximum":u32::MAX}
        }
    });
    for (key, property, required) in fields {
        schema["properties"][*key] = property.clone();
        if *required {
            schema["required"]
                .as_array_mut()
                .expect("required array")
                .push(json!(key));
        }
    }
    schema
}

/// 工具参数 schema（ADR-007 M0）。
pub fn task_parameters_schema() -> Value {
    json!({
        "type": "object",
        "required": ["description", "prompt", "acceptance_criteria"],
        "properties": {
            "description": {
                "type": "string",
                "description": "Short (3-5 word) description of the delegated task for logs and UI."
            },
            "prompt": {
                "type": "string",
                "description": "The complete task for the subagent. It starts with no conversation context, so state the goal, constraints, relevant file paths and what to report back."
            },
            "subagent_type": {
                "type": "string",
                "description": "Agent profile name to run. Defaults to general-purpose. Built-in profiles: general-purpose (full inherited tool set for research or implementation), explore (read-only codebase search), plan (read-only implementation planning), reviewer (read-only review with severity-tagged findings). Custom profiles loaded from agent definition files are also accepted."
            },
            "run_in_background": {
                "type": "boolean",
                "description": "Run the Worker as a bounded background task and return immediately with task/work identities. Completion arrives as a background notification; requires continuity.background and a durable Work ledger."
            },
            "acceptance_criteria": {
                "type": "array",
                "minItems": 1,
                "items": {"type": "string"},
                "description": "Required deterministic acceptance checks. The Worker's completion is only a submission; a failed or unverifiable criterion rejects the Work."
            }
        }
    })
}

const TASK_TOOL_DESCRIPTION: &str = "Delegate a self-contained task to a named subagent Worker. \
The Worker runs with its own context and tool loop, then returns its final report. Use it for \
independent research or implementation work whose intermediate output should not flood the \
parent conversation. The Worker cannot call task itself.";

const TASK_TOOL_GUIDELINES: &[&str] = &[
    "Write the prompt as a complete brief: the subagent has not seen the parent conversation",
    "Give the subagent concrete success criteria and say what to report back",
    "Always pass deterministic acceptance_criteria; without them the delegation is rejected",
    "Pick subagent_type by task nature: explore for read-only retrieval, plan for implementation \
     planning, reviewer for review, general-purpose when the task needs write or execution tools",
    "Do not delegate understanding of your own task; delegate a well-scoped piece of work",
];

pub(crate) fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}

/// 在会话线程上执行一次真实委派（由 `TaskDelegator` 的会话实现调用）。
pub async fn run_delegation(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
) -> Result<TaskOutcome, AgentToolError> {
    run_delegation_with_options(session, request, cancel, WorkOptions::default()).await
}

pub(crate) async fn run_delegation_with_options(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
    mut work_options: WorkOptions,
) -> Result<TaskOutcome, AgentToolError> {
    let degradation_reason = crate::work_d1::routing::DegradationReason::DefaultSerial.as_str();
    let agent = request
        .subagent_type
        .clone()
        .unwrap_or_else(|| "general-purpose".to_string());
    let runtime_options = crate::subagent::SubagentRuntimeOptions {
        acceptance_criteria: request.acceptance_criteria.clone(),
        ..Default::default()
    };
    // P3：默认委派保持 Headless（Ask→Deny）；宿主需要审批时通过 WorkOptions
    // 显式选择 `WorkApproval::Interactive`，Broker 才有权挂起并等待决定。
    // 在 RPC/TUI 的审批传输接线前，不把“无路可批”的阻塞变成默认行为。
    work_options.approval = crate::subagent::WorkApproval::Headless;
    // P1：有显式 active Work 时，委派追加为该 Work 的 Run（WorkId 稳定）；
    // 没有焦点时保持旧行为（每次委派创建新 Work）。
    work_options.work_id = session.active_work();
    // 产品委派默认严格：Worker 成功只是提交，Unverified/Failed 都拒绝。
    work_options.acceptance_policy = crate::subagent::WorkAcceptancePolicy::RequirePassed;
    let store = session.durable_work_store();
    let persisted = store.is_some();
    work_options.store = store.map(|store| store as Arc<dyn crate::subagent::WorkStore>);

    let parent_turn_id = session.current_turn_id();
    if request.run_in_background {
        if session.background_task_manager().is_none() {
            return Err(tool_error(
                "background_continuity_unavailable: background work requires continuity.background",
            ));
        }
        if !persisted {
            return Err(tool_error(
                "work_store_unavailable: background work requires a durable work store",
            ));
        }
        let handle = session
            .spawn_named_subagent_with_work_in_background(
                &agent,
                runtime_options,
                request.prompt.clone(),
                cancel,
                work_options,
            )
            .await
            .map_err(|error| tool_error(format!("task_launch_rejected: {error}")))?;
        return Ok(TaskOutcome {
            content: format!(
                "task {} queued in the background (agent `{agent}`, work {}, run {})",
                handle.task_id, handle.work_id.0, handle.run_id.0
            ),
            details: json!({
                "background": true,
                "taskId": handle.task_id,
                "workId": handle.work_id.0,
                "runId": handle.run_id.0,
                "generation": 1,
                "degradationReason": degradation_reason,
                "outputPath": handle.output_path.to_string_lossy(),
                "agent": agent,
                "description": request.description,
                "parentTurnId": parent_turn_id,
                "status": "background",
                "acceptanceCriteria": request.acceptance_criteria,
                "persisted": true,
            }),
            is_error: false,
        });
    }
    let outcome = session
        .spawn_named_subagent_with_work(
            &agent,
            runtime_options,
            request.prompt.clone(),
            cancel,
            work_options,
        )
        .await
        .map_err(|error| tool_error(format!("task_launch_rejected: {error}")))?;

    let spawn_entry = session.with_session_manager_mut(|manager| {
        crate::subagent::record_spawn_in_parent(manager, &outcome.outcome.link)
            .map_err(|error| error.to_string())
    });

    let final_text = outcome
        .outcome
        .messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
        .and_then(|message| crate::subagent::runner::assistant_text(Some(message)))
        .unwrap_or_default();
    let (is_error, terminal_text) = describe_terminal(&outcome.result.terminal);
    let content = if final_text.trim().is_empty() {
        format!(
            "task {} {} (agent `{agent}`, work {})",
            outcome.result.work_id.0,
            outcome.result.terminal.status(),
            outcome.result.work_id.0
        )
    } else if terminal_text.is_empty() {
        final_text
    } else {
        format!("{terminal_text}\n\n{final_text}")
    };

    let details = json!({
        "workId": outcome.result.work_id.0,
        "runId": outcome.result.run_id.as_ref().map(|run| run.0.clone()),
        "generation": 1,
        "degradationReason": degradation_reason,
        "status": outcome.result.terminal.status(),
        "terminal": outcome.result.terminal,
        "agent": agent,
        "description": request.description,
        "parentTurnId": parent_turn_id,
        "sessionFile": outcome.result.session_file,
        "acceptance": outcome.result.acceptance,
        "acceptanceCriteria": request.acceptance_criteria,
        "persisted": persisted && outcome.store_error.is_none(),
        "storeError": outcome.store_error,
        "spawnEntry": match &spawn_entry {
            Ok(_) => Value::Bool(true),
            Err(error) => Value::String(error.clone()),
        },
    });
    Ok(TaskOutcome {
        content,
        details,
        is_error,
    })
}

/// 终态 → (是否失败, 前缀文本)。成功终态的前缀为空，由最终助手文本承担内容。
fn describe_terminal(terminal: &WorkTerminal) -> (bool, String) {
    match terminal {
        WorkTerminal::Success { .. } => (false, String::new()),
        WorkTerminal::Failed { error, stop_reason } => {
            let stop = stop_reason
                .as_deref()
                .map(|reason| format!(" (stop reason: {reason})"))
                .unwrap_or_default();
            (true, format!("task failed: {error}{stop}"))
        }
        WorkTerminal::Cancelled { reason } => (
            true,
            format!(
                "task cancelled{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::TimedOut { reason } => (
            true,
            format!(
                "task timed out{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {reason}"))
                    .unwrap_or_default()
            ),
        ),
        WorkTerminal::Suspended { reason } => (true, format!("task suspended: {reason}")),
        WorkTerminal::Skipped { reason } => (true, format!("task skipped: {reason}")),
    }
}

/// 子代理工具表过滤：`task` 不递归下发（ADR-007）。
pub fn is_delegation_tool_name(name: &str) -> bool {
    TASK_TOOL_FAMILY.contains(&name)
}
