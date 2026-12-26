//! Recovery decisions belong to a specific foreground branch. Merely opening
//! a transcript must never be interpreted as a request to replay its tail.
use super::*;
use crate::approval_broker as broker;
use kiana_ai::types::ToolCall;

mod guard;
mod partial;
mod steps;

pub(in crate::agent_session) use guard::InterruptionGuardState;
pub(in crate::agent_session) use steps::RESTART_DRAFT;

const DISMISSED: &str = "kiana.interruption-dismissed";
pub const AUTO_CONTINUE_CUSTOM_TYPE: &str = "kiana.interruption-auto";

pub fn interrupted_continuation_prompt(task: &InterruptedTask) -> String {
    steps::continuation_prompt(task)
}

/// Snapshot for a local user interface. The original input is for editing only.
#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedTask {
    pub session: String,
    pub user_id: String,
    pub last_message: String,
    pub original: String,
    pub has_images: bool,
    pub steps: Vec<InterruptedStep>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedStep {
    pub tool: String,
    pub state: InterruptedState,
    pub summary: String,
    arguments: JsonValue,
}

impl InterruptedStep {
    pub fn new(
        tool: impl Into<String>,
        state: InterruptedState,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            tool: tool.into(),
            state,
            summary: summary.into(),
            arguments: JsonValue::Null,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedRestartDraft {
    pub text: String,
    pub has_images: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptedState {
    Completed,
    Failed,
    NotExecuted,
    Unknown,
}

impl InterruptedState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::NotExecuted => "not_executed",
            Self::Unknown => "unknown",
        }
    }
}

/// Only the immediately interrupted task participates. Do not pick up tool
/// receipts from earlier requests or from another Work.
fn tail(session: String, entries: &[SessionEntry]) -> Option<InterruptedTask> {
    let last = entries.iter().rfind(|e| e.message().is_some())?;
    let last_message = last.id().to_owned();
    let pending = match last.message()?.as_standard()? {
        Message::User(_) | Message::ToolResult(_) => true,
        Message::Assistant(a) => {
            a.stop_reason == StopReason::Error
                || a.stop_reason == StopReason::Aborted
                || a.content
                    .iter()
                    .any(|b| matches!(b, AssistantContentBlock::ToolCall(_)))
        }
        Message::System(_) => false,
    };
    if !pending || dismissed_after(entries, &last_message) {
        return None;
    }
    let start = entries.iter().rposition(|e| {
        matches!(
            e.message().and_then(AgentMessage::as_standard),
            Some(Message::User(_))
        )
    })?;
    let original = entries[start].message()?;
    let has_images = matches!(original.as_standard(),Some(Message::User(UserMessage {content:UserContent::Blocks(items),..})) if items.iter().any(|b|matches!(b,UserContentBlock::Image(_))));
    Some(InterruptedTask {
        session,
        user_id: entries[start].id().to_owned(),
        last_message,
        original: agent_message_text(original),
        has_images,
        steps: Vec::new(),
    })
}

fn dismissed_after(entries: &[SessionEntry], last_message: &str) -> bool {
    entries
        .iter()
        .rev()
        .take_while(|e| e.id() != last_message)
        .any(|e| {
            matches!(e, SessionEntry::Custom(c) if c.custom_type == DISMISSED && c.data.as_ref().and_then(JsonValue::as_str) == Some(last_message))
        })
}

fn find_task(branch: &[SessionEntry], session: String) -> Option<InterruptedTask> {
    let mut task = tail(session, branch)?;
    let start_pos = branch.iter().position(|e| e.id() == task.user_id)?;
    task.steps = steps::fold_steps(branch, start_pos);
    current(branch, &task).then_some(task)
}

fn restart_draft_from_branch(branch: &[SessionEntry]) -> Option<InterruptedRestartDraft> {
    let mut last_message: Option<&str> = None;
    for entry in branch.iter().rev() {
        if entry.message().is_some() {
            return None;
        }
        let SessionEntry::Custom(custom) = entry else {
            continue;
        };
        if custom.custom_type == DISMISSED {
            if last_message.is_some() {
                return None;
            }
            last_message = custom.data.as_ref()?.as_str();
            if last_message.is_none() {
                return None;
            }
        } else if custom.custom_type == RESTART_DRAFT
            && let Some(last_msg) = last_message
        {
            let data = custom.data.as_ref()?;
            if data["lastMessage"].as_str() == Some(last_msg) {
                return Some(InterruptedRestartDraft {
                    text: data.get("draft")?.as_str()?.to_owned(),
                    has_images: data
                        .get("hasImages")
                        .and_then(JsonValue::as_bool)
                        .unwrap_or(false),
                });
            }
        }
    }
    None
}

impl AgentSession {
    /// Return no prompt for an already dismissed, stale, busy or foreign branch.
    pub fn interrupted_task(&self) -> Option<InterruptedTask> {
        if self.is_streaming() || self.execution_refusal().is_some() {
            return None;
        }
        find_task(&self.core.branch(), self.session_id())
    }

