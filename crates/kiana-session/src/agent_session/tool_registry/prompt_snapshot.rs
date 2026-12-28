//! 会话级系统提示词与工具表快照。
//!
//! 一个会话只在首次请求时编译并固化系统提示词与工具顺序；后续请求复用同一前缀，
//! 变化（Git 状态、规则文件、技能、新工具等）只以末尾短说明告知模型。

use std::collections::HashSet;
use std::path::Path;

use kiana_resources::system_prompt::LayeredSystemPrompt;
use kiana_session_core::session_manager::SessionEntry;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::*;

pub(crate) const PROMPT_SNAPSHOT_ENTRY: &str = "kiana.prompt.snapshot";
const SCHEMA_VERSION: u32 = 1;
const MAX_PROMPT_REVISION: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Default)]
pub(crate) struct PromptSnapshotState {
    pub(crate) loaded: bool,
    pub(crate) frozen: bool,
    pub(crate) revision: u64,
    pub(crate) snapshot: Option<PromptSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PromptSnapshot {
    pub(crate) schema_version: u32,
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) sections: Vec<PromptSection>,
    #[serde(default)]
    pub(crate) tool_names: Vec<String>,
    #[serde(default)]
    pub(crate) git_status: Option<String>,
    #[serde(default)]
    pub(crate) instructions: Vec<PromptInstruction>,
    #[serde(default)]
    pub(crate) skills_section: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PromptSection {
    pub(crate) name: String,
    pub(crate) content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PromptInstruction {
    pub(crate) path: String,
    pub(crate) content: String,
}

fn decode_snapshot(data: Option<&Value>) -> Result<PromptSnapshot, String> {
    let invalid = || "invalid prompt snapshot data".to_string();
    let data = data.filter(|data| data.is_object()).ok_or_else(invalid)?;
    let version = data
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    if version != u64::from(SCHEMA_VERSION) {
        return Err(format!("unsupported schemaVersion {version}"));
    }
    let snapshot = PromptSnapshot::deserialize(data).map_err(|_| invalid())?;
    if snapshot.revision == 0 || snapshot.revision > MAX_PROMPT_REVISION {
        return Err(invalid());
    }
    Ok(snapshot)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push_str("\n...(truncated)");
        out
    }
}

fn line_range(start: usize, end: usize) -> String {
    if start == end {
        format!("line {start}")
    } else {
        format!("lines {start}-{end}")
    }
}

fn changed_lines(old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let new_end = new_lines.len() - suffix;
    let old_end = old_lines.len() - suffix;
    if new_end > prefix {
        let range = line_range(prefix + 1, new_end);
        format!(
            "{range}:\n{}",
            truncate_chars(&new_lines[prefix..new_end].join("\n"), 4000)
        )
    } else if old_end > prefix {
        format!("removed {}", line_range(prefix + 1, old_end))
    } else {
        String::new()
    }
}

fn split_skill_reminder(text: Option<&str>) -> (String, Option<String>) {
    let Some(text) = text else {
        return (String::new(), None);
    };
    if let Some(start) = text.find("<skill_change_reminders>") {
        let base = text[..start].trim_end().to_string();
        let reminder = text[start..].trim().to_string();
        (base, (!reminder.is_empty()).then_some(reminder))
    } else {
        (text.trim_end().to_string(), None)
    }
}

fn update_git_status_note(
    snapshot: &mut PromptSnapshot,
    current: &LayeredSystemPrompt,
    notes: &mut Vec<String>,
) -> bool {
    let new_git_status = current.sections.get("git_status").cloned();
    if new_git_status == snapshot.git_status {
        return false;
    }
    match &new_git_status {
        Some(text) => notes.push(format!(
            "Git status changed:\n{}",
            truncate_chars(text, 4000)
        )),
        None => notes.push("Git status is no longer included.".to_string()),
    }
    snapshot.git_status = new_git_status;
    true
}

fn update_skills_note(
    snapshot: &mut PromptSnapshot,
    current: &LayeredSystemPrompt,
    notes: &mut Vec<String>,
) -> bool {
    let (skills_base, skills_reminder) =
        split_skill_reminder(current.sections.get("skills").map(String::as_str));
    let old_skills = snapshot.skills_section.clone().unwrap_or_default();
    if skills_base == old_skills {
        if let Some(reminder) = skills_reminder {
            notes.push(reminder);
        }
        return false;
    }
    if skills_base.is_empty() {
        notes.push("Available skills were removed.".to_string());
        snapshot.skills_section = None;
    } else {
        notes.push(format!(
            "Available skills changed:\n{}",
            truncate_chars(&skills_base, 4000)
        ));
        snapshot.skills_section = Some(skills_base);
    }
    true
}

fn update_sections_notes(
    snapshot: &mut PromptSnapshot,
    current: &LayeredSystemPrompt,
    notes: &mut Vec<String>,
) -> bool {
    let old_sections: HashMap<String, String> = snapshot
        .sections
        .iter()
        .map(|section| (section.name.clone(), section.content.clone()))
        .collect();
    let mut changed = false;
    for (name, content) in &current.sections {
        if name == "git_status" || name == "skills" {
            continue;
        }
        match old_sections.get(name) {
            Some(old) if old == content => {}
            Some(_) => {
                notes.push(format!(
                    "System section {name} changed:\n{}",
                    truncate_chars(content, 4000)
                ));
                changed = true;
            }
            None => {
                notes.push(format!(
                    "System section {name} added:\n{}",
                    truncate_chars(content, 4000)
                ));
                changed = true;
            }
        }
    }
    for name in old_sections.keys() {
        if name != "git_status" && name != "skills" && !current.sections.contains_key(name) {
            notes.push(format!("System section {name} removed."));
            changed = true;
        }
    }
    snapshot.sections = current
        .sections
        .iter()
        .map(|(name, content)| PromptSection {
            name: name.clone(),
            content: content.clone(),
        })
        .collect();
    changed
}

fn update_tool_notes(
    snapshot: &mut PromptSnapshot,
    options: &NormalizedBuildSystemPromptOptions,
    notes: &mut Vec<String>,
) -> bool {
    let old_tools: HashSet<String> = snapshot.tool_names.iter().cloned().collect();
    let current_tools: HashSet<String> = options.selected_tools.iter().cloned().collect();
    let added: Vec<String> = options
        .selected_tools
        .iter()
        .filter(|name| !old_tools.contains(*name))
        .cloned()
        .collect();
    let removed: Vec<String> = snapshot
        .tool_names
        .iter()
        .filter(|name| !current_tools.contains(*name))
        .cloned()
        .collect();
    if !added.is_empty() {
        notes.push(format!("New tools available: {}", added.join(", ")));
    }
    if !removed.is_empty() {
        notes.push(format!("Tools removed: {}", removed.join(", ")));
    }
    let changed = snapshot.tool_names != options.selected_tools;
    if changed {
        snapshot.tool_names = options.selected_tools.clone();
    }
    changed
}

impl Core {
    pub(crate) fn attach_prompt_overlays(&self, context: &mut AgentContext) {
        let memory_overlays: Vec<AgentMessage> = lock(&self.pending_memory_contexts)
            .iter()
            .map(|pending| pending.message.clone())
            .collect();
        let instruction_overlays: Vec<PendingMemoryContext> =
            lock(&self.pending_instruction_overlays)
                .iter()
                .cloned()
                .collect();
        for overlay in memory_overlays {
            let key = message_key(&overlay);
            if !context
                .messages
                .iter()
                .any(|message| message_key(message) == key)
            {
                context.messages.push(overlay);
            }
        }
        if !instruction_overlays.is_empty() {
            self.attach_instruction_overlays(context, instruction_overlays);
        }
        lock(&self.rules).clear_pending_visible();
    }

