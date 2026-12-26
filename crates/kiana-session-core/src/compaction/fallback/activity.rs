//! Folds prior tool activity and unresolved requests into deterministic fallback summary content.

use std::collections::{HashSet, VecDeque};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, Message};

use crate::compaction::pruning::{tool_result_text, typed_user_text};
use crate::compaction::structured_summary::StructuredSummary;
use crate::compaction::structured_summary::evidence::{bulky_tool_digest, media_handles};
use crate::compaction::utils::escape_boundary_tags;

use super::FallbackConfig;
use super::text::{fallback_line, user_excerpt};

#[derive(Default)]
struct FoldedActivity {
    first_user_line: Option<String>,
    recent_user_lines: VecDeque<String>,
    assistant_lines: Vec<String>,
    tool_counts: Vec<(String, u64)>,
    recent_tool_errors: VecDeque<String>,
    tool_digests: VecDeque<String>,
    media_handles: Vec<String>,
    tool_results: u64,
    tool_errors: u64,
    assistant_count: u64,
}

impl FoldedActivity {
    fn record_tool(&mut self, name: &str) {
        if let Some(entry) = self
            .tool_counts
            .iter_mut()
            .find(|(existing, _)| existing == name)
        {
            entry.1 += 1;
        } else {
            self.tool_counts.push((name.to_string(), 1));
        }
    }
}

fn fold<'a>(
    messages: impl Iterator<Item = &'a AgentMessage>,
    config: &FallbackConfig,
    chinese: bool,
) -> FoldedActivity {
    let mut activity = FoldedActivity::default();
    for (index, message) in messages.enumerate() {
        activity.media_handles.extend(media_handles(message, index));
        match message {
            AgentMessage::Standard(Message::User(user)) => {
                if config.max_user_lines > 0
                    && let Some(text) = typed_user_text(message)
                    && let Some(line) =
                        user_excerpt(&text, index, user.timestamp, config.max_line_chars)
                {
                    activity.first_user_line.get_or_insert_with(|| line.clone());
                    if activity.recent_user_lines.len() == config.max_user_lines {
                        activity.recent_user_lines.pop_front();
                    }
                    activity.recent_user_lines.push_back(line);
                }
            }
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                activity.assistant_count += 1;
                let mut text = String::new();
                for block in &assistant.content {
                    match block {
                        AssistantContentBlock::Text(content) => {
                            if !text.is_empty() {
                                text.push(' ');
                            }
                            text.push_str(&content.text);
                        }
                        AssistantContentBlock::ToolCall(call) => {
                            activity.record_tool(&call.name);
                        }
                        AssistantContentBlock::Thinking(_) => {}
                        _ => {}
                    }
                }
                if !text.trim().is_empty() {
                    activity
                        .assistant_lines
                        .push(fallback_line(&text, config.max_line_chars));
                }
            }
            AgentMessage::Standard(Message::ToolResult(result)) => {
                activity.tool_results += 1;
                if result.is_error {
                    activity.tool_errors += 1;
                    let text = tool_result_text(result);
                    let first_line = text.lines().find(|line| !line.trim().is_empty());
                    let limit = config.max_line_chars.min(120);
                    let name = fallback_line(&result.tool_name, limit);
                    let default_error = if chinese {
                        "工具执行失败。"
                    } else {
                        "Tool returned an error."
                    };
                    let error = fallback_line(first_line.unwrap_or(default_error), limit);
                    if activity.recent_tool_errors.len() == 3 {
                        activity.recent_tool_errors.pop_front();
                    }
                    activity
                        .recent_tool_errors
                        .push_back(format!("{name}: {error}"));
                } else if let Some(digest) = bulky_tool_digest(message, chinese) {
                    if activity.tool_digests.len() == 4 {
                        activity.tool_digests.pop_front();
                    }
                    activity
                        .tool_digests
                        .push_back(escape_boundary_tags(&digest).into_owned());
                }
            }
            AgentMessage::Standard(_) => {}
            AgentMessage::Custom(_) => {}
        }
    }
    activity
}

