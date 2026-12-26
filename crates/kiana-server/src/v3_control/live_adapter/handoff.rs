//! Redacted session handoff shown when no Work has been selected.

use std::collections::HashMap;

use super::*;

#[derive(Default)]
struct SessionTurnHandoff {
    summary: String,
    completed: Vec<String>,
    outstanding: Vec<String>,
    unknowns: Vec<String>,
}

#[derive(Default)]
struct TurnEvidence<'a> {
    // Keep completed calls to detect repeated IDs and duplicate receipts.
    calls: HashMap<&'a str, (&'a str, bool)>,
    ambiguous: bool,
    final_reply: Option<String>,
}

pub(super) fn session_handoff_packet(session: &AgentSession) -> HandoffPacket {
    let manager = session.session_manager();
    let branch = manager.get_branch(None);
    let handoff = session_turn_handoff(&branch);
    let source_version = digest(&json!([session.session_id(), manager.get_leaf_id()]));
    HandoffPacket {
        state: "session".into(),
        severity: WireState::UnsupportedState("Unknown".into()),
        summary: if handoff.summary.is_empty() {
            "No conversation has been recorded in this session.".into()
        } else {
            handoff.summary
        },
        completed: handoff.completed,
        outstanding: handoff.outstanding,
        risks: Vec::new(),
        unknowns: handoff.unknowns,
        next_steps: Vec::new(),
        evidence: Vec::new(),
        assumptions: Vec::new(),
        do_nothing: None,
        source_version,
    }
}

fn session_turn_handoff(branch: &[SessionEntry]) -> SessionTurnHandoff {
    // A user message always starts a new turn, even if it only contains images.
    let latest_user = branch.iter().enumerate().rev().find_map(|(index, entry)| {
        let SessionEntry::Message(entry) = entry else {
            return None;
        };
        let Message::User(user) = entry.message.as_standard()? else {
            return None;
        };
        Some((index, user_text(&user.content)))
    });
    let Some((user_index, request)) = latest_user else {
        let summary = branch.iter().rev().find_map(|entry| match entry {
            SessionEntry::Compaction(entry) => handoff_text(&entry.summary),
            _ => None,
        });
        return SessionTurnHandoff {
            summary: summary.unwrap_or_default(),
            ..Default::default()
        };
    };
    let request = request.unwrap_or_else(|| "User message with no visible text".into());
    let mut handoff = SessionTurnHandoff {
        summary: request.clone(),
        ..Default::default()
    };
    let evidence = collect_turn_evidence(&branch[user_index + 1..]);
    let needs_evidence = !informational_question(&request) || !evidence.calls.is_empty();
    let complete_chain = !evidence.ambiguous
        && (!needs_evidence || !evidence.calls.is_empty())
        && evidence.calls.values().all(|(_, success)| *success);
    let reply = evidence.final_reply.as_deref().filter(|text| {
        !looks_like_promise(text) && (!needs_evidence || !looks_like_incomplete_status(text))
    });
    if let Some(text) = reply.filter(|_| complete_chain) {
        let basis = if needs_evidence {
            "Current request has successful tool results and a final reply"
        } else {
            "Answer to the current request"
        };
        handoff.completed.push(format!("{basis}: {text}"));
    } else {
        let reason = if evidence.final_reply.is_some() && reply.is_none() {
            "The latest assistant message reports preparation, a blocker, or unfinished work"
        } else if evidence.final_reply.is_none() {
            "No final reply for this request"
        } else {
            "No verified chain of successful tool results for this request"
        };
        handoff.outstanding.push(format!("{request}. {reason}."));
        if needs_evidence || evidence.ambiguous {
            handoff
                .unknowns
                .push("The current operation's outcome is unverified.".into());
        }
    }
    handoff
}