    fn attach_instruction_overlays(
        &self,
        context: &mut AgentContext,
        overlays: Vec<PendingMemoryContext>,
    ) {
        let mut canonical_keys: HashSet<String> =
            self.projection().messages.iter().map(message_key).collect();
        for pending in overlays {
            let key = message_key(&pending.message);
            let present = context
                .messages
                .iter()
                .any(|message| message_key(message) == key);
            if !present {
                context.messages.push(pending.message.clone());
            }
            let persist = pending.message_key.starts_with("instruction:")
                || pending.message_key.starts_with("prompt-note:");
            if !persist {
                continue;
            }
            if !canonical_keys.contains(&key) {
                match self
                    .with_session_mut(|manager| manager.append_message(pending.message.clone()))
                {
                    Ok(_) => {
                        canonical_keys.insert(key.clone());
                    }
                    Err(error) => self.record_persistence_error(&error),
                }
            }
            if !present
                && !self
                    .agent
                    .messages()
                    .iter()
                    .any(|message| message_key(message) == key)
            {
                self.agent.push_message(pending.message.clone());
            }
        }
    }

    pub(crate) fn ensure_prompt_snapshot_loaded(&self) {
        if lock(&self.prompt_snapshot).loaded {
            return;
        }
        let entries = self.branch();
        let mut best: Option<PromptSnapshot> = None;
        for entry in entries {
            let SessionEntry::Custom(custom) = entry else {
                continue;
            };
            if custom.custom_type != PROMPT_SNAPSHOT_ENTRY {
                continue;
            }
            match decode_snapshot(custom.data.as_ref()) {
                Ok(snapshot)
                    if best
                        .as_ref()
                        .is_none_or(|current| snapshot.revision >= current.revision) =>
                {
                    best = Some(snapshot);
                }
                Ok(_) => {}
                Err(reason) => kiana_core::tracing::warn!(
                    target: "kiana::prompt_snapshot",
                    "{}: {reason}",
                    PROMPT_SNAPSHOT_ENTRY
                ),
            }
        }
        let mut state = lock(&self.prompt_snapshot);
        if state.loaded {
            return;
        }
        state.loaded = true;
        if let Some(snapshot) = best {
            state.revision = snapshot.revision;
            state.snapshot = Some(snapshot);
            state.frozen = true;
        }
    }

