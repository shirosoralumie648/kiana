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

mod delegation;
mod engagement;
mod schema;
mod sub_pm;

pub use schema::{task_parameters_schema, task_parameters_schema_for};

pub(crate) fn project_route(goal: &str, checks: &[String]) -> bool {
    engagement::classify("", goal, checks, true, false, false, false).is_project()
}

/// A new handoff always targets a fresh Work with a general-purpose worker.
pub(crate) fn handoff_project_route(description: &str, prompt: &str, checks: &[String]) -> bool {
    engagement::classify(description, prompt, checks, true, true, false, false).is_project()
}

pub use delegation::run_delegation;
pub(crate) use delegation::{run_delegation_and_reply, run_delegation_with_options};
pub use sub_pm::SubPmPackage;
pub(crate) use sub_pm::{ENTRY as SUB_PM_ENTRY, PROJECT_ENTRY};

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
    #[expect(
        clippy::disallowed_methods,
        reason = "WorkEvent 只在任务状态迁移时产生（创建、开始、验收、终态，每个 run 至多 4 条），不随输出或工具调用增长；sink 是同步 best-effort 回调无法 await，且 TaskDelegator::subscribe_work_events 公开返回 UnboundedReceiver<WorkEvent>，改为有界通道会破坏公开接口并在满时丢失终态事件"
    )]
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
    /// Optional existing target from the PM Home portfolio. Never changes UI focus.
    pub work_id: Option<WorkId>,
    /// Request host verification of this terminal run against the stored contract.
    pub final_submission: bool,
    /// 给 UI/日志的短描述。
    pub description: String,
    /// 交给子代理的任务正文（子代理没有父会话上下文）。
    pub prompt: String,
    /// agent profile 名；缺省 `general-purpose`。
    pub subagent_type: Option<String>,
    /// Explicit package authorization for the embedded Sub-PM.
    pub sub_pm: Option<SubPmPackage>,
    /// 是否后台执行（W-03）。
    pub run_in_background: bool,
    /// Store the child transcript so terminal runs can receive continuations.
    pub resumable: bool,
    /// 验收标准（与 Work acceptance 同一词汇）；非 PM 可留空，留空时结果记 Unverified。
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
    let thoroughness = params
        .get("thoroughness")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|level| !level.is_empty())
        .map(|level| match level {
            "quick" | "medium" | "thorough" => Ok(level.to_string()),
            other => Err(tool_error(format!(
                "thoroughness must be quick, medium, or thorough (got `{other}`)"
            ))),
        })
        .transpose()?;
    let prompt = if let Some(level) = thoroughness {
        let label = match subagent_type.as_deref() {
            Some("explore") | None => level.as_str(),
            Some(other) => {
                return Err(tool_error(format!(
                    "thoroughness is only supported by the explore subagent, not `{other}`"
                )));
            }
        };
        let trimmed = prompt.trim_start();
        let body = trimmed
            .strip_prefix("Thoroughness: ")
            .map_or(trimmed, |rest| {
                rest.split_once('\n')
                    .map_or("", |(_, tail)| tail)
                    .trim_start()
            });
        format!("Thoroughness: {label}\n\n{body}")
    } else {
        prompt
    };
    Ok(TaskRequest {
        sub_pm: params
            .get("sub_pm")
            .map(|v| {
                serde_json::from_value(v.clone())
                    .map_err(|_| tool_error("sub_pm requires a worker and token_budget"))
            })
            .transpose()?,
        work_id: params
            .get("work_id")
            .map(|value| {
                value
                    .as_i64()
                    .filter(|value| *value > 0)
                    .map(WorkId)
                    .ok_or_else(|| tool_error("work_id must be a positive integer"))
            })
            .transpose()?,
        final_submission: params
            .get("final_submission")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        description,
        prompt,
        subagent_type,
        run_in_background,
        resumable: params
            .get("resumable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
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

pub(crate) fn create_task_tool_family(
    delegator: Arc<dyn TaskDelegator>,
    pm: bool,
    background: bool,
) -> impl Iterator<Item = ToolDefinition> {
    TASK_TOOL_FAMILY
        .into_iter()
        .map(move |name| create_definition(name, Arc::clone(&delegator), pm, background))
}

fn create_definition(
    name: &'static str,
    delegator: Arc<dyn TaskDelegator>,
    pm: bool,
    background: bool,
) -> ToolDefinition {
    let (description, parameters) = match name {
        TASK_TOOL_NAME => (
            TASK_TOOL_DESCRIPTION,
            task_parameters_schema_for(pm, background),
        ),
        TASK_SEND_TOOL_NAME => (
            "Send a message to a running delegated task or continue a terminal, resumable Work.",
            control_schema(&[
                (
                    "mode",
                    json!({
                        "type":"string",
                        "enum":["steer","follow_up"],
                        "description":"How to deliver the message: steer interrupts the current turn, follow_up queues it for after the current turn."
                    }),
                    true,
                ),
                (
                    "message",
                    json!({
                        "type":"string",
                        "minLength":1,
                        "description":"Message text to send to the delegated task."
                    }),
                    true,
                ),
            ]),
        ),
        TASK_WAIT_TOOL_NAME => (
            "Wait for the delegated run to finish. A timeout leaves the run active.",
            control_schema(&[(
                "timeout_ms",
                json!({
                    "type":"integer","minimum":0,"default":30000,
                    "description":"Maximum time to wait in milliseconds. Defaults to 30000. A timeout leaves the run active; 0 returns immediately."
                }),
                false,
            )]),
        ),
        TASK_INTERRUPT_TOOL_NAME => (
            "Request cancellation of a delegated run.",
            control_schema(&[]),
        ),
        TASK_RESUME_TOOL_NAME => (
            "Continue a resumable Work in a new run.",
            control_schema(&[(
                "prompt",
                json!({
                    "type":"string","minLength":1,
                    "description":"Instruction for the new run of the resumable Work."
                }),
                true,
            )]),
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
        #[cfg(feature = "tui")]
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
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

fn control_schema(fields: &[(&str, Value, bool)]) -> Value {
    let mut schema = json!({
        "type": "object",
        "required": ["work_id", "run_id"],
        "properties": {
            "work_id": {
                "type":"integer","minimum":1,
                "description":"Numeric Work ID returned by task."
            },
            "run_id": {
                "type":"string","minLength":1,
                "description":"Run ID returned by task or task_wait."
            },
            "generation": {
                "type":"integer","minimum":1,"maximum":u32::MAX,
                "description":"Optional positive attempt fence returned with the run handle; pass it to ensure the control operation targets the same attempt."
            }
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

const TASK_TOOL_DESCRIPTION: &str = "Delegate a self-contained task to a named subagent Worker. \
The Worker runs with its own context and tool loop, then returns its final report. Use it for \
independent research or implementation work whose intermediate output should not flood the \
parent conversation. The Worker cannot call task itself.";

const TASK_TOOL_GUIDELINES: &[&str] = &[
    "Write the prompt as a complete brief: the subagent has not seen the parent conversation",
    "Give the subagent concrete success criteria and say what to report back",
    "Pass deterministic acceptance_criteria for implementation or verification work; read-only helpers (explore, plan, reviewer) may omit them and are then recorded as Unverified. Project PM assignments always require acceptance_criteria",
    "Pick subagent_type by task nature: explore for read-only retrieval (set thoroughness quick/medium/thorough), plan for implementation \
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

/// 子代理工具表过滤：`task` 不递归下发（ADR-007）。
pub fn is_delegation_tool_name(name: &str) -> bool {
    TASK_TOOL_FAMILY.contains(&name)
}
