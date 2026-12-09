//! Recovers skill invocations and their content from the conversation prefix.

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::session_manager::SessionEntry;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, JsonValue, Message, ToolCall, ToolResultMessage, UserContent,
    UserContentBlock, UserMessage,
};

use crate::compaction::pruning::tool_result_text;

use super::CalledSkill;

/// Recovers recent skill activations recorded in this history, including expanded
/// user commands and successful skill calls. Legacy skill-document reads retain
/// their contents as references. Recorded deactivation removes the skill.
pub fn collect_called_skills(entries: &[SessionEntry], limit: usize) -> Vec<CalledSkill> {
    let mut calls = HashMap::new();
    let mut skills = Vec::new();
    for entry in entries {
        let SessionEntry::Message(entry) = entry else {
            continue;
        };
        match &entry.message {
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                for block in &assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        calls.insert(call.id.as_str(), call);
                    }
                }
            }
            AgentMessage::Standard(Message::ToolResult(result)) => {
                let Some(call) = calls.remove(result.tool_call_id.as_str()) else {
                    continue;
                };
                if let Some(skill) = skill_from_tool_result(call, result) {
                    store_skill(&mut skills, skill);
                }
            }
            AgentMessage::Standard(Message::User(message)) => {
                update_user_skill(message, &mut skills)
            }
            _ => {}
        }
    }
    skills.sort_by_key(|item| (item.is_document_read(), Reverse(item.called_at_ms)));
    skills.truncate(limit);
    skills
}

fn store_skill(skills: &mut Vec<CalledSkill>, skill: CalledSkill) {
    if let Some(existing) = skills
        .iter_mut()
        .find(|existing| existing.name == skill.name)
    {
        if skill.called_at_ms >= existing.called_at_ms {
            *existing = skill;
        }
    } else {
        skills.push(skill);
    }
}

fn skill_from_tool_result(call: &ToolCall, result: &ToolResultMessage) -> Option<CalledSkill> {
    if result.is_error || result.tool_name != call.name {
        return None;
    }
    let path = call.arguments.get("path").and_then(JsonValue::as_str);
    let document_path = path.filter(|path| call.name == "read" && path.starts_with("skill://"));
    if !matches!(call.name.as_str(), "skill" | "skill_read") && document_path.is_none() {
        return None;
    }
    let name = document_path
        .or_else(|| call.arguments.get("name").and_then(JsonValue::as_str))
        .or(path)
        .unwrap_or(&call.name);
    Some(CalledSkill {
        name: name.to_string(),
        content: tool_result_text(result),
        called_at_ms: result.timestamp,
        path: path.map(str::to_string),
    })
}

fn update_user_skill(message: &UserMessage, skills: &mut Vec<CalledSkill>) {
    let text = match &message.content {
        UserContent::Text(text) => text,
        UserContent::Blocks(blocks) => match blocks.first() {
            Some(UserContentBlock::Text(text)) => &text.text,
            _ => return,
        },
    };
    // The session persists the expanded command as a user message. Limit parsing to
    // its leading envelope so arguments and hook context stay separate from the skill body.
    let line = text.lines().next().unwrap_or_default();
    if let Some(name) = line
        .strip_prefix("Skill \"")
        .and_then(|line| line.strip_suffix("\" deactivated."))
        && (text == line || text[line.len()..].starts_with("\n\n<hook-context>"))
    {
        skills.retain(|skill| skill.name != name);
    } else if let Some(skill) = expanded_user_skill(text, message.timestamp) {
        store_skill(skills, skill);
    }
}

fn expanded_user_skill(text: &str, called_at_ms: i64) -> Option<CalledSkill> {
    let (header, rest) = text.split_once('\n')?;
    let (name, path) = header
        .strip_prefix("<skill name=\"")?
        .strip_suffix("\">")?
        .split_once("\" location=\"")?;
    if name.is_empty() || path.is_empty() {
        return None;
    }
    let (references, body) = rest.split_once("\n\n")?;
    let directory = references
        .strip_prefix("References are relative to ")?
        .strip_suffix('.')?;
    let (content, suffix) = body.split_once("\n</skill>")?;
    if directory.is_empty() || (!suffix.is_empty() && !suffix.starts_with("\n\n")) {
        return None;
    }
    Some(CalledSkill {
        name: name.to_string(),
        content: format!("{references}\n\n{content}"),
        called_at_ms,
        path: Some(path.to_string()),
    })
}
