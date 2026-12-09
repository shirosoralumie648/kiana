//! Prompt-too-long (PTL) 重试与 provider overflow 恢复状态机。
//!
//! 设计来源（只借鉴行为，不复制代码）：
//! - 任务要求：“PTL 重试头部丢最旧消息最多 3 次、至少留一组”；
//!   “provider overflow 只 compact+retry 一次，第二次明确报错”。
//! - `reference_project/Codex` / `reference_project/qwen-code` 的 context-overflow
//!   恢复路径：请求被 provider 拒绝时先从**请求副本**丢弃最旧历史，不修改持久化历史。
//!
//! # 为什么在请求副本上丢消息
//!
//! PTL 是 provider 对“这一次请求”的拒绝；持久化历史仍然完整，下一次请求可能需要它。
//! 因此 [`drop_oldest_groups`] 返回新的消息列表，调用方只把结果用于重试请求。
//!
//! # “组”的定义
//!
//! 一个 group 是一个 user 消息及其后的 assistant/toolResult 消息，直到下一个 user。
//! 开头的 system 消息不属于任何 group，永远保留。丢弃 group 不会拆开
//! `assistant(tool_calls)` 与其 `tool_result`。
//!
//! # 至少留一组
//!
//! 最大丢弃次数为 `min(max_retries, groups.len() - 1)`；即使配置更大，也不会把历史
//! 丢空。

use std::borrow::{Borrow, Cow};
use std::collections::{HashMap, HashSet};

use crate::messages::convert_to_llm;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, Message};

/// PTL 头部丢弃的最大次数。
pub const MAX_PTL_RETRIES: usize = 3;
pub(crate) const CONTEXT_TOO_LONG: &str = "This conversation is too long for the current model. \
    Run /model to switch to a model that can handle a longer conversation, or shorten your next request.";

/// provider overflow 的恢复动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverflowAction {
    /// 第一次 overflow：带着压缩后的上下文重试一次。
    CompactAndRetry,
    /// 第二次 overflow：明确失败，不再无限重试。
    Fail {
        /// 用户可见错误文本。
        message: String,
    },
}

/// provider overflow 恢复状态机：每次请求生命周期内只允许一次 compact+retry。
#[derive(Debug, Clone, Default)]
pub struct OverflowRecovery {
    attempts: usize,
}

impl OverflowRecovery {
    /// 新建（0 次尝试）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 已尝试次数。
    pub fn attempts(&self) -> usize {
        self.attempts
    }

    /// provider 报告 context overflow 时调用。
    pub fn on_overflow(&mut self) -> OverflowAction {
        self.attempts += 1;
        if self.attempts == 1 {
            OverflowAction::CompactAndRetry
        } else {
            OverflowAction::Fail {
                message: format!("Your earlier messages are still saved. {CONTEXT_TOO_LONG}"),
            }
        }
    }

    /// 成功恢复后重置（下一次独立请求仍允许一次恢复）。
    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

fn is_system(message: &AgentMessage) -> bool {
    message.role() == "system"
}

/// Mark every cut that would keep observed tool calls and results on the same side.
pub(crate) fn paired_boundaries<M: Borrow<Message>>(
    len: usize,
    messages: impl IntoIterator<Item = (usize, M)>,
) -> Vec<bool> {
    let mut calls = HashMap::new();
    let mut result_ends = vec![0; len];
    for (index, message) in messages {
        match message.borrow() {
            Message::Assistant(assistant) => {
                for block in &assistant.content {
                    if let AssistantContentBlock::ToolCall(call) = block {
                        calls.insert(call.id.clone(), index);
                    }
                }
            }
            Message::ToolResult(result) => {
                if let Some(&call) = calls.get(result.tool_call_id.as_str()) {
                    result_ends[call] = index.max(result_ends[call]);
                }
            }
            _ => {}
        }
    }
    let mut latest_result = 0;
    std::iter::once(true)
        .chain(result_ends.into_iter().enumerate().map(|(index, result)| {
            latest_result = latest_result.max(result);
            latest_result <= index
        }))
        .collect()
}

pub(crate) fn tool_pairing_message(message: &AgentMessage) -> Option<Cow<'_, Message>> {
    match message {
        AgentMessage::Standard(message) => Some(Cow::Borrowed(message)),
        _ if matches!(message.role(), "assistant" | "toolResult") => {
            convert_to_llm(std::slice::from_ref(message))
                .into_iter()
                .next()
                .map(Cow::Owned)
        }
        _ => None,
    }
}

