//! 会话计划工具及其输入校验。

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_config::settings::{PlanMode, PlanTracking, PlanningSettings};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_policy::PermissionMode;
use kiana_session_core::session_manager::SessionEntry;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::plan_state::{PLAN_STATE_ENTRY, entry_data, observe_entry};
use super::{
    AgentSessionEvent, Core, PlanStep, PlanStepStatus, SessionPlanState, lock, now_ms,
    run_on_session_thread,
};

#[path = "plan_approval.rs"]
mod plan_approval;
#[path = "plan_file.rs"]
mod plan_file;
#[path = "plan_prompt.rs"]
pub(super) mod plan_prompt;
#[path = "plan_reminder.rs"]
pub(super) mod plan_reminder;

pub(super) const UPDATE_PLAN_NAME: &str = "update_plan";
pub(super) const TODO_WRITE_NAME: &str = "TodoWrite";
const ENTER_PLAN_MODE_NAME: &str = "EnterPlanMode";
const EXIT_PLAN_MODE_NAME: &str = "ExitPlanMode";
const ENTER_SUCCESS: &str = "Entered plan mode. Explore the workspace and design a plan.";
const TODO_SUCCESS: &str = "Todos have been modified successfully. Ensure that you continue to use the todo list to track your progress. Please proceed with the current tasks if applicable";

#[derive(Clone, Copy)]
enum PlanTool {
    UpdatePlan,
    TodoWrite,
    Enter,
    Exit,
}

impl PlanTool {
    fn name(self) -> &'static str {
        match self {
            Self::UpdatePlan => UPDATE_PLAN_NAME,
            Self::TodoWrite => TODO_WRITE_NAME,
            Self::Enter => ENTER_PLAN_MODE_NAME,
            Self::Exit => EXIT_PLAN_MODE_NAME,
        }
    }

    fn schema(self) -> Value {
        // 通用工具校验器会强制转换类型并先于执行器报错。参数描述交给模型，严格校验
        // 由执行器完成，确保不会隐式转换输入，并保留计划工具的固定错误文案。
        match self {
            Self::UpdatePlan => json!({
                "type": "object",
                "required": ["plan"],
                "properties": {
                    "plan": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "description": "One ordered plan step.",
                            "required": ["step", "status"],
                            "properties": {
                                "step": {"type": "string", "minLength": 1, "description": "Short nonempty description of the plan step."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "blocked"], "description": "Current status: pending, in_progress, completed, or blocked."},
                                "activeForm": {"type": "string", "description": "Present-continuous label shown while the item is in progress, for example \"Reviewing the requirements\". Optional for update_plan steps."}
                            }
                        },
                        "description": "Required array of steps, in order. Each item has a nonempty step string, a status (pending, in_progress, completed, or blocked), and optionally an activeForm string. Use [] to clear the plan.",
                        "examples": [[{"step": "Review the requirements", "status": "in_progress"}]]
                    },
                    "explanation": {"type": "string", "description": "Optional string explaining the plan update."}
                }
            }),
            Self::TodoWrite => json!({
                "type": "object",
                "required": ["todos"],
                "properties": {
                    "todos": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "description": "One ordered todo item.",
                            "required": ["content", "status", "activeForm"],
                            "properties": {
                                "content": {"type": "string", "minLength": 1, "description": "Short nonempty description of the todo item."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"], "description": "Current status: pending, in_progress, or completed."},
                                "activeForm": {"type": "string", "description": "Present-continuous label shown while the item is in progress, for example \"Reviewing the requirements\". Required for TodoWrite items."}
                            }
                        },
                        "description": "Required array of todos, in order. Each item has nonempty content and activeForm strings and a status (pending, in_progress, or completed). Use [] to clear the list.",
                        "examples": [[{"content": "Review the requirements", "activeForm": "Reviewing the requirements", "status": "in_progress"}]]
                    }
                }
            }),
            Self::Enter | Self::Exit => json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        }
    }

    fn parse(self, params: &Value) -> Result<PlanUpdate, AgentToolError> {
        let (list, label, allowed) = match self {
            Self::UpdatePlan => ("plan", "step", &["plan", "explanation"][..]),
            Self::TodoWrite => ("todos", "content", &["todos"][..]),
            Self::Enter | Self::Exit => unreachable!("plan mode transitions have no steps"),
        };
        let args = strict_object(params, "arguments", allowed)?;
        let items = args
            .get(list)
            .and_then(Value::as_array)
            .ok_or_else(|| tool_error(format!("{list} must be an array")))?;
        let explanation = args
            .get("explanation")
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| tool_error("explanation must be a string"))
            })
            .transpose()?;
        let steps = items
            .iter()
            .map(|item| self.parse_step(item, label))
            .collect::<Result<_, _>>()?;
        Ok(PlanUpdate { steps, explanation })
    }

    fn parse_step(self, item: &Value, label: &str) -> Result<PlanStep, AgentToolError> {
        let fields = strict_object(item, label, &[label, "status", "activeForm"])?;
        let step = nonempty_string(fields, label)?;
        let status = fields
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| tool_error("status must be a string"))?;
        let status = PlanStepStatus::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == status)
            .filter(|candidate| {
                !matches!(self, Self::TodoWrite) || *candidate != PlanStepStatus::Blocked
            })
            .ok_or_else(|| match self {
                Self::UpdatePlan => tool_error(format!(
                    "unknown status {}; expected pending, in_progress, completed, blocked",
                    kiana_json::stringify(&Value::String(status.to_string()))
                )),
                Self::TodoWrite => {
                    tool_error("TodoWrite only supports pending, in_progress, completed")
                }
                Self::Enter | Self::Exit => unreachable!("plan mode transitions have no steps"),
            })?;
        let active_form = (matches!(self, Self::TodoWrite) || fields.contains_key("activeForm"))
            .then(|| nonempty_string(fields, "activeForm"))
            .transpose()?;
        Ok(PlanStep {
            step,
            status,
            active_form,
        })
    }
}

