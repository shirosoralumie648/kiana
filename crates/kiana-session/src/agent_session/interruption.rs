//! Recovery decisions belong to a specific foreground branch. Merely opening
//! a transcript must never be interpreted as a request to replay its tail.
use super::*;

const DISMISSED: &str = "kiana.interruption-dismissed";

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
    arguments: JsonValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptedState {
    Completed,
    Failed,
    Unknown,
}

/// Only the immediately interrupted task participates. Do not pick up tool
/// receipts from earlier requests or from another Work.
fn tail(session: String, entries: &[SessionEntry]) -> Option<InterruptedTask> {
    let last = entries.iter().rfind(|e| e.message().is_some())?;
    let last_message = last.id().to_owned();
    let pending = match last.message()?.as_standard()? {
        Message::User(_) | Message::ToolResult(_) => true,
        Message::Assistant(a) => a
            .content
            .iter()
            .any(|b| matches!(b, AssistantContentBlock::ToolCall(_))),
        Message::System(_) => false,
    };
    if !pending || entries.iter().rev().take_while(|e|e.id()!=last_message).any(|e| {
        matches!(e,SessionEntry::Custom(c) if c.custom_type==DISMISSED && c.data.as_ref().and_then(JsonValue::as_str)==Some(&last_message))
    }) {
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
    let mut steps = Vec::<InterruptedStep>::new();
    let mut indices = std::collections::HashMap::new();
    for entry in &entries[start + 1..] {
        match entry.message().and_then(AgentMessage::as_standard) {
            Some(Message::Assistant(a)) => {
                for block in &a.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        indices.insert(&call.id, steps.len());
                        steps.push(InterruptedStep {
                            tool: call.name.clone(),
                            state: InterruptedState::Unknown,
                            arguments: JsonValue::Object(
                                call.arguments.clone().into_iter().collect(),
                            ),
                        });
                    }
                }
            }
            Some(Message::ToolResult(result)) => {
                if let Some(index) = indices.get(&result.tool_call_id) {
                    steps[*index].state = if result
                        .details
                        .as_ref()
                        .is_some_and(|d| d["kianaRecovery"]["synthesized"] == true)
                    {
                        InterruptedState::Unknown
                    } else if result.is_error {
                        InterruptedState::Failed
                    } else {
                        InterruptedState::Completed
                    };
                }
            }
            _ => {}
        }
    }
    Some(InterruptedTask {
        session,
        user_id: entries[start].id().to_owned(),
        last_message,
        original: agent_message_text(original),
        has_images,
        steps,
    })
}

impl AgentSession {
    /// Return no prompt for an already dismissed, stale, busy or foreign branch.
    pub fn interrupted_task(&self) -> Option<InterruptedTask> {
        if self.is_streaming() || self.execution_refusal().is_some() {
            return None;
        }
        let entries = self.foreground_entries();
        let task = tail(self.session_id(), &entries)?;
        // Context projection can omit custom records. Also check the persisted
        // branch so dismissal survives closing and reopening the application.
        let branch = self.core.branch();
        if !current(&branch, &task) {
            return None;
        }
        Some(task)
    }

    /// Persist a user dismissal without manufacturing a model answer.
    pub fn dismiss_interrupted_task(&self, task: &InterruptedTask) -> Result<(), String> {
        if self.session_id() != task.session
            || self.execution_refusal().is_some()
            || self.is_streaming()
        {
            return Err("会话状态已变化，请重新核对。".into());
        }
        self.core.with_session_mut(|manager| {
            if !current(&manager.get_branch(None), task) {
                return Err("会话记录已变化，请重新核对。".to_owned());
            }
            manager
                .append_custom_entry(
                    DISMISSED,
                    Some(JsonValue::String(task.last_message.clone())),
                )
                .map_err(|e| e.to_string())?;
            Ok::<(), String>(())
        })?;
        self.take_recovery_continuation();
        Ok(())
    }

    /// Scope the duplicate guard to a single, explicitly resumed run.
    pub fn prepare_interrupted_task(&self, task: &InterruptedTask) -> Result<(), String> {
        if self.interrupted_task().as_ref() != Some(task) {
            return Err("会话记录已变化，请重新核对。".into());
        }
        *lock(&self.core.interruption_guard) = Some(task.clone());
        self.take_recovery_continuation();
        Ok(())
    }

    pub fn clear_interruption_guard(&self) {
        *lock(&self.core.interruption_guard) = None;
    }
}

fn current(branch: &[SessionEntry], task: &InterruptedTask) -> bool {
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

pub(super) struct InterruptionScope<'a>(&'a Mutex<Option<InterruptedTask>>);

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

    pub(super) fn repeated_interrupted_operation(&self, tool: &str, args: &JsonValue) -> bool {
        let guard = lock(&self.interruption_guard);
        guard
            .as_ref()
            .is_some_and(|task| task.steps.iter().any(|step| step.blocks(tool, args)))
    }
}

impl InterruptedStep {
    // Compare the effect-bearing field for shell and file tools. Changing a
    // timeout or description does not make a repeated command a new action.
    fn blocks(&self, tool: &str, args: &JsonValue) -> bool {
        if self.tool != tool || matches!(tool, "read" | "grep" | "ls" | "find" | "glob") {
            return false;
        }
        if &self.arguments == args {
            return true;
        }
        let field = match tool {
            "bash" | "powershell" => "command",
            "write" | "write_file" | "edit" | "multi_edit" | "notebook_edit" | "create_file"
            | "delete_file" => "path",
            "apply_patch" | "patch" => "patch",
            _ => return false,
        };
        self.arguments
            .get(field)
            .and_then(JsonValue::as_str)
            .is_some_and(|before| {
                args.get(field)
                    .and_then(JsonValue::as_str)
                    .is_some_and(|now| before.trim() == now.trim())
            })
    }
}
