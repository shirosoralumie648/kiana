//! 面板命令注册表与 headless 文本回退（`/permissions`、`/sandbox`、`/tasks`、`/work`、`/restore`、`/todos`、`/agents`、`/context`）。
//!
//! `docs/history/porting/tui-panels-design.md` §9.1 要求把面板命令的名字/描述与
//! headless 文本集中到 `kiana-session`：
//!
//! - TUI 侧（`crates/kiana-interactive`）只消费 [`PANEL_COMMANDS`] 做补全与分派；
//! - print 文本模式（`crates/kiana-server`）在 `session.prompt` 之前调用
//!   [`execute_headless`]，输出稳定文本而不触发模型请求。
//!
//! 注册表**不包含** `/mcp`：它由内建扩展注册（`kiana-extensions/src/builtins/mcp`），
//! 面板与扩展命令的所有权不同，不能在这里同名遮蔽。28 个内置命令同样不在表内
//! （`kiana-core::slash_commands::BUILTIN_SLASH_COMMANDS` 是稳定契约，其中 `diff` 为
//! Kiana 原生新增项）。
//!
//! # 输出格式（新增稳定面）
//!
//! `/permissions`：
//!
//! ```text
//! Permissions
//!   mode: default
//!   workspace roots: /repo, /repo/extra
//!   allow:
//!     tool:read
//!   ask:
//!     (none)
//!   deny:
//!     (none)
//!   session approvals: 2
//! ```
//!
//! `/tasks`：
//!
//! ```text
//! Background tasks (2):
//!   [running] shell  "cargo test --all"  task_8f...  output: /path/task_8f....output
//! ```
//!
//! `/work`：
//!
//! ```text
//! Works (2):
//!   [success] 1  general-purpose  "ship the release" (active)
//!   [failed] 2  general-purpose  "fix the flaky test"
//! ```
//!
//! 两条文本都不写 golden fixture 目录（避免与 TS fixture 混淆），由本文档与单元测试锁定。
//!
//! # 边界与失败模式
//!
//! - 未知参数：返回 `Err("Usage: /<name>")`；调用方（print 模式）写 stderr 并以 1 退出，
//!   TUI 侧则在状态行显示同一句。
//! - 权限层关闭：`mode: off`，规则与目录照常输出（引擎可能仍有 CLI/managed 规则）。
//! - 后台任务 manager 未启用：输出 `Background tasks are not enabled for this session.`，
//!   与“已启用但没有任务”的 `No background tasks.` 区分。
//! - 所有来自任务记录的自由文本先经 [`sanitize_status_text`] 去 ANSI/控制字符并折叠成
//!   单行，避免终端注入。

mod work_format;

use work_format::{format_work_approvals, format_work_verification};

use kiana_policy::{PermissionRule, RuleDecision};
use serde::Deserialize;
use serde::de::value::{Error as DeserializeError, StrDeserializer};

use crate::AgentSession;
use crate::agent_definition::{
    AgentDefinitionLoadReport, AgentDefinitionLoader, AgentDefinitionSource, AgentEffort,
    AgentModel,
};
use crate::agent_session::sandbox_config::{SandboxBackend, SandboxMode, SandboxStatus};
use crate::agent_session::{PlanStep, PlanStepStatus};
use crate::background::BackgroundTaskRecord;
use crate::command_registry::HeadlessPolicy;

/// 面板命令的元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelCommandInfo {
    /// 命令名（不含前导 `/`）。
    pub name: &'static str,
    /// 补全里的描述。
    pub description: &'static str,
    /// 参数提示；`None` 表示命令不接受参数。
    pub argument_hint: Option<&'static str>,
    /// 是否有 TUI 面板视图。
    pub tui: bool,
}

/// 面板命令表。
///
/// 名字必须与 `BUILTIN_SLASH_COMMANDS` 以及扩展命令（`mcp`/`llama`）无交集；
/// `crates/kiana-session/tests/panel_commands.rs` 与 interactive 侧的注册测试锁定这一点。
pub const PANEL_COMMANDS: &[PanelCommandInfo] = &[
    PanelCommandInfo {
        name: "permissions",
        description: "Inspect and edit permission rules and workspace directories",
        argument_hint: None,
        tui: true,
    },
    PanelCommandInfo {
        name: "sandbox",
        description: "Inspect or override sandbox mode and backend for this session",
        argument_hint: Some(
            "status | mode [auto|read-only|workspace-write|danger-full-access] | backend [auto|bubblewrap|landlock|seatbelt|none] | reset",
        ),
        tui: true,
    },
    PanelCommandInfo {
        name: "tasks",
        description: "List and cancel background tasks",
        argument_hint: None,
        tui: true,
    },
    PanelCommandInfo {
        name: "work",
        description: "Create, inspect, run, verify, close or switch Work",
        argument_hint: Some(
            "list | create <objective> [--accept <criterion>] | focus [id] | use <id> | status [id] | runs <id> | submit/verify/close/fork <id> | rework <id> [reason] | approvals [--all] | approve/deny <approvalId>",
        ),
        tui: false,
    },
    PanelCommandInfo {
        name: "fleet",
        description: "Inspect the fleet or dispatch an agent",
        argument_hint: Some("status [id] | list | dispatch <role> <task>"),
        tui: false,
    },
    PanelCommandInfo {
        name: "workflow",
        description: "Inspect, start, resume, or cancel workflow runs",
        argument_hint: Some("list | status <id> | start <definition> | resume <id> | cancel <id>"),
        tui: false,
    },
    PanelCommandInfo {
        name: "charter",
        description: "Inspect or select a role charter",
        argument_hint: Some("show | list | set <role-or-id>"),
        tui: false,
    },
    PanelCommandInfo {
        name: "restore",
        description: "List, preview, or restore checkpoints (requires explicit confirmation)",
        argument_hint: Some("list | [<sha>] [confirm]"),
        tui: false,
    },
    PanelCommandInfo {
        name: "todos",
        description: "Show the session plan",
        argument_hint: None,
        tui: true,
    },
    PanelCommandInfo {
        name: "agents",
        description: "List available subagent definitions, sources, and trust status",
        argument_hint: None,
        tui: false,
    },
    PanelCommandInfo {
        name: "context",
        description: "Show context window usage",
        argument_hint: Some("all"),
        tui: false,
    },
];