fn strict_object<'a>(
    value: &'a Value,
    label: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, AgentToolError> {
    let object = value
        .as_object()
        .ok_or_else(|| tool_error(format!("{label} must be an object")))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(tool_error(format!(
            "unknown field {}",
            kiana_json::stringify(&Value::String(key.clone()))
        )));
    }
    Ok(object)
}

fn nonempty_string(fields: &Map<String, Value>, key: &str) -> Result<String, AgentToolError> {
    let value = fields
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| tool_error(format!("{key} must be a string")))?;
    if value.trim().is_empty() {
        return Err(tool_error(format!("{key} must not be empty")));
    }
    Ok(value.to_string())
}

struct PlanUpdate {
    steps: Vec<PlanStep>,
    explanation: Option<String>,
}

impl PlanUpdate {
    fn validate(
        &self,
        previous: &[PlanStep],
        settings: &PlanningSettings,
    ) -> Result<(), AgentToolError> {
        let limit = settings.max_in_progress as usize;
        let active = self
            .steps
            .iter()
            .filter(|step| step.status == PlanStepStatus::InProgress)
            .count();
        if active > limit {
            let noun = if limit == 1 { "step" } else { "steps" };
            return Err(tool_error(format!(
                "at most {limit} {noun} may be in_progress"
            )));
        }
        if settings.require_reconcile {
            let mut completed: HashMap<&str, usize> = HashMap::new();
            for step in previous
                .iter()
                .filter(|step| step.status == PlanStepStatus::Completed)
            {
                *completed.entry(&step.step).or_default() += 1;
            }
            // 同名步骤可以并存。先抵扣仍然完成的项，再检查剩余的同名未完成项。
            for step in self
                .steps
                .iter()
                .filter(|step| step.status == PlanStepStatus::Completed)
            {
                if let Some(count) = completed.get_mut(step.step.as_str()) {
                    *count = count.saturating_sub(1);
                }
            }
            if self.steps.iter().any(|step| {
                step.status != PlanStepStatus::Completed
                    && completed
                        .get(step.step.as_str())
                        .is_some_and(|count| *count > 0)
            }) {
                return Err(tool_error(
                    "completed steps cannot be reverted when requireReconcile is true",
                ));
            }
        }
        Ok(())
    }
}

