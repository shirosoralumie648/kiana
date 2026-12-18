//! Redacted session handoff shown when no Work has been selected.

use super::*;

pub(super) fn session_handoff_packet(session: &AgentSession) -> HandoffPacket {
    let manager = session.session_manager();
    let branch = manager.get_branch(None);
    let summary = branch.iter().rev().find_map(|entry| match entry {
        SessionEntry::Compaction(entry) => handoff_text(&entry.summary),
        SessionEntry::Message(entry) => match entry.message.as_standard()? {
            Message::User(message) => match &message.content {
                UserContent::Text(text) => handoff_text(text),
                UserContent::Blocks(blocks) => blocks.iter().find_map(|block| match block {
                    UserContentBlock::Text(text) => handoff_text(&text.text),
                    UserContentBlock::Image(_) => None,
                }),
            },
            _ => None,
        },
        _ => None,
    });
    let completed = branch.iter().rev().find_map(|entry| match entry {
        SessionEntry::Message(entry) => {
            entry
                .message
                .as_assistant()?
                .content
                .iter()
                .find_map(|block| match block {
                    AssistantContentBlock::Text(text) => handoff_text(&text.text),
                    _ => None,
                })
        }
        _ => None,
    });
    let source_version = digest(&json!([session.session_id(), manager.get_leaf_id()]));
    HandoffPacket {
        state: "session".into(),
        severity: WireState::UnsupportedState("Unknown".into()),
        summary: summary
            .unwrap_or_else(|| "No conversation has been recorded in this session.".into()),
        completed: completed.into_iter().collect(),
        outstanding: Vec::new(),
        risks: Vec::new(),
        unknowns: Vec::new(),
        next_steps: Vec::new(),
        evidence: Vec::new(),
        assumptions: Vec::new(),
        do_nothing: None,
        source_version,
    }
}

fn handoff_text(text: &str) -> Option<String> {
    let text = kiana_core::redact::redact(text.trim(), &[]);
    let text = sanitize_text(&text, &[]);
    (!text.is_empty()).then(|| text.chars().take(2_000).collect())
}
