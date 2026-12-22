//! Redacted session handoff shown when no Work has been selected.

use std::collections::HashMap;

use super::*;

#[allow(dead_code)]
mod tests;

#[derive(Default)]
struct SessionTurnHandoff {
    summary: String,
    completed: Vec<String>,
    outstanding: Vec<String>,
    unknowns: Vec<String>,
}

struct ToolResultEvidence {
    index: usize,
    is_error: bool,
}

#[derive(Default)]
struct TurnEvidence {
    calls: HashMap<String, usize>,
    results: HashMap<String, ToolResultEvidence>,
    last_tool_event: Option<usize>,
    replies: Vec<AssistantReply>,
}

struct AssistantReply {
    index: usize,
    text: String,
    final_turn: bool,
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
    let latest_user = branch.iter().enumerate().rev().find_map(|(index, entry)| {
        let SessionEntry::Message(entry) = entry else {
            return None;
        };
        let message = entry.message.as_standard()?;
        match message {
            Message::User(message) => user_text(&message.content)
                .and_then(|text| handoff_text(&text))
                .map(|text| (index, text)),
            _ => None,
        }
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

    let mut handoff = SessionTurnHandoff {
        summary: request.clone(),
        ..Default::default()
    };
    if let Some(previous_reply) = branch[..user_index].iter().rev().find_map(assistant_text) {
        handoff.completed.push(format!(
            "Earlier assistant reply, before the current request: {previous_reply}"
        ));
    }

    let evidence = collect_turn_evidence(branch, user_index + 1);
    let latest_reply = evidence.replies.last();
    let action_request = looks_like_action_request(&request);
    let reply_is_incomplete = latest_reply.is_some_and(|reply| {
        !reply.final_turn || (action_request && looks_like_incomplete_status(&reply.text))
    });
    let current_is_complete = latest_reply.is_some_and(|_| {
        !reply_is_incomplete && request_has_completion_evidence(action_request, &evidence)
    });

    add_current_outcome(
        &mut handoff,
        &request,
        &evidence,
        action_request,
        current_is_complete,
    );
    handoff
}

fn collect_turn_evidence(branch: &[SessionEntry], start: usize) -> TurnEvidence {
    let mut evidence = TurnEvidence::default();
    for (index, entry) in branch.iter().enumerate().skip(start) {
        let SessionEntry::Message(entry) = entry else {
            continue;
        };
        let Some(message) = entry.message.as_standard() else {
            continue;
        };
        match message {
            Message::Assistant(message) => {
                let mut text = String::new();
                for block in &message.content {
                    match block {
                        AssistantContentBlock::Text(content) => text.push_str(&content.text),
                        AssistantContentBlock::ToolCall(call) => {
                            evidence.calls.insert(call.id.clone(), index);
                            evidence.last_tool_event = Some(index);
                        }
                        AssistantContentBlock::Thinking(_) => {}
                    }
                }
                if let Some(text) = handoff_text(&text) {
                    evidence.replies.push(AssistantReply {
                        index,
                        text,
                        final_turn: message.stop_reason == kiana_ai::types::StopReason::Stop
                            && message.error_message.is_none(),
                    });
                }
            }
            Message::ToolResult(result) => {
                evidence.results.insert(
                    result.tool_call_id.clone(),
                    ToolResultEvidence {
                        index,
                        is_error: result.is_error,
                    },
                );
                evidence.last_tool_event = Some(index);
            }
            _ => {}
        }
    }
    evidence
}

fn request_has_completion_evidence(action_request: bool, evidence: &TurnEvidence) -> bool {
    let successful_calls = !evidence.calls.is_empty()
        && evidence.calls.iter().all(|(id, call_index)| {
            evidence
                .results
                .get(id)
                .is_some_and(|result| result.index > *call_index && !result.is_error)
        });
    let reply_after_tools = evidence.replies.last().is_some_and(|reply| {
        reply.final_turn
            && evidence
                .last_tool_event
                .is_none_or(|event_index| reply.index > event_index)
    });
    if evidence.calls.is_empty() {
        !action_request && evidence.results.is_empty()
    } else {
        successful_calls && reply_after_tools
    }
}

fn add_current_outcome(
    handoff: &mut SessionTurnHandoff,
    request: &str,
    evidence: &TurnEvidence,
    action_request: bool,
    current_is_complete: bool,
) {
    let latest_reply = evidence.replies.last();
    let reply_is_incomplete = latest_reply.is_some_and(|reply| {
        !reply.final_turn || (action_request && looks_like_incomplete_status(&reply.text))
    });
    if current_is_complete {
        if let Some(reply) = latest_reply {
            let basis = if action_request {
                "Current request has successful tool results and a final reply"
            } else {
                "Answer to the current request"
            };
            handoff.completed.push(format!("{basis}: {}", reply.text));
        }
    } else {
        let reason = if reply_is_incomplete {
            "The latest assistant message reports preparation, a blocker, or unfinished work"
        } else if action_request {
            "The requested action has no successful tool result followed by a final reply"
        } else if evidence.replies.is_empty() {
            "The current request has no reply yet"
        } else {
            "The current tool activity has no verified successful result and final reply"
        };
        handoff.outstanding.push(format!("{request}. {reason}."));
        if action_request || !evidence.calls.is_empty() {
            handoff.unknowns.push(
                "The current operation's outcome is not confirmed by a successful tool result."
                    .into(),
            );
        }
    }
}

fn user_text(content: &UserContent) -> Option<String> {
    match content {
        UserContent::Text(text) => Some(text.clone()),
        UserContent::Blocks(blocks) => Some(
            blocks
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

fn assistant_text(entry: &SessionEntry) -> Option<String> {
    let SessionEntry::Message(entry) = entry else {
        return None;
    };
    let message = entry.message.as_assistant()?;
    let text = message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    handoff_text(&text)
}

fn looks_like_action_request(request: &str) -> bool {
    let request = request.trim().to_lowercase();
    if action_directives()
        .iter()
        .any(|item| request.contains(item))
    {
        return true;
    }
    if question_markers().iter().any(|item| request.contains(item)) {
        return false;
    }
    action_verbs().iter().any(|item| request.contains(item))
}

fn action_directives() -> &'static [&'static str] {
    &[
        "帮我跑",
        "帮我运行",
        "帮我执行",
        "帮我迁移",
        "帮我实施",
        "帮我实现",
        "帮我修改",
        "帮我修复",
        "帮我构建",
        "帮我编译",
        "帮我测试",
        "帮我部署",
        "帮我删除",
        "帮我安装",
        "帮我提交",
        "帮我推送",
        "帮我检查",
        "帮我验证",
        "请跑",
        "请运行",
        "请执行",
        "请迁移",
        "请实施",
        "请实现",
        "请修改",
        "请修复",
        "请构建",
        "请编译",
        "请测试",
        "请部署",
        "请删除",
        "请安装",
        "请提交",
        "请推送",
        "请检查",
        "请验证",
        "麻烦跑",
        "麻烦运行",
        "麻烦执行",
        "麻烦检查",
        "麻烦修复",
        "麻烦测试",
    ]
}

fn question_markers() -> &'static [&'static str] {
    &[
        "是什么",
        "为什么",
        "为啥",
        "怎么",
        "如何",
        "什么原因",
        "什么情况",
        "什么意思",
        "怎么样",
        "what ",
        "why ",
        "how ",
        "where ",
        "when ",
        "which ",
    ]
}

fn action_verbs() -> &'static [&'static str] {
    &[
        "跑",
        "运行",
        "执行",
        "迁移",
        "实施",
        "实现",
        "修改",
        "修复",
        "构建",
        "编译",
        "测试",
        "部署",
        "删除",
        "安装",
        "提交",
        "推送",
        "打包",
        "开发",
        "更新",
        "写入",
        "创建",
        "启动",
        "继续",
        "看",
        "查",
        "检查",
        "审查",
        "分析",
        "调研",
        "总结",
        "整理",
        "验证",
        "校验",
        "确认",
        "评估",
        "阅读",
        "比较",
        "对比",
        "run ",
        "test ",
        "implement ",
        "fix ",
        "build ",
        "compile ",
        "deploy ",
        "delete ",
        "install ",
        "commit ",
        "push ",
        "update ",
        "write ",
        "create ",
        "start ",
        "continue ",
        "inspect ",
        "review ",
        "analyze ",
        "research ",
        "summarize ",
        "verify ",
        "check ",
        "compare ",
    ]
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