fn collect_turn_evidence(entries: &[SessionEntry]) -> TurnEvidence<'_> {
    let mut evidence = TurnEvidence::default();
    for entry in entries {
        let SessionEntry::Message(entry) = entry else {
            continue;
        };
        match entry.message.as_standard() {
            Some(Message::Assistant(message)) => {
                let mut text = String::new();
                let mut calls = false;
                for block in &message.content {
                    match block {
                        AssistantContentBlock::Text(content) => text.push_str(&content.text),
                        AssistantContentBlock::ToolCall(call) => {
                            calls = true;
                            if call.id.trim().is_empty()
                                || call.name.trim().is_empty()
                                || evidence
                                    .calls
                                    .insert(&call.id, (&call.name, false))
                                    .is_some()
                            {
                                evidence.ambiguous = true;
                            }
                        }
                        AssistantContentBlock::Thinking(_) => {}
                        // 服务端搜索过程与引用不算最终回答文本。
                        _ => {}
                    }
                }
                // A later abort, tool call or empty response supersedes earlier prose.
                evidence.final_reply = if !calls
                    && message.stop_reason == kiana_ai::types::StopReason::Stop
                    && message.error_message.is_none()
                {
                    handoff_text(&text)
                } else {
                    None
                };
            }
            Some(Message::ToolResult(result)) => {
                evidence.final_reply = None;
                match evidence.calls.get_mut(result.tool_call_id.as_str()) {
                    Some((name, done))
                        if !*done && !result.is_error && *name == result.tool_name =>
                    {
                        *done = true
                    }
                    _ => evidence.ambiguous = true,
                }
            }
            _ => {}
        }
    }
    evidence
}

fn user_text(content: &UserContent) -> Option<String> {
    match content {
        UserContent::Text(text) => handoff_text(text),
        UserContent::Blocks(blocks) => handoff_text(
            &blocks
                .iter()
                .filter_map(|block| match block {
                    UserContentBlock::Text(text) => Some(text.text.as_str()),
                    UserContentBlock::Image(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

// Only an explicit request for information can be satisfied by prose alone.
// Ambiguous requests stay outstanding until the turn has execution evidence.
fn informational_question(request: &str) -> bool {
    let text = request.trim().to_lowercase();
    if [
        "帮我",
        "麻烦",
        "请执行",
        "请跑",
        "请运行",
        "请修",
        "请查",
        "请改",
        "请部署",
        "can you ",
        "could you ",
        "would you ",
        "please run ",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
    {
        return false;
    }
    [
        "什么", "为啥", "怎么", "如何", "多少", "哪里", "哪些", "是否", "哪个", "何时", "吗？",
        "吗?",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
        || [
            "what ",
            "why ",
            "how ",
            "where ",
            "when ",
            "which ",
            "who ",
            "is ",
            "are ",
            "does ",
            "explain ",
            "请解释",
            "解释一下",
        ]
        .iter()
        .any(|phrase| text.starts_with(phrase))
}

fn looks_like_promise(reply: &str) -> bool {
    let text = reply.trim().to_lowercase();
    [
        "我会",
        "我准备",
        "我将",
        "我打算",
        "我先",
        "接下来我",
        "i will ",
        "i'll ",
        "i am going to ",
        "let me ",
    ]
    .iter()
    .any(|phrase| text.starts_with(phrase))
}

fn looks_like_incomplete_status(reply: &str) -> bool {
    let reply = reply.to_lowercase();
    [
        "准备",
        "我会",
        "将会",
        "接下来",
        "正在",
        "尚未",
        "还没",
        "没能",
        "无法",
        "未能",
        "未运行",
        "未执行",
        "没有运行",
        "没有执行",
        "失败",
        "未通过",
        "不成功",
        "错误",
        "异常",
        "阻塞",
        "等待",
        "not yet",
        "will ",
        "going to",
        "about to",
        "preparing",
        "unable to",
        "couldn't",
        "failed",
        "error",
        "not run",
        "blocked",
        "waiting",
    ]
    .iter()
    .any(|marker| reply.contains(marker))
}

fn handoff_text(text: &str) -> Option<String> {
    let text = kiana_core::redact::redact(text.trim(), &[]);
    let text = sanitize_text(&text, &[]);
    (!text.is_empty()).then(|| text.chars().take(2_000).collect())
}

#[cfg(test)]
mod tests;