pub(crate) fn paired_agent_boundaries<'a>(
    len: usize,
    messages: impl IntoIterator<Item = (usize, &'a AgentMessage)>,
) -> Vec<bool> {
    paired_boundaries(
        len,
        messages.into_iter().filter_map(|(index, message)| {
            tool_pairing_message(message).map(|message| (index, message))
        }),
    )
}

pub(crate) fn paired_message_boundaries(messages: &[AgentMessage]) -> Vec<bool> {
    paired_agent_boundaries(messages.len(), messages.iter().enumerate())
}

fn group_starts(messages: &[AgentMessage], paired: &[bool]) -> Vec<usize> {
    let first = messages.iter().position(|message| !is_system(message));
    first
        .into_iter()
        .chain(messages.iter().enumerate().filter_map(|(index, message)| {
            (first.is_some_and(|first| index > first) && paired[index] && message.role() == "user")
                .then_some(index)
        }))
        .collect()
}

/// Pick a complete-group head trim, sized by the estimated rejected input.
pub(crate) fn retry_head_start(messages: &[AgentMessage], costs: &[u64]) -> Option<usize> {
    let paired = paired_message_boundaries(messages);
    let starts = group_starts(messages, &paired);
    let candidates = starts.get(1..)?;
    let target = costs.iter().copied().sum::<u64>().div_ceil(5);
    let mut dropped = 0u64;
    let mut previous = 0;
    for &index in candidates {
        dropped = costs[previous..index]
            .iter()
            .fold(dropped, |sum, &cost| sum.saturating_add(cost));
        if dropped >= target {
            return Some(index);
        }
        previous = index;
    }
    candidates.last().copied()
}

/// 把消息切成 group：开头 system 消息单独保留，其余在未跨工具配对的 user 消息处开组。
pub fn group_messages(messages: &[AgentMessage]) -> (Vec<AgentMessage>, Vec<Vec<AgentMessage>>) {
    let starts = group_starts(messages, &paired_message_boundaries(messages));
    let prefix_end = starts.first().copied().unwrap_or(messages.len());
    let groups = starts
        .iter()
        .copied()
        .zip(
            starts
                .iter()
                .copied()
                .skip(1)
                .chain(std::iter::once(messages.len())),
        )
        .map(|(start, end)| messages[start..end].to_vec())
        .collect();
    (messages[..prefix_end].to_vec(), groups)
}

/// 丢弃最旧的 `drop_groups` 组，保留至少一组。
///
/// 返回 `(messages, dropped)`；`dropped` 为实际丢弃的组数（可能小于请求值）。
pub fn drop_oldest_groups(
    messages: &[AgentMessage],
    drop_groups: usize,
) -> (Vec<AgentMessage>, usize) {
    let starts = group_starts(messages, &paired_message_boundaries(messages));
    let dropped = drop_groups.min(starts.len().saturating_sub(1));
    if dropped == 0 {
        return (messages.to_vec(), 0);
    }
    let plan = messages[..starts[0]]
        .iter()
        .chain(&messages[starts[dropped]..])
        .cloned()
        .collect();
    (plan, dropped)
}

/// 生成最多 [`MAX_PTL_RETRIES`] 次 PTL 重试计划。
///
/// 第 N 个计划丢弃最旧的 N 个 group；计划长度受“至少留一组”限制。
pub fn plan_ptl_retries(messages: &[AgentMessage]) -> Vec<Vec<AgentMessage>> {
    let starts = group_starts(messages, &paired_message_boundaries(messages));
    let max_drop = MAX_PTL_RETRIES.min(starts.len().saturating_sub(1));
    (1..=max_drop)
        .map(|drop| drop_oldest_groups(messages, drop).0)
        .filter(|plan| retry_plan_is_paired(messages, plan))
        .collect()
}

