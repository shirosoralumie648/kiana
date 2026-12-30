//! 会话级系统提示词与工具表快照。
//!
//! 一个会话只在首次请求时编译并固化系统提示词与工具顺序；后续请求复用同一前缀，
//! 变化（Git 状态、规则文件、技能、新工具等）只以末尾短说明告知模型。

use std::collections::HashSet;
use std::path::Path;

use kiana_resources::system_prompt::LayeredSystemPrompt;
use serde::{Deserialize, Serialize};

use super::*;

mod changes;
mod overlays;
mod persist;
mod read_access;
mod reread;
mod scope;

use changes::{changed_lines, instruction_chunks, truncate_chars};
use read_access::InstructionRead;

pub(crate) const PROMPT_SNAPSHOT_ENTRY: &str = "kiana.prompt.snapshot";
const SCHEMA_VERSION: u32 = 2;
const MAX_PROMPT_REVISION: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Default)]
pub(crate) struct PromptSnapshotState {
    pub(crate) loaded: bool,
    pub(crate) frozen: bool,
    pub(crate) revision: u64,
    pub(crate) snapshot: Option<PromptSnapshot>,
    last_skill_reminder: Option<(u64, String)>,
    snapshot_guard: Option<scope::BranchGuard>,
    pending_note: Option<PendingPromptNote>,
    eligible_note: Option<String>,
    eligible_reread: Option<reread::RereadConfirmation>,
}