struct PlanToolExecute {
    core: Weak<Core>,
    tool: PlanTool,
}

impl ToolDefinitionExecute for PlanToolExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        let tool = self.tool;
        let core = self.core.clone();
        let signal = signal.cloned();
        Box::pin(async move {
            if matches!(tool, PlanTool::Exit) {
                strict_object(&params, "arguments", &[])?;
                return plan_approval::exit_on_session_thread(core, signal.unwrap_or_default())
                    .await
                    .map(plan_tool_result);
            }
            let update = match tool {
                PlanTool::Enter => {
                    strict_object(&params, "arguments", &[])?;
                    None
                }
                _ => Some(tool.parse(&params)?),
            };
            run_on_session_thread(async move {
                if signal.as_ref().is_some_and(CancellationToken::is_cancelled) {
                    let message = if update.is_some() {
                        "Plan update was cancelled"
                    } else {
                        "Entering plan mode was cancelled"
                    };
                    return Err(tool_error(message));
                }
                let core = core
                    .upgrade()
                    .ok_or_else(|| tool_error("The session has been dropped"))?;
                match update {
                    Some(update) => core.update_plan(tool, update),
                    None => core.enter_plan_mode(),
                }
            })
            .await
            .ok_or_else(|| tool_error("The session thread is unavailable"))?
        })
    }
}

impl super::AgentSession {
    /// 进入计划模式（与 `EnterPlanMode` 工具语义一致，供 `/plan` 与 Shift+Tab 调用）。
    pub fn enter_plan_mode(&self) -> Result<(), AgentToolError> {
        self.core.enter_plan_mode().map(|_| ())
    }

    /// 写回外部编辑器修改后的计划正文；内容未变化时不追加条目并返回 `false`。
    pub fn save_plan_content_edit(
        &self,
        path: Option<String>,
        content: String,
    ) -> Result<bool, AgentToolError> {
        self.core.save_plan_content_edit(path, content, None, None)
    }

    /// Save an inline plan edit only if the active plan still has the reviewed revision.
    pub fn save_reviewed_plan(
        &self,
        revision: u64,
        content: String,
    ) -> Result<bool, AgentToolError> {
        self.core
            .save_plan_content_edit(None, content, None, Some(revision))
    }

    /// Whether the current definition for a plan tool is the actual built-in executor.
    /// Same-name SDK or extension tools are excluded from ACP plan projection.
    pub fn is_builtin_plan_tool(&self, name: &str) -> bool {
        self.core.is_builtin_plan_tool(name)
    }
}

impl Core {
    /// Returns the stable identity for a built-in plan-tool slot when the current base
    /// definitions are session-owned. Rebuilding the definitions keeps this token, while
    /// a same-name SDK or extension entry is deliberately assigned no token.
    pub(super) fn builtin_plan_tool_identity_for(&self, name: &str) -> Option<Arc<()>> {
        if matches!(name, UPDATE_PLAN_NAME | TODO_WRITE_NAME) && self.base_tools_override.is_none()
        {
            Some(Arc::clone(&self.builtin_plan_tool_identity))
        } else {
            None
        }
    }

    /// Returns true when the active definition belongs to the stable built-in plan-tool slot.
    /// Same-name SDK/extension tools are intentionally excluded from ACP plan projection, even
    /// when their call succeeds. The active entry may be from before a pending rebuild, so this
    /// must compare the slot identity rather than the freshly rebuilt executor address.
    pub(super) fn is_builtin_plan_tool(&self, name: &str) -> bool {
        if !matches!(name, UPDATE_PLAN_NAME | TODO_WRITE_NAME) || self.base_tools_override.is_some()
        {
            return false;
        }
        lock(&self.tool_definitions)
            .get(name)
            .and_then(|entry| entry.builtin_plan_tool_identity.as_ref())
            .is_some_and(|identity| Arc::ptr_eq(identity, &self.builtin_plan_tool_identity))
    }