pub(super) fn summarize_activity<'a>(
    messages: impl Iterator<Item = &'a AgentMessage>,
    mut summary: StructuredSummary,
    config: &FallbackConfig,
    chinese: bool,
) -> StructuredSummary {
    let activity = fold(messages, config, chinese);
    retain_user_requests(&mut summary, &activity, config, chinese);
    summary
        .details
        .extend(activity.tool_digests.iter().cloned());
    summary
        .media_handles
        .extend(activity.media_handles.iter().cloned());
    let mut seen = HashSet::new();
    summary
        .media_handles
        .retain(|item| seen.insert(item.clone()));
    let mut seen = HashSet::new();
    summary
        .open_objectives
        .retain(|item| seen.insert(item.clone()));
    let assistants = activity.assistant_count;
    let calls = activity
        .tool_counts
        .iter()
        .map(|(_, count)| count)
        .sum::<u64>();
    let results = activity.tool_results;
    let errors = activity.tool_errors;
    summary.details.push(if chinese {
        format!("确定性回退。已折叠 {assistants} 条助手消息、{calls} 次工具调用、{results} 条工具结果（{errors} 条失败）。")
    } else {
        format!("Deterministic no-LLM fallback. Folded {assistants} assistant message(s), {calls} tool call(s), {results} tool result(s) ({errors} error(s)).")
    });
    if !activity.tool_counts.is_empty() {
        let tools: Vec<String> = activity
            .tool_counts
            .iter()
            .map(|(name, count)| format!("{name} x{count}"))
            .collect();
        let label = if chinese {
            "工具活动"
        } else {
            "Tool activity"
        };
        let item = format!("{label}: {}", tools.join(", "));
        let item = fallback_line(&item, config.max_line_chars);
        if !summary.completed.contains(&item) {
            summary.completed.push(item);
        }
    }
    for line in &activity.assistant_lines[activity
        .assistant_lines
        .len()
        .saturating_sub(config.keep_recent_assistants)..]
    {
        if !summary.active.contains(line) {
            summary.active.push(line.clone());
        }
    }
    if activity.tool_errors > 0 {
        summary
            .blocked
            .extend(activity.recent_tool_errors.iter().cloned());
    }
    if summary.next.is_empty() {
        let next = if chinese {
            ["需要完整内容时重新读取文件。", "从最近的助手消息继续。"]
        } else {
            [
                "Re-read any file whose full contents are needed.",
                "Continue from the most recent assistant message.",
            ]
        };
        summary.next.extend(next.map(str::to_owned));
    }
    summary
}

fn retain_user_requests(
    summary: &mut StructuredSummary,
    activity: &FoldedActivity,
    config: &FallbackConfig,
    chinese: bool,
) {
    let mut user_details_limit = config.max_user_lines;
    if summary.objective.is_empty() {
        if let Some(first) = &activity.first_user_line {
            summary.objective.clone_from(first);
            user_details_limit = user_details_limit.saturating_sub(1);
        } else {
            summary.objective = if chinese {
                "继续当前任务。"
            } else {
                "Continue the current task."
            }
            .to_owned();
        }
    }
    let recent_user_lines: Vec<_> = activity
        .recent_user_lines
        .iter()
        .rev()
        .filter(|line| **line != summary.objective)
        .take(user_details_limit)
        .collect();
    if let Some(first) = &activity.first_user_line
        && *first == summary.objective
    {
        summary
            .open_objectives
            .push(unconfirmed_request(first, chinese));
    }
    for line in recent_user_lines.into_iter().rev() {
        let request_label = if chinese {
            "用户当时的请求"
        } else {
            "Historical user request"
        };
        summary.details.push(format!("{request_label}: {line}"));
        summary
            .open_objectives
            .push(unconfirmed_request(line, chinese));
    }
}

fn unconfirmed_request(quote: &str, chinese: bool) -> String {
    let (anchor, quote) = quote.split_once(" “").unwrap_or(("", quote));
    let status = if chinese {
        "当时的请求，待确认"
    } else {
        "Historical request, unconfirmed"
    };
    format!("{anchor} {status}: “{quote}")
}