/// `/sandbox` 的用法错误文本。
pub const SANDBOX_COMMAND_USAGE: &str = "Usage: /sandbox [status | mode <auto|read-only|workspace-write|danger-full-access> | backend <auto|bubblewrap|landlock|seatbelt|none> | reset]";

/// `/work` 的用法错误文本（print 模式写 stderr，TUI 显示在状态区）。
pub const WORK_COMMAND_USAGE: &str = "Usage: /work [list | create <objective> [--accept <criterion>]... | focus [id] | use <id> | status [id] | runs <id> | submit <id> | verify <id> | rework <id> [reason] | close <id> | archive <id> | fork <id> | approvals [--all] | approve <approvalId> | deny <approvalId> [--reason <text>] | legacy on|off | clear]";

const WORK_ACCEPTANCE_GUIDANCE: &str =
    "Only AcceptanceGate decides acceptance. Use /work rework <id> [reason] to request changes.";

/// `/restore` 的用法错误文本。
pub const RESTORE_COMMAND_USAGE: &str = "Usage: /restore [list | [<sha>] [confirm]]";

/// 命令名是否是面板命令（不含前导 `/`；精确匹配，大小写敏感）。
pub fn is_panel_command(name: &str) -> bool {
    PANEL_COMMANDS.iter().any(|command| command.name == name)
}

/// print 模式应拦截的面板命令或无效的 `/plan` 输入。
///
/// print 模式用它做**调用前**过滤：只有可能是面板命令的文本才去取 `AgentSession`，
/// 普通消息不改变既有的 `prompt` 路径（测试替身的 `agent_session()` 可以继续 panic）。
pub fn is_panel_command_text(text: &str) -> bool {
    let text = text.trim();
    let name = text.split_whitespace().next().unwrap_or("");
    name == "/side"
        || name.strip_prefix('/').is_some_and(is_panel_command)
        || matches!(parse_plan_command(text), Some(Err(_)))
}

/// 面板命令名的迭代器。
pub fn panel_command_names() -> impl Iterator<Item = &'static str> {
    PANEL_COMMANDS.iter().map(|command| command.name)
}

/// Text panel dispatch with the legacy Work fallback when `workbench.enabled=false`.
/// Callers that need typed Work errors use [`execute_work_headless`].
///
/// 返回 `None` 表示这条文本不是面板命令（调用方继续原有的 `prompt` 流程）；
/// `Some(Ok(text))` 是可直接写入 stdout 的文本，`Some(Err(message))` 是命令错误。
///
/// 输入接受首尾空白。`/sandbox`、`/work`、`/restore` 和 `/context` 接受参数。
pub async fn execute_headless(
    session: &AgentSession,
    text: &str,
) -> Option<Result<String, String>> {
    let text = text.trim();
    let (name, args) = match text.split_once(char::is_whitespace) {
        Some((name, args)) => (name, args.trim()),
        None => (text, ""),
    };
    if let Some(Err(usage)) = parse_plan_command(text) {
        return Some(Err(usage.to_string()));
    }
    let name = name.strip_prefix('/')?;
    if name == "side" {
        return Some(Err(
            crate::agent_session::side::SIDE_INTERACTIVE_ONLY.to_string()
        ));
    }
    if name == "context"
        && args != "--json"
        && (!args.is_empty()
            || session.is_streaming()
            || session.is_compacting()
            || session
                .get_context_usage()
                .is_some_and(|usage| usage.tokens.is_some()))
    {
        return Some(crate::context_command::execute_context(session, args));
    }
    if let Some(result) = crate::readonly_commands::execute_named(session, name, args) {
        return Some(result);
    }
    if !is_panel_command(name) {
        return None;
    }
    if matches!(name, "fleet" | "workflow" | "charter") {
        return Some(Err(format!("/{name} is available in interactive mode.")));
    }
    if name == "sandbox" {
        return Some(execute_sandbox(session, args));
    }
    if name == "work" {
        let settings = session.settings_manager();
        if settings
            .resolved()
            .value()
            .pointer("/workbench/enabled")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return Some(
                execute_work_headless(session, args)
                    .await
                    .map_err(|error| error.to_string()),
            );
        }
        return Some(execute_work(session, args).await);
    }
    if name == "restore" {
        return Some(execute_restore(session, args));
    }
    if !args.is_empty() {
        return Some(Err(format!("Usage: /{name}")));
    }
    match name {
        "permissions" => Some(Ok(format_permissions(session))),
        "tasks" => Some(format_tasks(session).await),
        "todos" => Some(Ok(format_todos(session))),
        "agents" => {
            let settings = session.settings_manager();
            let report = AgentDefinitionLoader::with_configured_roots(
                std::path::Path::new(session.session_manager().get_cwd()),
                &settings.agent_dir(),
                settings.is_project_trusted(),
            )
            .with_cli_definitions(session.cli_agent_definitions())
            .load();
            Some(Ok(format_agents(&report)))
        }
        _ => None,
    }
}

