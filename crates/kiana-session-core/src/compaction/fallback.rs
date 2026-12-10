//! 确定性 no-LLM 压缩回退。
//!
//! 模型摘要失败或不可用时，读取待压缩消息与旧摘要，折叠工具活动并保留可继续的任务状态。
//! 结果始终小于被取代的内容，且不超过调用方的恢复配额。

use std::collections::HashSet;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;
use kiana_core::locale::OutputLanguage;
use serde_json::json;

use crate::compaction::pruning::{is_tool_result, typed_user_text};
use crate::compaction::structured_summary::language::chinese_prose;
use crate::compaction::structured_summary::{StructuredSummary, parse_checkpoint};
use crate::compaction::utils::{compute_file_lists, summary_file_items};
use crate::compaction::{CompactionPreparation, CompactionResult, estimate_tokens};

mod activity;
mod text;

use activity::summarize_activity;
use text::{fallback_line, fit_summary};

/// 回退摘要配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackConfig {
    /// 摘要文本必须适配的 token 上限（recovery target）。
    pub recovery_target_tokens: u64,
    /// 保留多少条最近 assistant 文本。
    pub keep_recent_assistants: usize,
    /// 来自本轮被折叠消息的用户摘录上限，包含用作目标的摘录。
    pub max_user_lines: usize,
    /// 单条摘录的最大字符数。
    pub max_line_chars: usize,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            recovery_target_tokens: 20_000,
            keep_recent_assistants: 3,
            max_user_lines: 20,
            max_line_chars: 500,
        }
    }
}

/// 回退结果。
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackSummary {
    /// 可直接提交的压缩结果（`usage == None`）。
    pub result: CompactionResult,
    /// 摘要文本的估算 token。
    pub summary_tokens: u64,
    /// 被折叠消息的估算 token。
    pub input_tokens: u64,
}

/// 文本的保守 token 估算：`ceil(chars / 4)`。
pub fn estimate_text_tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

const MAX_RETAINED_OPEN_OBJECTIVES: usize = 8;
const MAX_OPEN_OBJECTIVES: usize = 12;
const MAX_MEDIA_HANDLES: usize = 16;

fn dedup_and_cap(
    items: &mut Vec<String>,
    max_items: usize,
    max_chars: Option<usize>,
    preserve_first: bool,
) {
    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        let normalized = match max_chars {
            Some(limit) => fallback_line(&item, limit),
            None => item.trim().to_owned(),
        };
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            unique.push(normalized);
        }
    }
    if unique.len() > max_items {
        let excess = unique.len() - max_items;
        if preserve_first && max_items > 1 {
            unique.drain(1..=excess);
        } else {
            unique.drain(..excess);
        }
    }
    *items = unique;
}

fn retain_previous(previous: Option<&str>, config: &FallbackConfig) -> StructuredSummary {
    let Some(previous) = previous.filter(|text| !text.trim().is_empty()) else {
        return StructuredSummary::default();
    };
    let max_chars = config.max_line_chars.min(500);
    let Some(mut summary) = parse_checkpoint(previous) else {
        return StructuredSummary {
            details: vec![fallback_line(previous, max_chars)],
            ..StructuredSummary::default()
        };
    };
    summary.objective = fallback_line(&summary.objective, max_chars);
    for list in [
        &mut summary.details,
        &mut summary.completed,
        &mut summary.active,
        &mut summary.blocked,
        &mut summary.next,
    ] {
        list.truncate(4);
        for item in list {
            *item = fallback_line(item, max_chars);
        }
    }
    dedup_and_cap(
        &mut summary.open_objectives,
        MAX_RETAINED_OPEN_OBJECTIVES,
        Some(max_chars),
        true,
    );
    dedup_and_cap(
        &mut summary.media_handles,
        MAX_MEDIA_HANDLES,
        Some(max_chars),
        false,
    );
    summary
}

fn cap_structured_carry(summary: &mut StructuredSummary, carried: &mut usize) {
    dedup_and_cap(&mut summary.media_handles, MAX_MEDIA_HANDLES, None, false);
    *carried = (*carried).min(summary.open_objectives.len());
    if summary.open_objectives.len() > MAX_OPEN_OBJECTIVES {
        let excess = summary.open_objectives.len() - MAX_OPEN_OBJECTIVES;
        let fresh_count = summary.open_objectives.len() - *carried;
        let drop_fresh = excess.min(fresh_count.saturating_sub(1));
        if drop_fresh > 0 {
            summary
                .open_objectives
                .drain(*carried..*carried + drop_fresh);
        }
        let still_excess = summary
            .open_objectives
            .len()
            .saturating_sub(MAX_OPEN_OBJECTIVES);
        if still_excess > 0 && *carried > 0 {
            let drop_carried = still_excess.min(*carried);
            let start = usize::from(*carried > drop_carried);
            summary.open_objectives.drain(start..start + drop_carried);
            *carried -= drop_carried;
        }
    }
}

fn fit_fallback_summary(
    mut structured: StructuredSummary,
    mut carried: usize,
    target_tokens: u64,
) -> Option<String> {
    if let Some(text) = fit_summary(structured.clone(), carried, target_tokens) {
        return Some(text);
    }
    if target_tokens == 0 {
        return None;
    }
    while !structured.media_handles.is_empty() {
        let keep = structured.media_handles.len() / 2;
        let drop = structured.media_handles.len() - keep;
        structured.media_handles.drain(..drop);
        if let Some(text) = fit_summary(structured.clone(), carried, target_tokens) {
            return Some(text);
        }
    }
    while carried > 0 {
        let remove = carried.saturating_sub(1);
        structured.open_objectives.remove(remove);
        carried -= 1;
        if let Some(text) = fit_summary(structured.clone(), carried, target_tokens) {
            return Some(text);
        }
    }
    None
}