    pub(super) fn plan_session_tool_definitions(
        &self,
        settings: &PlanningSettings,
    ) -> impl Iterator<Item = ToolDefinition> {
        let tracking = match settings.tracking {
            PlanTracking::UpdatePlan => Some(PlanTool::UpdatePlan),
            PlanTracking::TodoWrite => Some(PlanTool::TodoWrite),
            PlanTracking::TaskTools | PlanTracking::Off => None,
        };
        let enabled = settings.plan_mode != PlanMode::Off;
        [
            tracking,
            enabled.then_some(PlanTool::Enter),
            enabled.then_some(PlanTool::Exit),
        ]
        .into_iter()
        .flatten()
        .map(|tool| self.plan_tool_definition(tool))
    }

    fn plan_tool_definition(&self, tool: PlanTool) -> ToolDefinition {
        let name = tool.name();
        let description = match tool {
            PlanTool::UpdatePlan => {
                "Replace the session plan with an ordered list of steps and their current statuses."
            }
            PlanTool::TodoWrite => {
                "Replace the session todo list to track your progress. The list clears when all items are completed."
            }
            PlanTool::Enter => "Enter plan mode to explore the workspace without making edits.",
            PlanTool::Exit => {
                "Request approval for the current plan and exit plan mode when approved."
            }
        };
        ToolDefinition {
            name: name.to_string(),
            label: name.to_string(),
            description: description.to_string(),
            parameters: tool.schema(),
            prompt_snippet: None,
            prompt_guidelines: None,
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
            execution_mode: Some(kiana_agent_core::types::ToolExecutionMode::Sequential),
            execute: Arc::new(PlanToolExecute {
                core: lock(&self.self_ref).clone(),
                tool,
            }),
            #[cfg(feature = "tui")]
            render_call: None,
            #[cfg(feature = "tui")]
            render_result: None,
        }
    }

    fn update_plan(
        &self,
        tool: PlanTool,
        mut update: PlanUpdate,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        let settings = self.settings_manager.get_planning_settings();
        let mut current = lock(&self.plan_state);
        update.validate(&current.steps, &settings)?;
        if matches!(tool, PlanTool::TodoWrite)
            && update
                .steps
                .iter()
                .all(|step| step.status == PlanStepStatus::Completed)
        {
            update.steps.clear();
        }

        let mut next = current.clone();
        next.advance_revision(now_ms())
            .ok_or_else(|| tool_error("Plan revision limit reached"))?;
        next.steps = update.steps;
        next.explanation = update.explanation;
        let mode = if next.plan_mode {
            settings.plan_mode
        } else {
            PlanMode::Off
        };
        let entry = self.persist_plan_state(&mut current, &next, mode)?;
        drop(current);
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(plan_tool_result(match tool {
            PlanTool::UpdatePlan => "Plan updated",
            PlanTool::TodoWrite => TODO_SUCCESS,
            PlanTool::Enter | PlanTool::Exit => unreachable!("plan mode transitions have no steps"),
        }))
    }

    fn enter_plan_mode(&self) -> Result<AgentToolResult<Value>, AgentToolError> {
        let mode = self.settings_manager.get_planning_settings().plan_mode;
        if mode == PlanMode::Off {
            return Err(tool_error("Plan mode is disabled"));
        }
        let permission_mode = lock(&self.permissions)
            .as_ref()
            .map_or(PermissionMode::Default, |engine| engine.mode());
        if permission_mode.is_bypass() {
            return Err(tool_error(
                "Plan mode is not available while bypass permissions is active",
            ));
        }
        let mut current = lock(&self.plan_state);
        let entry = if current.plan_mode {
            None
        } else {
            let mut next = current.clone();
            next.advance_revision(now_ms())
                .ok_or_else(|| tool_error("Plan revision limit reached"))?;
            next.plan_mode = true;
            next.pre_plan_mode = Some(permission_mode);
            next.approved = false;
            self.persist_plan_state(&mut current, &next, mode)?
        };
        drop(current);
        if permission_mode != PermissionMode::ReadOnly {
            self.set_permission_mode(PermissionMode::ReadOnly);
        }
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(plan_tool_result(ENTER_SUCCESS))
    }

