//! 模型可见 `task` 工具（ADR-007）：把一次自包含任务委派给命名子代理 Worker。
//!
//! # 边界
//!
//! - 工具只是入口：真正的执行仍由 [`crate::agent_session::AgentSession::spawn_named_subagent_with_work`]
//!   与现有 `SubagentRuntime` 完成，不新建运行时；
//! - 默认 `default_active = false`，只有 `--tools +task` / `defaultTools` 显式启用；
//! - 子代理的工具表排除 `task`，防止递归把父会话当成子代理重入；
//! - 有 durable Work store 时写入权威 Work 账本（`profile_hash`/`parent_turn_id`），
//!   没有时仍保留 Work 身份但结果不落账（W-05 会把产品路径收紧为必须持久化）；
//! - `run_in_background = true` 走 W-03 的有界后台执行：立即返回 task/Work 身份，
//!   终态由后台 journal 通知；没有 continuity.background 或 durable Work 账本时
//!   返回明确错误，不静默改成前台执行。
//!
//! TS 参照：`reference_project/ClaudeCode/src/tools/AgentTool/`（wire name 采用
//! oh-my-pi 的 `task`，见 ADR-007）。

use std::sync::Arc;

use kiana_agent_core::types::{AgentToolError, AgentToolResult, BoxFuture};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::agent_session::AgentSession;
use crate::subagent::work::{WorkOptions, WorkTerminal};

/// `task` 工具名。
pub const TASK_TOOL_NAME: &str = "task";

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
}

struct TaskToolExecute {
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
        Box::pin(async move {
            let request = parse_request(&params)?;
            let outcome = delegator.delegate(request, cancel).await?;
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

/// 构造 `task` 工具的会话级内建定义。
pub fn create_task_tool_definition(delegator: Arc<dyn TaskDelegator>) -> ToolDefinition {
    ToolDefinition {
        name: TASK_TOOL_NAME.to_string(),
        label: TASK_TOOL_NAME.to_string(),
        description: TASK_TOOL_DESCRIPTION.to_string(),
        prompt_snippet: Some(
            "Delegate a self-contained task to a named subagent Worker; choose general-purpose, \
             explore, plan, or reviewer by task nature (opt-in)"
                .to_string(),
        ),
        prompt_guidelines: Some(
            TASK_TOOL_GUIDELINES
                .iter()
                .map(|guideline| (*guideline).to_string())
                .collect(),
        ),
        parameters: task_parameters_schema(),
        constrained_sampling: None,
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(false),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(TaskToolExecute { delegator }),
        render_call: None,
        render_result: None,
    }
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

fn tool_error(message: impl Into<String>) -> AgentToolError {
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
    let agent = request
        .subagent_type
        .clone()
        .unwrap_or_else(|| "general-purpose".to_string());
    let mut runtime_options = crate::subagent::SubagentRuntimeOptions::default();
    runtime_options.acceptance_criteria = request.acceptance_criteria.clone();
    let mut work_options = WorkOptions::default();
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
        let handle = session
            .spawn_named_subagent_with_work_in_background(
                &agent,
                runtime_options,
                request.prompt.clone(),
                cancel,
                work_options,
            )
            .await
            .map_err(|error| tool_error(error.to_string()))?;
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
        .map_err(|error| tool_error(error.to_string()))?;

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
    name == TASK_TOOL_NAME
}