/// 构造确定性回退压缩结果。
///
/// 返回 `None` 表示无法保证严格更小（例如输入本来就只有一条短消息），调用方应保留
/// 原历史并报告失败。
pub fn build_fallback_result(
    preparation: &CompactionPreparation,
    config: &FallbackConfig,
) -> Option<FallbackSummary> {
    build_fallback_result_with_language(preparation, config, None)
}

/// Use the configured language for deterministic fallback text when a translation is available.
pub fn build_fallback_result_with_language(
    preparation: &CompactionPreparation,
    config: &FallbackConfig,
    output_language: Option<&str>,
) -> Option<FallbackSummary> {
    if preparation.messages_to_summarize.is_empty() && preparation.turn_prefix_messages.is_empty() {
        return None;
    }
    let messages = preparation
        .messages_to_summarize
        .iter()
        .chain(&preparation.turn_prefix_messages);
    let previous = preparation.previous_summary.as_deref();
    let input_tokens = messages.clone().map(estimate_tokens).fold(
        previous.map_or(0, estimate_text_tokens),
        u64::saturating_add,
    );
    let prior = retain_previous(previous, config);
    let mut carried = prior.open_objectives.len();
    let chinese = match output_language
        .map(OutputLanguage::from)
        .unwrap_or_default()
    {
        OutputLanguage::Auto => messages
            .clone()
            .rev()
            .filter_map(typed_user_text)
            .find(|text| !text.trim().is_empty())
            .as_deref()
            .map_or_else(|| chinese_prose(&prior.objective), chinese_prose),
        language => language.is_chinese(),
    };
    let mut structured = summarize_activity(messages, prior, config, chinese);
    cap_structured_carry(&mut structured, &mut carried);
    let lists = compute_file_lists(&preparation.file_ops);
    structured.files = summary_file_items(&lists);
    let summary = fit_fallback_summary(
        structured,
        carried,
        config
            .recovery_target_tokens
            .min(input_tokens.saturating_sub(1)),
    )?;
    let summary_tokens = estimate_text_tokens(&summary);
    let mut details = fallback_details_marker();
    details["readFiles"] = json!(lists.read_files);
    details["modifiedFiles"] = json!(lists.modified_files);

    Some(FallbackSummary {
        result: CompactionResult {
            summary,
            first_kept_entry_id: preparation.first_kept_entry_id.clone(),
            tokens_before: preparation.tokens_before,
            estimated_tokens_after: None,
            usage: None,
            details: Some(details),
        },
        summary_tokens,
        input_tokens,
    })
}

/// 仅用于测试/诊断：回退结果是否严格小于输入。
pub fn is_strictly_smaller(result: &FallbackSummary) -> bool {
    result.summary_tokens < result.input_tokens
}

/// 结构化 details 里的回退标记。
pub fn fallback_details_marker() -> JsonValue {
    json!({"fallback": "no-llm", "version": 1})
}

/// 判断消息列表里是否全是 tool 活动（没有 typed user）。
pub fn has_typed_user(messages: &[AgentMessage]) -> bool {
    messages
        .iter()
        .any(|message| typed_user_text(message).is_some())
}

/// 判断是否包含 tool result（供调用方决定是否值得折叠）。
pub fn has_tool_activity(messages: &[AgentMessage]) -> bool {
    messages.iter().any(is_tool_result)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod carry_regression_tests {
    use super::*;
    use kiana_ai::types::{Message, UserContent, UserMessage};

    fn user_msg(text: String, ts: i64) -> AgentMessage {
        AgentMessage::Standard(Message::User(UserMessage {
            role: Default::default(),
            content: UserContent::Text(text),
            timestamp: ts,
        }))
    }

    #[test]
    fn duplicate_prior_objectives_and_multi_generation_growth_never_fail() {
        let duplicate_prior = concat!(
            "TASK AS OF THIS BLOCK\n\n## Objective\nShip v1\n\n## Open objectives\n",
            "- Finish audit\n- Finish audit\n- Finish audit\n- Update docs\n",
            "\n## Media handles\n- artifact://a\n- artifact://a\n- artifact://b\n",
        );
        let config = FallbackConfig {
            recovery_target_tokens: 220,
            ..FallbackConfig::default()
        };
        let mut previous = Some(duplicate_prior.to_owned());
        for generation in 0..10 {
            let prep = CompactionPreparation {
                first_kept_entry_id: "kept".into(),
                messages_to_summarize: vec![user_msg(
                    format!(
                        "Generation {generation} task artifact://gen-{generation} {}",
                        "details ".repeat(80)
                    ),
                    generation as i64 + 1,
                )],
                turn_prefix_messages: Vec::new(),
                is_split_turn: false,
                tokens_before: 4_000,
                previous_summary: previous,
                file_ops: Default::default(),
                settings: Default::default(),
            };
            let result = build_fallback_result(&prep, &config)
                .unwrap_or_else(|| panic!("generation {generation} returned None"));
            assert!(result.summary_tokens <= config.recovery_target_tokens);
            let parsed = StructuredSummary::parse(&result.result.summary).unwrap();
            assert!(parsed.open_objectives.len() <= MAX_OPEN_OBJECTIVES);
            assert!(parsed.media_handles.len() <= MAX_MEDIA_HANDLES);
            previous = Some(result.result.summary);
        }
    }
}