    fn save_plan_content_edit(
        &self,
        path: Option<String>,
        content: String,
        file_session_id: Option<&str>,
        reviewed_revision: Option<u64>,
    ) -> Result<bool, AgentToolError> {
        let mut current = lock(&self.plan_state);
        if reviewed_revision
            .is_some_and(|revision| !current.plan_mode || current.revision != revision)
        {
            return Err(tool_error("Plan changed since it was opened"));
        }
        let unchanged = current.content.as_deref() == Some(content.as_str());
        if let Some(session_id) = file_session_id {
            if unchanged || plan_file::render_plan(&current, session_id) == content {
                return Ok(false);
            }
        } else if unchanged && (path.is_none() || current.path == path) {
            return Ok(false);
        }
        let mut next = current.clone();
        if let Some(session_id) = file_session_id {
            next.plan_id = Some(plan_file::plan_id(&current, session_id).to_owned());
        }
        next.advance_revision(now_ms())
            .ok_or_else(|| tool_error("Plan revision limit reached"))?;
        next.content = Some(content);
        if let Some(path) = path {
            next.path = Some(path);
        }
        let mode = if next.plan_mode {
            self.settings_manager.get_planning_settings().plan_mode
        } else {
            PlanMode::Off
        };
        let entry = self.persist_plan_state(&mut current, &next, mode)?;
        drop(current);
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(true)
    }

    fn persist_plan_state(
        &self,
        current: &mut SessionPlanState,
        next: &SessionPlanState,
        mode: PlanMode,
    ) -> Result<Option<SessionEntry>, AgentToolError> {
        let data = entry_data(next, mode).map_err(|error| tool_error(error.to_string()))?;
        let entry = self.with_session_mut(|manager| {
            let id = manager.append_custom_entry(PLAN_STATE_ENTRY, Some(data.clone()))?;
            Ok::<_, kiana_session_core::session_manager::SessionManagerError>(
                manager.get_entry(&id).cloned(),
            )
        });
        let entry = entry.map_err(|error| {
            self.record_persistence_error(&error);
            tool_error(format!("Failed to persist plan state: {error}"))
        })?;
        observe_entry(current, PLAN_STATE_ENTRY, Some(&data));
        Ok(entry)
    }
}

fn plan_tool_result(text: &str) -> AgentToolResult<Value> {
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

fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
    use indexmap::IndexMap;
    use kiana_config::settings::schema::Settings;

    #[tokio::test]
    async fn builtin_plan_tool_identity_survives_pending_rebuild() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_string_lossy().into_owned();
        let settings = kiana_config::settings::SettingsManager::in_memory(Settings {
            extra: IndexMap::from([(
                "planning".to_owned(),
                serde_json::json!({"tracking": "update_plan"}),
            )]),
            ..Default::default()
        });

        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.clone()),
                    agent_dir: Some(cwd.clone()),
                    session_manager: Some(
                        kiana_session_core::session_manager::SessionManager::in_memory(
                            &cwd, None, None,
                        )
                        .unwrap(),
                    ),
                    settings_manager: Some(settings),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;

                assert!(session.is_builtin_plan_tool(UPDATE_PLAN_NAME));
                let active_before_rebuild = lock(&session.core.tool_definitions)
                    .get(UPDATE_PLAN_NAME)
                    .unwrap()
                    .definition
                    .execute
                    .clone();
                session
                    .core
                    .is_agent_run_active
                    .store(true, Ordering::SeqCst);
                session.core.rebuild_builtin_tool_definitions();
                session
                    .core
                    .is_agent_run_active
                    .store(false, Ordering::SeqCst);

                let base_after_rebuild = lock(&session.core.base_tool_definitions)
                    .get(UPDATE_PLAN_NAME)
                    .unwrap()
                    .execute
                    .clone();
                assert!(
                    !Arc::ptr_eq(&active_before_rebuild, &base_after_rebuild),
                    "rebuild must replace the base executor"
                );
                assert!(
                    session.core.pending_tool_refresh.load(Ordering::SeqCst),
                    "an active run must leave the registry stale until its safe refresh point"
                );
                assert!(session.is_builtin_plan_tool(UPDATE_PLAN_NAME));
                session
                    .core
                    .pending_tool_refresh
                    .store(false, Ordering::SeqCst);
                session.dispose();
            })
            .await;
    }
}