/// `/agents` 的定义来源与信任状态。
pub fn format_agents(report: &AgentDefinitionLoadReport) -> String {
    let mut lines = vec![format!("Agents ({} loaded)", report.definitions.len())];
    for definition in &report.definitions {
        let source = match definition.source {
            AgentDefinitionSource::Flag => "cli",
            source => source.as_str(),
        };
        let model = match &definition.model {
            AgentModel::Inherit => "inherit".to_string(),
            AgentModel::Named(name) => sanitize_status_text(name),
        };
        let effort = match definition.effort {
            None => "default".to_string(),
            Some(AgentEffort::Low) => "low".to_string(),
            Some(AgentEffort::Medium) => "medium".to_string(),
            Some(AgentEffort::High) => "high".to_string(),
            Some(AgentEffort::XHigh) => "xhigh".to_string(),
            Some(AgentEffort::Max) => "max".to_string(),
            Some(AgentEffort::Tokens(tokens)) => tokens.to_string(),
        };
        let mcp_servers = if definition.mcp_servers.is_empty() {
            "(none)".to_string()
        } else {
            definition
                .mcp_servers
                .iter()
                .map(|server| sanitize_status_text(server.reference_name()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!(
            "  [{source}] {}  model: {model}  effort: {effort}  background: {}  mcpServers: {mcp_servers}",
            sanitize_status_text(&definition.name),
            definition.background,
        ));
    }
    for skipped in &report.skipped {
        lines.push(format!(
            "  [{}] {}  unloaded: {}",
            skipped.source.as_str(),
            sanitize_status_text(&skipped.name),
            skipped.reason.as_str(),
        ));
    }
    for error in &report.errors {
        lines.push(format!(
            "  error: {}",
            sanitize_status_text(&error.to_string())
        ));
    }
    lines.join("\n")
}

fn execute_sandbox(session: &AgentSession, args: &str) -> Result<String, String> {
    let mut words = args.split_whitespace();
    let status = match (words.next(), words.next(), words.next()) {
        (None | Some("status"), None, None) => session.sandbox_status(),
        (Some("mode"), Some(value), None) => {
            let mode = SandboxMode::deserialize(StrDeserializer::<DeserializeError>::new(value))
                .map_err(|_| SANDBOX_COMMAND_USAGE.to_string())?;
            match session.set_sandbox_mode_override(Some(mode)) {
                Ok(status) => status,
                // A rejected mode change reports the active policy and lets print continue.
                Err(error) => {
                    return Ok(format!(
                        "rejected: {error}\n{}",
                        format_sandbox_status(&session.sandbox_status())
                    ));
                }
            }
        }
        (Some("backend"), Some(value), None) => {
            let backend =
                SandboxBackend::deserialize(StrDeserializer::<DeserializeError>::new(value))
                    .map_err(|_| SANDBOX_COMMAND_USAGE.to_string())?;
            session.set_sandbox_backend_override(Some(backend))?
        }
        (Some("reset"), None, None) => session.reset_sandbox_override(),
        _ => return Err(SANDBOX_COMMAND_USAGE.to_string()),
    };
    Ok(format_sandbox_status(&status))
}

/// Formats the effective sandbox policy and its requested settings for text panels.
pub fn format_sandbox_status(status: &SandboxStatus) -> String {
    let mut lines = vec![
        "Sandbox".to_string(),
        format!("  mode: {}", status.mode),
        format!("  requestedMode: {}", status.requested_mode),
        format!("  backend: {}", status.backend),
        format!("  requestedBackend: {}", status.requested_backend),
        format!("  platform: {}", status.platform),
        format!("  available: {}", status.available),
    ];
    if let Some(reason) = &status.reason {
        lines.push(format!("  reason: {}", sanitize_status_text(reason)));
    }
    if let Some(degradation) = &status.degradation {
        lines.push(format!(
            "  degradation: {} -> {}",
            degradation.expected, degradation.actual
        ));
        for path in &degradation.unprotected_subpaths {
            lines.push(format!(
                "    unprotected subpath: {}",
                sanitize_status_text(&path.to_string_lossy())
            ));
        }
    }
    lines.join("\n")
}

/// The local TUI actions accepted by `/plan`.
pub enum PlanCommand<'a> {
    Enter,
    Prompt(&'a str),
    Status,
    Edit,
    Approve,
    Off,
}

pub const PLAN_COMMAND_USAGE: &str = "Usage: /plan [prompt|status|edit|approve|off]";
pub const NO_SESSION_PLAN: &str = "No plan for this session.";

/// Parses `/plan` for the TUI and reports the same usage error in print mode.
/// A bare word names a subcommand. Free-form prompts have multiple words.
pub fn parse_plan_command(text: &str) -> Option<Result<PlanCommand<'_>, &'static str>> {
    let text = kiana_json::js_trim(text);
    let (command, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    if command != "/plan" {
        return None;
    }
    let args = kiana_json::js_trim(args);
    Some(Ok(match args {
        "" => PlanCommand::Enter,
        "status" => PlanCommand::Status,
        "edit" | "open" => PlanCommand::Edit,
        "approve" => PlanCommand::Approve,
        "off" => PlanCommand::Off,
        prompt if prompt.contains(char::is_whitespace) => PlanCommand::Prompt(prompt),
        _ => return Some(Err(PLAN_COMMAND_USAGE)),
    }))
}

/// Completed steps and total steps, shared by TUI and headless plan displays.
pub fn plan_step_counts(steps: &[PlanStep]) -> (usize, usize) {
    (
        steps
            .iter()
            .filter(|step| step.status == PlanStepStatus::Completed)
            .count(),
        steps.len(),
    )
}

fn format_todos(session: &AgentSession) -> String {
    let plan = session.plan_state();
    if plan.steps.is_empty() {
        return NO_SESSION_PLAN.to_string();
    }
    let (completed, total) = plan_step_counts(&plan.steps);
    let mut lines = vec![format!("Plan ({completed}/{total})")];
    lines.extend(plan.steps.iter().map(|step| {
        format!(
            "  [{}] {}",
            step.status.as_str(),
            sanitize_status_text(&step.step)
        )
    }));
    lines.join("\n")
}

#[derive(Clone, Copy)]
enum WorkDispatch {
    Read,
    ReadUnavailable,
    Write,
}

fn work_dispatch(subcommand: &str, has_args: bool) -> Option<WorkDispatch> {
    match subcommand {
        "focus" if has_args => Some(WorkDispatch::Write),
        "list" | "status" | "runs" | "focus" | "approvals" => Some(WorkDispatch::Read),
        "receipts" | "evidence" | "facts" | "budget" | "compile" | "subpm" | "handoff"
        | "inbox" | "return" | "decisions" => Some(WorkDispatch::ReadUnavailable),
        "create" | "use" | "submit" | "verify" | "rework" | "acceptance" | "close" | "archive"
        | "fork" | "plan" | "contract" | "pause" | "resume" | "run-now" | "accept" | "reject"
        | "abandon" | "approve" | "deny" | "board" | "memory" | "pin" | "unpin" | "link"
        | "schedule" | "profile" | "workspace" | "portfolio" | "grants" | "recovery"
        | "connector" | "audit" | "model" | "integration" | "clear" | "legacy" => {
            Some(WorkDispatch::Write)
        }
        _ => None,
    }
}

/// Classifies a Work command from its argument string (the part after `/work`).
pub fn work_headless_policy(args: &str) -> Option<HeadlessPolicy> {
    let mut parts = args.split_whitespace();
    match work_dispatch(parts.next().unwrap_or("status"), parts.next().is_some())? {
        WorkDispatch::Read | WorkDispatch::ReadUnavailable => Some(HeadlessPolicy::Text),
        WorkDispatch::Write => Some(HeadlessPolicy::Unsupported),
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum HeadlessWorkError {
    #[error("/work {subcommand} is not available in non-interactive mode. {guidance}")]
    Unsupported {
        subcommand: String,
        guidance: &'static str,
    },
    #[error("This session cannot display /work {subcommand}. Try /work status.")]
    ReadUnavailable { subcommand: String },
    #[error("{0}")]
    Command(String),
}

impl HeadlessWorkError {
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Unsupported { .. } | Self::ReadUnavailable { .. } => 2,
            Self::Command(_) => 1,
        }
    }
}

/// Strict headless Work dispatch. Rejects writes before consulting the session or ledger.
pub async fn execute_work_headless(
    session: &AgentSession,
    args: &str,
) -> Result<String, HeadlessWorkError> {
    let mut parts = args.split_whitespace();
    let subcommand = parts.next().unwrap_or("status");
    match work_dispatch(subcommand, parts.next().is_some()) {
        Some(WorkDispatch::Read) => {
            let parts: Vec<_> = args.split_whitespace().collect();
            execute_work_read(session, &parts)
                .await
                .map_err(HeadlessWorkError::Command)
        }
        Some(WorkDispatch::ReadUnavailable) => Err(HeadlessWorkError::ReadUnavailable {
            subcommand: subcommand.to_string(),
        }),
        Some(WorkDispatch::Write) => {
            let guidance = match subcommand {
                "accept" | "reject" => WORK_ACCEPTANCE_GUIDANCE,
                _ => "Use the TUI or Desktop to make changes.",
            };
            Err(HeadlessWorkError::Unsupported {
                subcommand: subcommand.to_string(),
                guidance,
            })
        }
        None => Err(HeadlessWorkError::Command(WORK_COMMAND_USAGE.to_string())),
    }
}

async fn execute_work_read(session: &AgentSession, parts: &[&str]) -> Result<String, String> {
    let engine = session.work_engine();
    match parts {
        [] | ["status"] => format_work_status(session).await,
        ["list"] => format_work_list(session).await,
        ["status", raw] => {
            if let Ok(work_id) = parse_work_id(raw) {
                match engine.status_id(work_id).await {
                    Ok(record) => return format_work_record_status(session, &record),
                    Err(crate::work_engine::WorkEngineError::WorkNotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let record = engine
                .status_uid(&crate::work_d0::WorkUid::new(*raw)?)
                .await?;
            format_work_record_status(session, &record)
        }
        ["runs", raw] => {
            let work_id = parse_work_id(raw)?;
            let runs = engine.runs(work_id).await?;
            if runs.is_empty() {
                return Ok(format!("Work {} has no runs.", work_id.0));
            }
            let mut lines = vec![format!("Runs for work {} ({}):", work_id.0, runs.len())];
            for run in &runs {
                lines.push(format!(
                    "  {}  {}  attempts={}  {}",
                    run.run_id.0,
                    work_status(run),
                    run.attempts,
                    work_summary(run)
                ));
            }
            Ok(lines.join("\n"))
        }
        ["focus"] => Ok(match engine.active_work() {
            Some(id) => format!("Active work: {}", id.0),
            None => engine.active_work_uid().await?.map_or_else(
                || "Active work: (none)".to_string(),
                |uid| format!("Active work: {uid}"),
            ),
        }),
        ["approvals"] => format_work_approvals(session, false).await,
        ["approvals", "--all"] => format_work_approvals(session, true).await,
        _ => Err(WORK_COMMAND_USAGE.to_string()),
    }
}

/// Interactive and legacy Work dispatch. The strict headless path only calls the read handler.
pub async fn execute_work(session: &AgentSession, args: &str) -> Result<String, String> {
    let engine = session.work_engine();
    let parts: Vec<&str> = args.split_whitespace().collect();
    if matches!(
        work_dispatch(parts.first().copied().unwrap_or("status"), parts.len() > 1),
        Some(WorkDispatch::Read)
    ) {
        return execute_work_read(session, &parts).await;
    }
    match parts.as_slice() {
        ["create", rest @ ..] => {
            let (objective, criteria) = parse_work_create(rest)?;
            let header = engine.create(objective, criteria).await?;
            Ok(format!(
                "Created work {} ({})\n  uid: {}\n  state: {}",
                header.work_id.0,
                sanitize_status_text(&header.objective),
                header.work_uid,
                header.state.as_str()
            ))
        }
        ["use" | "focus", raw] => {
            if let Ok(work_id) = parse_work_id(raw) {
                match engine.focus(work_id).await {
                    Ok(()) => return Ok(format!("Active work: {}", work_id.0)),
                    Err(crate::work_engine::WorkEngineError::WorkNotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let uid = crate::work_d0::WorkUid::new(*raw)?;
            engine.focus_uid(&uid).await?;
            Ok(format!("Active work: {uid}"))
        }
        ["submit", raw] => {
            let work_id = parse_work_id(raw)?;
            let header = engine.submit(work_id).await?;
            Ok(format!("Work {}: {}", work_id.0, header.state.as_str()))
        }
        ["verify", raw] => {
            let work_id = parse_work_id(raw)?;
            let decision = engine.verify(work_id).await?;
            Ok(format_work_verification(&decision))
        }
        [command @ ("accept" | "reject"), ..] => Err(format!(
            "Usage error: /work {command} was removed. {WORK_ACCEPTANCE_GUIDANCE}"
        )),
        ["rework", raw, reason @ ..] => {
            let work_id = parse_work_id(raw)?;
            let reason = (!reason.is_empty()).then(|| reason.join(" "));
            engine.rework(work_id, reason).await?;
            Ok(format!("Work {}: rework requested", work_id.0))
        }
        ["close", raw] => {
            let work_id = parse_work_id(raw)?;
            let header = engine.close(work_id, false).await?;
            Ok(format!("Work {}: {}", work_id.0, header.state.as_str()))
        }
        ["archive", raw] => {
            let work_id = parse_work_id(raw)?;
            let header = engine.close(work_id, true).await?;
            Ok(format!("Work {}: {}", work_id.0, header.state.as_str()))
        }
        ["fork", raw] => {
            let work_id = parse_work_id(raw)?;
            let header = engine.fork(work_id).await?;
            Ok(format!(
                "Forked work {} -> {} ({})\n  uid: {}",
                work_id.0,
                header.work_id.0,
                sanitize_status_text(&header.objective),
                header.work_uid
            ))
        }
        ["approve", raw] => {
            let view = session.approve_work(raw).await?;
            Ok(format!(
                "Approval {}: {}",
                view.record.approval_id,
                view.status.as_str()
            ))
        }
        ["deny", raw, rest @ ..] => {
            let reason = parse_deny_reason(rest);
            let view = session.deny_work(raw, reason).await?;
            Ok(format!(
                "Approval {}: {}",
                view.record.approval_id,
                view.status.as_str()
            ))
        }
        ["clear"] => {
            engine.unfocus().map_err(|error| error.to_string())?;
            Ok("Active work: (none)".to_string())
        }
        ["legacy", "on"] => {
            session.set_work_legacy(true);
            Ok("Work scope: legacy chat enabled".to_string())
        }
        ["legacy", "off"] => {
            session.set_work_legacy(false);
            Ok("Work scope: legacy chat disabled".to_string())
        }
        _ => Err(WORK_COMMAND_USAGE.to_string()),
    }
}

fn parse_deny_reason(rest: &[&str]) -> Option<String> {
    let words = rest.strip_prefix(&["--reason"]).unwrap_or(rest);
    let text = words.join(" ");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn parse_work_id(raw: &str) -> Result<crate::subagent::WorkId, String> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .map(crate::subagent::WorkId)
        .ok_or_else(|| WORK_COMMAND_USAGE.to_string())
}

/// 解析 `create <objective> [--accept <criterion>]...`。
fn parse_work_create(rest: &[&str]) -> Result<(String, Vec<String>), String> {
    let mut objective = Vec::new();
    let mut criteria = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for word in rest {
        let word = *word;
        if word == "--accept" {
            if let Some(previous) = current.take() {
                let text = previous.join(" ");
                if !text.trim().is_empty() {
                    criteria.push(text);
                }
            }
            current = Some(Vec::new());
            continue;
        }
        match &mut current {
            Some(parts) => parts.push(word),
            None => objective.push(word),
        }
    }
    if let Some(parts) = current {
        let text = parts.join(" ");
        if !text.trim().is_empty() {
            criteria.push(text);
        }
    }
    let objective = objective.join(" ");
    if objective.trim().is_empty() {
        return Err(WORK_COMMAND_USAGE.to_string());
    }
    Ok((objective, criteria))
}

fn format_work_header(
    header: &crate::subagent::work_store::WorkHeader,
    active: Option<crate::subagent::WorkId>,
) -> String {
    let marker = if active == Some(header.work_id) {
        " (active)"
    } else {
        ""
    };
    let mut lines = vec![format!(
        "Work {} [{}]{marker}",
        header.work_id.0,
        header.state.as_str()
    )];
    lines.push(format!("  uid: {}", header.work_uid));
    lines.push(format!("  owner: {}", header.owner_conversation_id));
    lines.push(format!(
        "  objective: {}",
        sanitize_status_text(&header.objective)
    ));
    lines.push(format!(
        "  acceptance: {}",
        header.acceptance_criteria.len()
    ));
    lines.push(format!("  runs: {}", header.runs.len()));
    if let Some(tip) = header.tip_run() {
        lines.push(format!(
            "  tip: {}  {}  {}",
            tip.run_id.0,
            work_status(tip),
            work_summary(tip)
        ));
    }
    lines.join("\n")
}

/// `/restore`：不带参数只预览；只有显式 `confirm` 才写工作区（W-05 的确认门槛）。
pub fn execute_restore(session: &AgentSession, args: &str) -> Result<String, String> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    let (prefix, confirm) = match parts.as_slice() {
        [] | ["list"] => (None, false),
        ["confirm"] => (None, true),
        [sha] | [sha, "confirm"]
            if !sha.is_empty()
                && sha.len() <= 64
                && sha.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            (Some(*sha), parts.len() == 2)
        }
        _ => return Err(RESTORE_COMMAND_USAGE.to_string()),
    };
    let Some(manager) = session.checkpoint_manager() else {
        return Ok("Checkpoints are not enabled for this session.".to_string());
    };
    let cwd = session.session_manager().get_cwd().to_string();
    match parts.as_slice() {
        ["list"] => {
            let checkpoints = session
                .list_checkpoints()
                .map_err(|error| error.to_string())?;
            if checkpoints.is_empty() {
                return Ok("No checkpoint is available for this workspace.".to_string());
            }
            Ok(checkpoints
                .into_iter()
                .map(|entry| {
                    format!(
                        "{}  {}  {} snapshots  {}",
                        entry.short_sha,
                        entry.created_at_ms,
                        entry.snapshots,
                        sanitize_status_text(&entry.summary)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        [] => {
            let latest = manager
                .latest_checkpoint(&cwd)
                .map_err(|error| error.to_string())?;
            let Some(metadata) = latest else {
                return Ok("No checkpoint is available for this workspace.".to_string());
            };
            Ok(format!(
                "Latest checkpoint: {}\n  snapshots: {}\n  last touch: {}\nRun `/restore confirm` to restore it. Files edited by the user are skipped.",
                metadata.commit, metadata.snapshots, metadata.last_touch_ms
            ))
        }
        _ if confirm => match if let Some(prefix) = prefix {
            session
                .restore_checkpoint_at(prefix)
                .map_err(|error| error.to_string())?
        } else {
            session
                .check_rewind_ready()
                .map_err(|error| error.to_string())?;
            session
                .restore_checkpoint()
                .map_err(|error| error.to_string())?
        } {
            Some(report) => {
                let mut lines = vec![
                    if prefix.is_some() {
                        "Restored the selected checkpoint."
                    } else {
                        "Restored the latest checkpoint."
                    }
                    .to_string(),
                    format!("  checkpoint: {}", report.checkpoint.commit),
                    format!("  restored files: {}", report.restored.len()),
                ];
                for (label, paths) in [
                    ("skipped user edits", &report.skipped_user_edits),
                    ("skipped no ledger", &report.skipped_no_ledger),
                    ("skipped unsupported", &report.skipped_unsupported),
                ] {
                    if !paths.is_empty() {
                        lines.push(format!("  {label}: {}", paths.len()));
                        for path in paths.iter().take(20) {
                            lines.push(format!("    {}", sanitize_status_text(path)));
                        }
                    }
                }
                Ok(lines.join("\n"))
            }
            None => Ok("No checkpoint is available for this workspace.".to_string()),
        },
        _ => {
            let checkpoint = manager
                .resolve_checkpoint(&cwd, prefix.expect("validated prefix"))
                .map_err(|error| error.to_string())?;
            Ok(format!(
                "Checkpoint: {}\n  snapshots: {}\n  created: {}\nRun `/restore {} confirm` to restore it. Files edited by the user are skipped.",
                checkpoint.commit_sha,
                checkpoint.snapshots,
                checkpoint.created_at_ms,
                checkpoint.short_sha
            ))
        }
    }
}

async fn format_work_status(session: &AgentSession) -> Result<String, String> {
    use crate::work_engine::WorkEngineError;

    let engine = session.work_engine();
    let Some(work_id) = engine.active_work() else {
        return match engine.active_work_uid().await? {
            Some(uid) => format_work_record_status(session, &engine.status_uid(&uid).await?),
            None => Ok("Active work: (none)".to_string()),
        };
    };
    match engine.status_id(work_id).await {
        Ok(record) => format_work_record_status(session, &record),
        Err(WorkEngineError::LedgerDisabled) => Ok(format!(
            "Active work: {} (work ledger is not enabled; state unavailable)",
            work_id.0
        )),
        Err(WorkEngineError::WorkNotFound(_)) => Ok(format!(
            "Active work: {} (record not found in this session)",
            work_id.0
        )),
        Err(error) => Err(error.to_string()),
    }
}

fn format_work_record_status(
    session: &AgentSession,
    record: &crate::work_engine::WorkEngineRecord,
) -> Result<String, String> {
    if let Some(current) = &record.current {
        return Ok(format!(
            "Work {}\n  state: {}\n  revision: {}",
            record.uid,
            current.lifecycle.as_str(),
            current.revision.0
        ));
    }
    record
        .legacy
        .as_ref()
        .map(|header| format_work_header_status(session, header))
        .ok_or_else(|| "Work has no header".into())
}

fn format_work_header_status(
    session: &AgentSession,
    header: &crate::subagent::work_store::WorkHeader,
) -> String {
    use kiana_session_core::recovery::ProposalState;

    let mut status = format_work_header(header, session.active_work());
    let engine = crate::RecoveryEngine::new(session);
    let proposals = engine
        .proposals()
        .into_iter()
        .filter(|proposal| {
            proposal.binding.work_uid == header.work_uid && proposal.state == ProposalState::Pending
        })
        .count();
    let late_results = engine.late_results(&header.work_uid).len();
    if proposals > 0 || late_results > 0 {
        status.push_str(&format!(
            "\n  recovery proposals pending: {proposals}\n  late results archived: {late_results}"
        ));
    }
    if let Some(run) = header.tip_run()
        && let Some(letter) = engine
            .recovery_state(&header.work_uid, &run.run_id.0)
            .guard
            .dead_letter()
    {
        status.push_str(&format!(
            "\n  recovery dead letter after {} attempts",
            letter.attempts
        ));
    }
    status
}

async fn format_work_list(session: &AgentSession) -> Result<String, String> {
    use crate::work_engine::WorkEngineError;

    let engine = session.work_engine();
    let records = match engine.list_records().await {
        Ok(records) => records,
        Err(WorkEngineError::LedgerDisabled) => {
            return Ok(WorkEngineError::LedgerDisabled.to_string());
        }
        Err(error) => return Err(error.to_string()),
    };
    if records.is_empty() {
        return Ok("No works.".to_string());
    }
    let active = engine.active_work();
    let active_uid = engine.active_work_uid().await.ok().flatten();
    let mut lines = vec![format!("Works ({}):", records.len())];
    for record in &records {
        let marker = if active_uid.as_ref() == Some(&record.uid)
            || record
                .legacy
                .as_ref()
                .is_some_and(|header| active == Some(header.work_id))
        {
            " (active)"
        } else {
            ""
        };
        if let Some(current) = &record.current {
            lines.push(format!(
                "  [{}] {}{marker}",
                record.uid,
                current.lifecycle.as_str()
            ));
            continue;
        }
        let Some(header) = &record.legacy else {
            continue;
        };
        let tip = header
            .tip_run()
            .map(|run| format!("  tip={}", work_status(run)))
            .unwrap_or_default();
        lines.push(format!(
            "  [{}] {}{marker}  runs={}{tip}  \"{}\"",
            header.work_id.0,
            header.state.as_str(),
            header.runs.len(),
            sanitize_status_text(&header.objective)
        ));
    }
    Ok(lines.join("\n"))
}

fn work_status(record: &crate::subagent::WorkRecord) -> &'static str {
    match &record.state {
        crate::subagent::WorkState::Running { .. } => "running",
        crate::subagent::WorkState::Terminal { result, .. } => result.terminal.status(),
    }
}

fn work_summary(record: &crate::subagent::WorkRecord) -> String {
    let profile = sanitize_status_text(&record.request.profile);
    let objective = sanitize_status_text(&record.request.prompt);
    let objective = if objective.chars().count() > 80 {
        let mut bounded: String = objective.chars().take(77).collect();
        bounded.push_str("...");
        bounded
    } else {
        objective
    };
    format!("{profile}  \"{objective}\"")
}

/// `/permissions` 的 headless 文本。
pub fn format_permissions(session: &AgentSession) -> String {
    let policy = session.permission_policy();
    let mode = policy
        .as_ref()
        .map(|policy| policy.mode.as_str().to_string())
        .unwrap_or_else(|| "off".to_string());
    let workspace_roots = policy
        .as_ref()
        .map(|policy| {
            policy
                .workspace_roots
                .iter()
                .map(|root| sanitize_status_text(&root.display().to_string()))
                .collect::<Vec<String>>()
                .join(", ")
        })
        .filter(|roots| !roots.is_empty())
        .unwrap_or_else(|| "(none)".to_string());
    let rules = policy.map(|policy| policy.rules).unwrap_or_default();

    let mut lines = Vec::new();
    lines.push("Permissions".to_string());
    lines.push(format!("  mode: {mode}"));
    lines.push(format!("  workspace roots: {workspace_roots}"));
    for (label, decision) in [
        ("allow", RuleDecision::Allow),
        ("ask", RuleDecision::Ask),
        ("deny", RuleDecision::Deny),
    ] {
        lines.push(format!("  {label}:"));
        let matching: Vec<&PermissionRule> = rules
            .iter()
            .filter(|rule| rule.decision() == decision)
            .collect();
        if matching.is_empty() {
            lines.push("    (none)".to_string());
        } else {
            for rule in matching {
                lines.push(format!(
                    "    {}",
                    sanitize_status_text(&display_rule_text(rule))
                ));
            }
        }
    }
    lines.push(format!(
        "  session approvals: {}",
        session.permission_session_allow_count()
    ));
    lines.join("\n")
}

/// `/tasks` 的 headless 文本。
pub async fn format_tasks(session: &AgentSession) -> Result<String, String> {
    if session.background_task_manager().is_none() {
        return Ok("Background tasks are not enabled for this session.".to_string());
    }
    let records = session
        .list_background_tasks()
        .await
        .map_err(|error| error.to_string())?;
    Ok(format_task_records(&records))
}

/// 把任务记录格式化成稳定文本（供 [`format_tasks`] 与测试复用）。
pub fn format_task_records(records: &[BackgroundTaskRecord]) -> String {
    let mut records: Vec<&BackgroundTaskRecord> = records.iter().collect();
    records.sort_by(|left, right| {
        left.created_at_ms
            .cmp(&right.created_at_ms)
            .then_with(|| left.task_id.cmp(&right.task_id))
    });
    if records.is_empty() {
        return "No background tasks.".to_string();
    }

    let mut lines = vec![format!("Background tasks ({}):", records.len())];
    for record in records {
        let status = record.status.as_str();
        let kind = task_kind_label(&record.tool);
        let description = sanitize_status_text(record.description.as_deref().unwrap_or(""));
        let task_id = sanitize_status_text(&record.task_id);
        let output = if shows_output_path(&record.tool) {
            format!("  output: {}", sanitize_status_text(&record.output_path))
        } else {
            String::new()
        };
        lines.push(format!(
            "  [{status}] {kind}  \"{description}\"  {task_id}{output}"
        ));
    }
    lines.join("\n")
}

/// `BackgroundTaskRecord.tool` → 展示类别。
fn task_kind_label(tool: &str) -> &str {
    match tool {
        "agent" | "task" | "subagent" => "agent",
        "bash" | "shell" | "execute_bash" | "powershell" => "shell",
        "monitor" | "monitors" => "monitor",
        other => other,
    }
}

/// 是否在文本里输出路径（与 qwen 的 tasksCommand 一致：只对 agent/shell）。
fn shows_output_path(tool: &str) -> bool {
    matches!(task_kind_label(tool), "agent" | "shell")
}

/// 规则的稳定展示文本。
fn display_rule_text(rule: &PermissionRule) -> String {
    rule.display_text()
}

/// 去掉 ANSI 转义与 C0/C1 控制字符，把换行/制表折叠成单个空格。
///
/// 任务描述、工具名与输出路径都来自进程/用户输入，直接拼进终端会允许注入转义序列。
/// 与 `/tasks` 面板的 `sanitize_task_text` 语义一致（面板版本在 interactive crate，
/// 这里不能反向依赖它）。
pub fn sanitize_status_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut pending_space = false;
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            match chars.peek() {
                // CSI：ESC [ ... 终止字节（@..~）。
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC/APC/PM：ESC ] | _ | ^ ... BEL 或 ST。
                Some(']') | Some('_') | Some('^') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if character.is_control() {
            if matches!(character, '\n' | '\r' | '\t' | '\u{000b}' | '\u{000c}')
                || character.is_whitespace()
            {
                pending_space = !output.is_empty();
            }
            continue;
        }
        if character.is_whitespace() {
            pending_space = !output.is_empty();
            continue;
        }
        if pending_space {
            output.push(' ');
            pending_space = false;
        }
        output.push(character);
    }
    output.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_commands_do_not_include_mcp_or_builtins() {
        assert!(is_panel_command("permissions"));
        assert!(is_panel_command("tasks"));
        assert!(!is_panel_command("mcp"));
        assert!(!is_panel_command("settings"));
        assert!(!is_panel_command("llama"));
    }

    #[test]
    fn sanitize_strips_ansi_and_controls() {
        let text = "\x1b[31mred\x1b[0m\nnext\tline\x07";
        assert_eq!(sanitize_status_text(text), "red next line");
    }

    #[test]
    fn task_kind_mapping_matches_panel() {
        assert_eq!(task_kind_label("bash"), "shell");
        assert_eq!(task_kind_label("agent"), "agent");
        assert_eq!(task_kind_label("monitor"), "monitor");
        assert_eq!(task_kind_label("custom"), "custom");
    }
}