    /// Persist a user dismissal without manufacturing a model answer. Repeating
    /// dismissal after the task is already superseded writes nothing.
    pub fn dismiss_interrupted_task(&self, task: &InterruptedTask) -> Result<(), String> {
        if self.session_id() != task.session
            || self.execution_refusal().is_some()
            || self.is_streaming()
        {
            return Err("会话状态已变化，请重新核对。".into());
        }
        self.core.with_session_mut(|manager| {
            let branch = manager.get_branch(None);
            if !current(&branch, task) {
                return Ok(false);
            }
            if dismissed_after(&branch, &task.last_message) {
                return Ok(false);
            }
            manager
                .append_custom_entry(
                    DISMISSED,
                    Some(JsonValue::String(task.last_message.clone())),
                )
                .map_err(|e| e.to_string())?;
            Ok::<bool, String>(true)
        })?;
        self.take_recovery_continuation();
        self.core.clear_stream_partial();
        self.clear_interruption_guard();
        Ok(())
    }

    /// Persist the restart draft before dismissing the interrupted task and
    /// hand the original text back for editing without a model request.
    pub fn restart_interrupted_task(&self, task: &InterruptedTask) -> Result<String, String> {
        if self.session_id() != task.session
            || self.execution_refusal().is_some()
            || self.is_streaming()
        {
            return Err("会话状态已变化，请重新核对。".into());
        }
        self.core
            .with_session_mut(|manager| -> Result<(), String> {
                let branch = manager.get_branch(None);
                if !current(&branch, task) {
                    return Err("会话记录已变化，请重新核对。".into());
                }
                manager
                    .append_custom_entry(
                        RESTART_DRAFT,
                        Some(serde_json::json!({
                            "v": 1,
                            "lastMessage": task.last_message,
                            "draft": task.original,
                            "hasImages": task.has_images,
                        })),
                    )
                    .map_err(|e| e.to_string())?;
                manager
                    .append_custom_entry(
                        DISMISSED,
                        Some(JsonValue::String(task.last_message.clone())),
                    )
                    .map_err(|e| e.to_string())?;
                Ok(())
            })?;
        self.take_recovery_continuation();
        self.core.clear_stream_partial();
        self.clear_interruption_guard();
        Ok(task.original.clone())
    }

    /// Return the persisted restart draft while no later message or other
    /// recovery decision has superseded it.
    pub fn interrupted_restart_draft(&self) -> Option<InterruptedRestartDraft> {
        restart_draft_from_branch(&self.core.branch())
    }

    pub fn interrupted_partial(&self, task: &InterruptedTask) -> Option<String> {
        if self.interrupted_task().as_ref() != Some(task) {
            return None;
        }
        partial::read_partial(&self.core, task)
    }

    /// 最近一次自定义恢复决定是「不用了」且晚于最后一条消息时返回 true（冷开提示用，只读）。
    pub fn interrupted_last_dismissed(&self) -> bool {
        let branch = self.core.branch();
        let Some(last) = branch.iter().rfind(|e| e.message().is_some()) else {
            return false;
        };
        dismissed_after(&branch, &last.id())
    }

    pub fn interruption_auto_budget_ok(&self, task: &InterruptedTask) -> bool {
        steps::auto_budget_ok_on_branch(&self.core.branch(), task)
    }

    pub fn record_auto_continue(&self, task: &InterruptedTask) -> Result<bool, String> {
        if self.session_id() != task.session
            || self.is_streaming()
            || self.execution_refusal().is_some()
        {
            return Ok(false);
        }
        let appended = self.core.with_session_mut(|manager| {
            manager
                .append_custom_if(
                    AUTO_CONTINUE_CUSTOM_TYPE,
                    serde_json::json!({"lastMessage": task.last_message}),
                    |manager| {
                        let branch = manager.get_branch(None);
                        current(&branch, task) && steps::auto_budget_ok_on_branch(&branch, task)
                    },
                )
                .map_err(|e| e.to_string())
        })?;
        if appended.is_none() {
            return Ok(false);
        }
        self.prepare_interrupted_task(task)?;
        Ok(true)
    }

    /// Scope the duplicate guard to a single, explicitly resumed run.
    pub fn prepare_interrupted_task(&self, task: &InterruptedTask) -> Result<(), String> {
        if self.session_id() != task.session
            || self.execution_refusal().is_some()
            || self.is_streaming()
        {
            return Err("会话状态已变化，请重新核对。".into());
        }
        self.core
            .with_session_mut(|manager| -> Result<(), String> {
                let branch = manager.get_branch(None);
                if find_task(&branch, task.session.clone()).as_ref() != Some(task)
                    || !current(&branch, task)
                {
                    return Err("会话记录已变化，请重新核对。".into());
                }
                Ok(())
            })?;
        *lock(&self.core.interruption_guard) = Some(InterruptionGuardState::new(task));
        self.take_recovery_continuation();
        self.core.clear_stream_partial();
        Ok(())
    }

    pub fn clear_interruption_guard(&self) {
        *lock(&self.core.interruption_guard) = None;
    }
}

pub(super) fn current(branch: &[SessionEntry], task: &InterruptedTask) -> bool {
    for entry in branch.iter().rev() {
        if entry.message().is_some() {
            return entry.id() == task.last_message;
        }
        if let SessionEntry::Custom(c) = entry
            && (c.custom_type == DISMISSED || c.custom_type == "kiana.recovery-replay")
            && c.data.as_ref().and_then(JsonValue::as_str) == Some(&task.last_message)
        {
            return false;
        }
    }
    false
}

pub(super) struct InterruptionScope<'a>(&'a Mutex<Option<InterruptionGuardState>>);

impl Drop for InterruptionScope<'_> {
    fn drop(&mut self) {
        lock(self.0).take();
    }
}

impl Core {
    /// Keep the guard armed for every attempt within this run.
    pub(super) fn interruption_scope(&self) -> InterruptionScope<'_> {
        InterruptionScope(&self.interruption_guard)
    }
}