#[derive(Debug, Clone)]
struct PendingPromptNote {
    key: String,
    message: AgentMessage,
    snapshot: PromptSnapshot,
    guard: scope::BranchGuard,
    paths: Vec<String>,
    reread_paths: Vec<String>,
    skill_reminder: Option<(u64, String)>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_instructions: Vec<PendingInstruction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unavailable_instructions: Vec<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingInstruction {
    path: String,
    target: Option<String>,
    chunks: Vec<String>,
    #[serde(default)]
    requires_reread: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reread_notice_key: Option<String>,
}

fn split_skill_reminder(text: Option<&str>) -> (String, Option<String>) {
    let Some(text) = text else {
        return (String::new(), None);
    };
    const OPEN: &str = "<skill_change_reminders>";
    const CLOSE: &str = "</skill_change_reminders>";
    let Some(start) = text.find(OPEN) else {
        return (text.trim_end().to_string(), None);
    };
    let Some(end) = text[start + OPEN.len()..].find(CLOSE) else {
        return (text.trim_end().to_string(), None);
    };
    let end = start + OPEN.len() + end + CLOSE.len();
    let base = format!("{}{}", text[..start].trim_end(), &text[end..]);
    (
        base.trim_end().to_string(),
        Some(text[start..end].to_string()),
    )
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
    if let Some(reminder) = skills_reminder {
        notes.push(reminder);
    }
    if skills_base == old_skills {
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
        if name == "git_status" || name == "skills" || name == "project_context" {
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
        if name != "git_status"
            && name != "skills"
            && name != "project_context"
            && !current.sections.contains_key(name)
        {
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
    pub(crate) fn ensure_prompt_snapshot_loaded(&self) {
        if lock(&self.prompt_snapshot).loaded {
            return;
        }
        let branch = self.branch();
        let best = scope::select_snapshot(&branch);
        let guard = scope::branch_guard(&branch);
        let mut state = lock(&self.prompt_snapshot);
        if state.loaded {
            return;
        }
        state.loaded = true;
        if let Some(snapshot) = best {
            state.revision = snapshot.revision;
            state.snapshot = Some(snapshot);
            state.snapshot_guard = Some(guard);
            state.frozen = true;
        }
    }

    pub(crate) fn invalidate_prompt_snapshot(&self) {
        *lock(&self.prompt_snapshot) = PromptSnapshotState::default();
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

    fn instruction_baselines(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        current: &LayeredSystemPrompt,
    ) -> Vec<PromptInstruction> {
        if !current.sections.contains_key("project_context") {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut instructions: Vec<PromptInstruction> = options
            .context_files
            .iter()
            .filter(|file| seen.insert(file.path.clone()))
            .map(|file| PromptInstruction {
                path: file.path.clone(),
                content: file.content.clone(),
            })
            .collect();
        instructions.sort_by(|left, right| left.path.cmp(&right.path));
        instructions
    }

    fn update_instruction_notes(
        &self,
        snapshot: &mut PromptSnapshot,
        notes: &mut Vec<String>,
        note_paths: &mut Vec<String>,
    ) -> bool {
        let mut changed = false;
        let files = self.instruction_snapshot().files;
        let mut paths: HashSet<String> = files.iter().map(|file| file.path.clone()).collect();
        paths.extend(snapshot.instructions.iter().map(|file| file.path.clone()));
        paths.extend(
            snapshot
                .pending_instructions
                .iter()
                .map(|file| file.path.clone()),
        );
        paths.extend(snapshot.unavailable_instructions.iter().cloned());
        let mut paths: Vec<String> = paths.into_iter().collect();
        paths.sort();
        let mut allowed_paths = HashSet::new();
        let mut availability_note = false;
        for path in paths {
            let loaded = files.iter().find(|file| file.path == path);
            let origin = loaded.map(|file| file.origin);
            let read = self.read_instruction(&path, origin);
            if matches!(&read, InstructionRead::Unavailable) {
                if !availability_note && !snapshot.unavailable_instructions.contains(&path) {
                    notes.push(format!("Instructions in {path} cannot be verified under the current trust and read policy; do not rely on earlier contents without rechecking."));
                    snapshot.unavailable_instructions.push(path);
                    availability_note = true;
                    changed = true;
                }
                continue;
            }
            allowed_paths.insert(path.clone());
            if snapshot.unavailable_instructions.contains(&path) && !availability_note {
                snapshot
                    .unavailable_instructions
                    .retain(|item| item != &path);
                notes.push(format!(
                    "Instructions in {path} are accessible again; subsequent updates follow."
                ));
                availability_note = true;
                changed = true;
            }
            let current = match read {
                InstructionRead::Allowed(content) => Some(content),
                InstructionRead::AllowedMissing => None,
                InstructionRead::Unavailable => continue,
            };
            if let Some(pending) = snapshot
                .pending_instructions
                .iter_mut()
                .find(|pending| pending.path == path)
            {
                if pending.target != current {
                    pending.target = current.clone();
                    pending.chunks.clear();
                    if current.is_none() {
                        pending.requires_reread = false;
                        pending.chunks = instruction_chunks("file removed");
                    } else {
                        pending.requires_reread = true;
                        pending.reread_notice_key = None;
                        notes.push(format!("Instructions in {path} changed again before the previous update finished. The earlier update is superseded; read the current file to verify it. Its undelivered content remains pending."));
                    }
                    changed = true;
                }
                continue;
            }
            let old = snapshot
                .instructions
                .iter()
                .find(|file| file.path == path)
                .map(|file| file.content.clone());
            // The full nested overlay carries the initial text. Wait for its actual
            // delivery before recording a baseline, just as for a full reread.
            if old == current
                || (old.is_none()
                    && loaded.is_some_and(|file| {
                        !file.truncated && current.as_ref() == Some(&file.content)
                    })
                    && self.nested_overlay(&path).is_some())
            {
                continue;
            }
            let diff = match (&old, &current) {
                (Some(old), Some(new)) => changed_lines(old, new),
                (None, Some(new)) => format!("new file:\n{new}"),
                (Some(_), None) => "file removed".to_string(),
                (None, None) => continue,
            };
            snapshot.pending_instructions.push(PendingInstruction {
                path,
                target: current,
                chunks: instruction_chunks(&diff),
                requires_reread: false,
                reread_notice_key: None,
            });
            changed = true;
        }
        if let Some(pending) = snapshot
            .pending_instructions
            .iter_mut()
            .find(|pending| !pending.chunks.is_empty() && allowed_paths.contains(&pending.path))
        {
            note_paths.push(pending.path.clone());
            let chunk = pending.chunks.remove(0);
            let remaining = pending.chunks.len();
            notes.push(format!("Instructions changed in {} (part of an observed update; {remaining} parts remain). Re-read this path to verify current contents:\n{chunk}", pending.path));
            changed = true;
        }
        reread::finish_completed_instructions(snapshot);
        changed
    }

    pub(crate) fn save_prompt_snapshot(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        current: &LayeredSystemPrompt,
    ) {
        let instructions = self.instruction_baselines(options, current);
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
                pending_instructions: Vec::new(),
                unavailable_instructions: Vec::new(),
            };
            state.revision = revision;
            state.snapshot = Some(snapshot.clone());
            state.snapshot_guard = None;
            state.pending_note = None;
            state.eligible_note = None;
            state.eligible_reread = None;
            state.frozen = true;
            snapshot
        };
        self.persist_prompt_snapshot(&snapshot);
        self.apply_frozen_prompt_snapshot(options, current);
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
        let mut note_paths = Vec::new();
        let mut changed = update_git_status_note(&mut snapshot, current, &mut notes);
        changed |= update_skills_note(&mut snapshot, current, &mut notes);
        {
            let run = self.run_sequence.load(Ordering::SeqCst);
            let state = lock(&self.prompt_snapshot);
            notes.retain(|note| {
                !note.starts_with("<skill_change_reminders>")
                    || state.last_skill_reminder.as_ref() != Some(&(run, note.clone()))
            });
        }
        changed |= update_sections_notes(&mut snapshot, current, &mut notes);
        if self.resource_loader_id.and_then(lookup_loader).is_some() {
            changed |= self.update_instruction_notes(&mut snapshot, &mut notes, &mut note_paths);
        }
        changed |= update_tool_notes(&mut snapshot, options, &mut notes);
        if changed || !notes.is_empty() {
            snapshot.schema_version = SCHEMA_VERSION;
            snapshot.revision = snapshot.revision.saturating_add(1).min(MAX_PROMPT_REVISION);
        }
        if !notes.is_empty() {
            let run = self.run_sequence.load(Ordering::SeqCst);
            let skill_reminder = notes
                .iter()
                .find(|note| note.starts_with("<skill_change_reminders>"))
                .map(|note| (run, note.clone()));
            self.queue_prompt_note(notes.join("\n\n"), snapshot, note_paths, skill_reminder);
        } else if changed {
            let mut state = lock(&self.prompt_snapshot);
            state.revision = snapshot.revision;
            state.snapshot = Some(snapshot.clone());
            drop(state);
            self.persist_prompt_snapshot(&snapshot);
        }
    }

    fn queue_prompt_note(
        &self,
        notes: String,
        mut snapshot: PromptSnapshot,
        paths: Vec<String>,
        skill_reminder: Option<(u64, String)>,
    ) {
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
        for pending in &mut snapshot.pending_instructions {
            if pending.requires_reread && pending.reread_notice_key.is_none() {
                pending.reread_notice_key = Some(key.clone());
            }
        }
        let guard = scope::branch_guard(&self.branch());
        {
            let mut state = lock(&self.prompt_snapshot);
            state.pending_note = Some(PendingPromptNote {
                key: pending_key.clone(),
                message: message.clone(),
                snapshot,
                guard,
                paths,
                reread_paths: Vec::new(),
                skill_reminder,
            });
            state.eligible_note = None;
            state.eligible_reread = None;
        }
        let mut overlays = lock(&self.pending_instruction_overlays);
        overlays.retain(|pending| !pending.message_key.starts_with("prompt-note:"));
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

#[cfg(test)]
mod tests;