    pub(crate) fn prompt_snapshot_frozen(&self) -> bool {
        let state = lock(&self.prompt_snapshot);
        state.loaded && state.frozen && state.snapshot.is_some()
    }

    /// Start a new prompt prefix after compaction has replaced the visible
    /// history. Runtime permission and tool changes intentionally leave the
    /// existing prefix frozen and are handled by append-only notes.
    pub(crate) fn reset_prompt_snapshot(&self) {
        let mut state = lock(&self.prompt_snapshot);
        if state.loaded && state.snapshot.is_some() {
            state.frozen = false;
        }
    }

    pub(crate) fn order_tools_with_prompt_snapshot(&self, tools: Vec<AgentTool>) -> Vec<AgentTool> {
        let Some(order) = lock(&self.prompt_snapshot)
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.tool_names.clone())
        else {
            return tools;
        };
        let mut remaining = tools;
        let mut ordered = Vec::with_capacity(remaining.len());
        for name in order {
            if let Some(index) = remaining.iter().position(|tool| tool.name == name) {
                ordered.push(remaining.remove(index));
            }
        }
        ordered.extend(remaining);
        ordered
    }

    fn read_instruction_file(&self, path: &str) -> Option<String> {
        let path = Path::new(path);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            Path::new(&self.cwd).join(path)
        };
        std::fs::read_to_string(resolved).ok()
    }

    fn instruction_baselines(&self) -> Vec<PromptInstruction> {
        if self.resource_loader_id.and_then(lookup_loader).is_none() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut instructions: Vec<PromptInstruction> = Vec::new();
        for file in self.instruction_snapshot().files {
            if !seen.insert(file.path.clone()) {
                continue;
            }
            let content = self
                .read_instruction_file(&file.path)
                .unwrap_or(file.content);
            instructions.push(PromptInstruction {
                path: file.path,
                content,
            });
        }
        instructions.sort_by(|left, right| left.path.cmp(&right.path));
        instructions
    }

    fn update_instruction_notes(
        &self,
        snapshot: &mut PromptSnapshot,
        notes: &mut Vec<String>,
    ) -> bool {
        let old_instructions: HashMap<String, String> = snapshot
            .instructions
            .iter()
            .map(|instruction| (instruction.path.clone(), instruction.content.clone()))
            .collect();
        let mut next_instructions = Vec::new();
        let mut changed = false;
        for instruction in self.instruction_baselines() {
            match old_instructions.get(&instruction.path) {
                Some(old) if old == &instruction.content => {}
                Some(old) => {
                    let diff = changed_lines(old, &instruction.content);
                    if !diff.is_empty() {
                        notes.push(format!(
                            "Instructions changed in {} ({diff})",
                            instruction.path
                        ));
                    }
                    changed = true;
                }
                None => changed = true,
            }
            next_instructions.push(instruction);
        }
        snapshot.instructions = next_instructions;
        changed
    }

    pub(crate) fn save_prompt_snapshot(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        current: &LayeredSystemPrompt,
    ) {
        let instructions = self.instruction_baselines();
        let sections: Vec<PromptSection> = current
            .sections
            .iter()
            .map(|(name, content)| PromptSection {
                name: name.clone(),
                content: content.clone(),
            })
            .collect();
        let git_status = current.sections.get("git_status").cloned();
        let skills_section =
            split_skill_reminder(current.sections.get("skills").map(String::as_str)).0;
        let skills_section = (!skills_section.is_empty()).then_some(skills_section);
        let snapshot = {
            let mut state = lock(&self.prompt_snapshot);
            let revision = state.revision.saturating_add(1).min(MAX_PROMPT_REVISION);
            let snapshot = PromptSnapshot {
                schema_version: SCHEMA_VERSION,
                revision,
                sections,
                tool_names: options.selected_tools.clone(),
                git_status,
                instructions,
                skills_section,
            };
            state.revision = revision;
            state.snapshot = Some(snapshot.clone());
            state.frozen = true;
            snapshot
        };
        self.persist_prompt_snapshot(&snapshot);
    }

    fn persist_prompt_snapshot(&self, snapshot: &PromptSnapshot) {
        let Ok(data) = serde_json::to_value(snapshot) else {
            kiana_core::tracing::warn!(
                target: "kiana::prompt_snapshot",
                "{}: encode failed",
                PROMPT_SNAPSHOT_ENTRY
            );
            return;
        };
        let data = match kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data)))
        {
            Ok(data) => data,
            Err(error) => {
                kiana_core::tracing::warn!(
                    target: "kiana::prompt_snapshot",
                    "{}: encode failed: {error}",
                    PROMPT_SNAPSHOT_ENTRY
                );
                return;
            }
        };
        if let Err(error) = self.with_session_mut(|manager| {
            manager.append_custom_entry(PROMPT_SNAPSHOT_ENTRY, Some(data))
        }) {
            kiana_core::tracing::warn!(
                target: "kiana::prompt_snapshot",
                "{}: persist failed: {error}",
                PROMPT_SNAPSHOT_ENTRY
            );
        }
    }

    pub(crate) fn apply_frozen_prompt_snapshot(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        current: &LayeredSystemPrompt,
    ) {
        let Some(mut snapshot) = lock(&self.prompt_snapshot).snapshot.clone() else {
            return;
        };
        let mut notes: Vec<String> = Vec::new();
        let mut changed = update_git_status_note(&mut snapshot, current, &mut notes);
        changed |= update_skills_note(&mut snapshot, current, &mut notes);
        changed |= update_sections_notes(&mut snapshot, current, &mut notes);
        if self.resource_loader_id.and_then(lookup_loader).is_some() {
            changed |= self.update_instruction_notes(&mut snapshot, &mut notes);
        }
        changed |= update_tool_notes(&mut snapshot, options, &mut notes);
        if changed {
            snapshot.revision = snapshot.revision.saturating_add(1).min(MAX_PROMPT_REVISION);
            {
                let mut state = lock(&self.prompt_snapshot);
                state.revision = snapshot.revision;
                state.snapshot = Some(snapshot.clone());
            }
            self.persist_prompt_snapshot(&snapshot);
        }
        if !notes.is_empty() {
            self.queue_prompt_note(notes.join("\n\n"));
        }
    }

    fn queue_prompt_note(&self, notes: String) {
        let content = format!(
            "Session context changed (the earlier system prompt and messages are unchanged):\n\n{notes}"
        );
        let message = AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Blocks(vec![text_content(content)]),
            timestamp: now_ms(),
        }));
        let key = message_key(&message);
        let pending_key = format!("prompt-note:{key}");
        let mut overlays = lock(&self.pending_instruction_overlays);
        if !overlays
            .iter()
            .any(|pending| pending.message_key == pending_key)
        {
            overlays.push(PendingMemoryContext {
                message_key: pending_key,
                message,
            });
        }
    }
}
