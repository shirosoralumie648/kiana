//! Repeat guard for a manually or automatically continued interrupted task.

use super::*;
use std::collections::HashMap;

const BLOCK_MESSAGE: &str = "This operation was already completed or may have run before interruption. Do not repeat it. Verify the current result with a read-only check or ask the user.";

#[derive(Debug)]
pub struct InterruptionGuardState {
    pub task: InterruptedTask,
    pub unknown_attempts: HashMap<String, u32>,
}

impl InterruptionGuardState {
    pub fn new(task: &InterruptedTask) -> Self {
        Self {
            task: task.clone(),
            unknown_attempts: HashMap::new(),
        }
    }
}

fn is_readonly(tool: &str) -> bool {
    matches!(tool, "read" | "grep" | "ls" | "find" | "glob")
}

fn effect_key(tool: &str, args: &JsonValue) -> Option<String> {
    if is_readonly(tool) {
        return None;
    }
    let (field, value) = match tool {
        "bash" | "powershell" => ("command", args.get("command")),
        "write" | "write_file" | "edit" | "multi_edit" | "notebook_edit" | "create_file"
        | "delete_file" => {
            let primary = args.get("path");
            if primary.and_then(JsonValue::as_str).is_some() {
                ("path", primary)
            } else {
                ("path", args.get("file_path"))
            }
        }
        "apply_patch" | "patch" => ("patch", args.get("patch")),
        _ => ("", None),
    };
    if let Some(text) = value.and_then(JsonValue::as_str) {
        return Some(format!("{field}:{}", text.trim()));
    }
    Some(kiana_json::stringify(args))
}

fn effect_matches(step: &InterruptedStep, tool: &str, args: &JsonValue) -> bool {
    if step.tool != tool || is_readonly(tool) {
        return false;
    }
    match (effect_key(tool, &step.arguments), effect_key(tool, args)) {
        (Some(before), Some(now)) => before == now,
        _ => step.arguments == *args,
    }
}

impl Core {
    pub(in crate::agent_session) fn interrupted_repeat_block(
        &self,
        tool: &str,
        args: &JsonValue,
    ) -> Option<String> {
        let mut guard = lock(&self.interruption_guard);
        let state = guard.as_mut()?;
        let mut unknown_seen = false;
        for step in &state.task.steps {
            if step.state == InterruptedState::Completed && effect_matches(step, tool, args) {
                return Some(BLOCK_MESSAGE.to_owned());
            }
            if step.state == InterruptedState::Unknown && effect_matches(step, tool, args) {
                unknown_seen = true;
            }
        }
        if !unknown_seen {
            return None;
        }
        let key = format!("{}\0{}", tool, effect_key(tool, args).unwrap_or_default());
        let attempts = state.unknown_attempts.entry(key).or_insert(0);
        if *attempts == 0 {
            *attempts = 1;
            return Some(BLOCK_MESSAGE.to_owned());
        }
        None
    }
}