/// 配对完整性检查：丢弃后不允许出现“tool_result 在 tool_call 之前”的孤立结果。
pub fn retry_plan_is_paired(original: &[AgentMessage], plan: &[AgentMessage]) -> bool {
    let call_ids = |messages: &[AgentMessage]| {
        messages
            .iter()
            .filter_map(tool_pairing_message)
            .fold(HashSet::new(), |mut ids, message| {
                if let Message::Assistant(assistant) = message.as_ref() {
                    for block in &assistant.content {
                        if let AssistantContentBlock::ToolCall(call) = block {
                            ids.insert(call.id.clone());
                        }
                    }
                }
                ids
            })
    };
    let original_calls = call_ids(original);
    let plan_calls = call_ids(plan);
    !plan.iter().filter_map(tool_pairing_message).any(|message| {
        matches!(message.as_ref(), Message::ToolResult(result)
            if original_calls.contains(&result.tool_call_id) && !plan_calls.contains(&result.tool_call_id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> AgentMessage {
        AgentMessage::Standard(Message::User(kiana_ai::types::UserMessage {
            role: kiana_ai::types::UserRole::User,
            content: kiana_ai::types::UserContent::Text(text.to_string()),
            timestamp: 0,
        }))
    }

    fn assistant_with_call(id: &str) -> AgentMessage {
        AgentMessage::Standard(Message::Assistant(kiana_ai::types::AssistantMessage {
            role: kiana_ai::types::AssistantRole::Assistant,
            content: vec![kiana_ai::types::AssistantContentBlock::ToolCall(
                kiana_ai::types::ToolCall {
                    kind_tool_call: Default::default(),
                    id: id.to_string(),
                    name: "read".to_string(),
                    arguments: Default::default(),
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                },
            )],
            usage: Default::default(),
            stop_reason: kiana_ai::types::StopReason::Stop,
            timestamp: 0,
            ..Default::default()
        }))
    }

    fn tool_result(id: &str) -> AgentMessage {
        AgentMessage::Standard(Message::ToolResult(kiana_ai::types::ToolResultMessage {
            role: Default::default(),
            tool_call_id: id.to_string(),
            tool_name: "read".to_string(),
            content: vec![kiana_ai::types::UserContentBlock::Text(
                kiana_ai::types::TextContent {
                    kind_text: kiana_ai::types::TextKind::Text,
                    text: "ok".to_string(),
                    text_signature: None,
                },
            )],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        }))
    }

    #[test]
    fn groups_start_at_user_and_keep_tool_pairs() {
        let messages = vec![
            user("one"),
            assistant_with_call("a"),
            tool_result("a"),
            user("two"),
            assistant_with_call("b"),
            tool_result("b"),
        ];
        let (_, groups) = group_messages(&messages);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 3);
        assert_eq!(groups[1].len(), 3);
    }

    #[test]
    fn drop_keeps_at_least_one_group_and_pairs() {
        let messages = vec![
            user("one"),
            assistant_with_call("a"),
            tool_result("a"),
            user("two"),
            assistant_with_call("b"),
            tool_result("b"),
        ];
        let (plan, dropped) = drop_oldest_groups(&messages, 99);
        assert_eq!(dropped, 1);
        assert_eq!(plan.len(), 3);
        assert!(retry_plan_is_paired(&messages, &plan));
        let (unchanged, dropped) = drop_oldest_groups(&[user("only")], 1);
        assert_eq!(dropped, 0);
        assert_eq!(unchanged.len(), 1);
    }

    #[test]
    fn plans_are_capped_at_three() {
        let mut messages = Vec::new();
        for index in 0..6 {
            messages.push(user(&format!("u{index}")));
            messages.push(assistant_with_call(&format!("c{index}")));
            messages.push(tool_result(&format!("c{index}")));
        }
        let plans = plan_ptl_retries(&messages);
        assert_eq!(plans.len(), 3);
        assert!(retry_plan_is_paired(&messages, &plans[0]));
        assert!(retry_plan_is_paired(&messages, &plans[2]));
    }

    #[test]
    fn overflow_recovers_only_once() {
        let mut recovery = OverflowRecovery::new();
        assert_eq!(recovery.on_overflow(), OverflowAction::CompactAndRetry);
        let second = recovery.on_overflow();
        assert!(matches!(second, OverflowAction::Fail { .. }));
        if let OverflowAction::Fail { message } = second {
            assert!(message.contains("Your earlier messages are still saved."));
            assert!(message.contains("Run /model"));
        }
        recovery.reset();
        assert_eq!(recovery.on_overflow(), OverflowAction::CompactAndRetry);
    }
}
