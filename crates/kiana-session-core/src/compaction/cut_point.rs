//! 基于原始条目及投影条目的切点与 turn 起点选择。

use std::collections::HashSet;

use crate::session_manager::{ProjectedSessionEntry, SessionEntry};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;

use super::{CutPointResult, context_messages_for_entry, estimate_tokens};
use crate::compaction::ptl::paired_agent_boundaries;

/// 是否是合法切点消息（toolResult 必须紧跟其 toolCall，因此不能切）。
///
/// TS: `compaction.ts#isCutPointMessage`
fn is_cut_point_message(message: &AgentMessage) -> bool {
    matches!(
        message.role(),
        "user" | "assistant" | "bashExecution" | "custom" | "branchSummary" | "compactionSummary"
    )
}

/// 是否是 turn 起始消息。
///
/// TS: `compaction.ts#isTurnStartMessage`
fn is_turn_start_message(message: &AgentMessage) -> bool {
    matches!(
        message.role(),
        "user" | "bashExecution" | "custom" | "branchSummary" | "compactionSummary"
    )
}

/// 条目是否是 turn 起点（compaction 条目永远不是）。
///
/// TS: `compaction.ts#isTurnStartEntry`
fn is_turn_start_entry(entry: &SessionEntry) -> bool {
    if entry.kind() == "compaction" {
        return false;
    }
    context_messages_for_entry(entry)
        .iter()
        .any(is_turn_start_message)
}

fn pairing_boundaries(entries: &[SessionEntry]) -> Vec<bool> {
    let messages = entries.iter().enumerate().flat_map(|(index, entry)| {
        context_messages_for_entry(entry)
            .into_iter()
            .filter_map(move |message| {
                crate::compaction::ptl::tool_pairing_message(&message)
                    .map(|message| (index, message.into_owned()))
            })
    });
    crate::compaction::ptl::paired_boundaries(entries.len(), messages)
}

/// 找到包含给定条目下标的 turn 起点。
///
/// `entry_index` 会先裁剪到 `entries.len() - 1`；若仍然小于 `start_index`（或 `entries`
/// 为空）就返回 `None`。否则从 `entry_index` 开始向下标递减方向扫描到 `start_index`，
/// 返回最近的 turn 起点条目下标（见 `is_turn_start_entry`）。
///
/// TS: `compaction.ts#findTurnStartIndex`（TS 返回 `-1`，Rust 用 `None`）
pub fn find_turn_start_index(
    entries: &[SessionEntry],
    entry_index: usize,
    start_index: usize,
) -> Option<usize> {
    let last_index = entries.len().checked_sub(1)?;
    let entry_index = entry_index.min(last_index);
    if entry_index < start_index {
        return None;
    }
    (start_index..=entry_index)
        .rev()
        .find(|&index| is_turn_start_entry(&entries[index]))
}

/// 找出保留约 `keepRecentTokens` 的切点。
///
/// 从最新往回累加消息估算，达到预算后停在最近的有效切点；随后把不影响上下文的元数据条目
/// 一并划入保留区。切在 assistant 消息上时返回被切开的 turn 起点。
///
/// `start_index..end_index` 是条目下标区间，`end_index` 会被裁剪到 `entries.len()`；
/// 正常区间（`start_index < end_index`）下返回的 `first_kept_entry_index` 落在
/// `[start_index, end_index)` 内，区间为空时原样返回 `start_index`。算法分三步，
/// 与 TS 的 `findCutPoint` 一一对应：
///
/// 1. 收集区间内所有合法切点（`is_cut_point_message`）；一个都没有时保留全部，直接返回
///    `start_index`。
/// 2. 从 `end_index - 1` 向前累加每个条目的上下文消息估算 token（估算为 0 的条目跳过，
///    既不累加也不触发预算）。首次达到 `keep_recent_tokens` 时，选“不小于当前下标”的
///    最近切点，使切点尽量靠近预算边界。若尾随 toolResult 自身就超预算、找不到 `>=`
///    当前下标的切点，则退回最后一个切点，避免把 assistant 的 toolCall 与结果拆开。
/// 3. 切点向前回扫连续的无上下文消息条目（模型/thinking 变更、label 等），把它们并入
///    保留区；遇到压缩条目或带消息的条目立即停止。
///
/// 若切点不在 turn 起点，再回找该 turn 起点并标记 `is_split_turn`。
///
/// TS: `compaction.ts#findCutPoint`
pub fn find_cut_point(
    entries: &[SessionEntry],
    start_index: usize,
    end_index: usize,
    keep_recent_tokens: u64,
) -> CutPointResult {
    // JS 越界读取会抛错；Rust 侧把范围裁剪到实际条目数（调用方应传 entries.len()）。
    let end_index = end_index.min(entries.len());
    // 阶段 1：收集合法切点；区间内没有切点时返回 start_index，等价于“全部保留”。
    let paired = pairing_boundaries(&entries[..end_index]);
    let cut_points: Vec<_> = (start_index..end_index)
        .filter(|&index| {
            paired[index]
                && entries[index].kind() != "compaction"
                && context_messages_for_entry(&entries[index])
                    .iter()
                    .any(is_cut_point_message)
        })
        .collect();
    if cut_points.is_empty() {
        return CutPointResult {
            first_kept_entry_index: start_index,
            turn_start_index: None,
            is_split_turn: false,
        };
    }

    let mut accumulated_tokens = 0u64;
    let mut cut_index = cut_points[0];

    // 阶段 2：从最新条目向前累计估算 token，越过预算后停在最近的合法切点。
    if end_index > start_index {
        for index in (start_index..end_index).rev() {
            let message_tokens = context_messages_for_entry(&entries[index])
                .iter()
                .map(estimate_tokens)
                .fold(0, u64::saturating_add);
            if message_tokens == 0 {
                continue;
            }
            accumulated_tokens = accumulated_tokens.saturating_add(message_tokens);
            if accumulated_tokens >= keep_recent_tokens {
                // 优先取 >= 当前下标的最接近切点；尾随 tool results 自身超预算时退回最后
                // 一个切点（保留它们的 assistant toolCall）。
                cut_index = cut_points
                    .iter()
                    .find(|&&candidate| candidate >= index)
                    .copied()
                    .unwrap_or_else(|| *cut_points.last().unwrap_or(&cut_points[0]));
                break;
            }
        }
    }

    // 阶段 3：把切点前连续的无上下文条目并入保留区。
    // 回扫不影响上下文的相邻元数据条目。
    while cut_index > start_index {
        let previous = &entries[cut_index - 1];
        if previous.kind() == "compaction" || !context_messages_for_entry(previous).is_empty() {
            break;
        }
        cut_index -= 1;
    }

    let starts_turn = is_turn_start_entry(&entries[cut_index]);
    let turn_start_index = if starts_turn {
        None
    } else {
        (start_index..=cut_index)
            .rev()
            .find(|&index| paired[index] && is_turn_start_entry(&entries[index]))
    };

    CutPointResult {
        first_kept_entry_index: cut_index,
        is_split_turn: !starts_turn && turn_start_index.is_some(),
        turn_start_index,
    }
}

/// 是否是投影条目的 turn 起点。
///
/// TS: `compaction.ts#isProjectedTurnStart`
fn is_projected_turn_start(entry: &ProjectedSessionEntry) -> bool {
    if entry.source_entry.kind() == "compaction" {
        return false;
    }
    entry.messages.iter().any(is_turn_start_message)
}

fn projected_pairing_boundaries(entries: &[ProjectedSessionEntry]) -> Vec<bool> {
    paired_agent_boundaries(
        entries.len(),
        entries
            .iter()
            .enumerate()
            .flat_map(|(index, entry)| entry.messages.iter().map(move |message| (index, message))),
    )
}

/// 在配对完整的投影切点中寻找 turn 起点。
fn find_projected_turn_start_index(
    entries: &[ProjectedSessionEntry],
    paired: &[bool],
    entry_index: usize,
    start_index: usize,
) -> Option<usize> {
    let last_index = entries.len().checked_sub(1)?;
    let entry_index = entry_index.min(last_index);
    if entry_index < start_index {
        return None;
    }
    (start_index..=entry_index)
        .rev()
        .find(|&index| paired[index] && is_projected_turn_start(&entries[index]))
}

/// 在应用了 context edits 的投影上选切点；被省略的消息不计入预算。
pub(super) fn find_projected_cut_point(
    entries: &[ProjectedSessionEntry],
    start_index: usize,
    end_index: usize,
    keep_recent_tokens: u64,
) -> CutPointResult {
    let end_index = end_index.min(entries.len());
    // 阶段 1：收集投影后仍含合法切点消息的条目。
    let paired = projected_pairing_boundaries(&entries[..end_index]);
    let mut cut_points: Vec<usize> = Vec::new();
    if end_index > start_index {
        for (index, entry) in entries
            .iter()
            .enumerate()
            .take(end_index.min(entries.len()))
            .skip(start_index)
        {
            if paired[index]
                && entry.source_entry.kind() != "compaction"
                && entry.messages.iter().any(is_cut_point_message)
            {
                cut_points.push(index);
            }
        }
    }
    if cut_points.is_empty() {
        return CutPointResult {
            first_kept_entry_index: start_index,
            turn_start_index: None,
            is_split_turn: false,
        };
    }

    let mut accumulated_tokens = 0u64;
    let mut exceeded_budget = false;
    let mut cut_index = cut_points[0];
    // 从最新投影条目向前累计 token。
    if end_index > start_index {
        for index in (start_index..end_index).rev() {
            let message_tokens = entries[index]
                .messages
                .iter()
                .map(estimate_tokens)
                .fold(0, u64::saturating_add);
            if message_tokens == 0 {
                continue;
            }
            accumulated_tokens = accumulated_tokens.saturating_add(message_tokens);
            if accumulated_tokens >= keep_recent_tokens {
                exceeded_budget = true;
                cut_index = cut_points
                    .iter()
                    .find(|&&candidate| candidate >= index)
                    .copied()
                    .unwrap_or_else(|| *cut_points.last().unwrap_or(&cut_points[0]));
                break;
            }
        }
    }

    // 只允许跨过封闭且完全不可见的恢复后缀，避免跨越尚未发送的输入。
    let suffix = slice_range(entries, cut_index + 1, end_index);
    let is_intrinsically_visible = |entry: &ProjectedSessionEntry| {
        entry.source_entry.kind() != "context_edit"
            && !context_messages_for_entry(&entry.source_entry).is_empty()
    };
    let is_omitted = |entry: &ProjectedSessionEntry| {
        is_intrinsically_visible(entry) && entry.messages.is_empty()
    };
    let omitted_suffix_ids: HashSet<&str> = suffix
        .iter()
        .filter(|entry| is_omitted(entry))
        .map(|entry| entry.source_entry.id())
        .collect();
    // 可整体跳过的后缀不能改写仍可见的条目。
    let has_external_replacement = suffix.iter().any(|entry| {
        let Some((replacement_is_not_null, target_id)) = context_edit_state(&entry.source_entry)
        else {
            return false;
        };
        replacement_is_not_null && !omitted_suffix_ids.contains(target_id.as_str())
    });
    let is_recovery_omission_suffix = exceeded_budget
        && !has_external_replacement
        && suffix.iter().any(|entry| {
            matches!(&entry.source_entry, SessionEntry::Message(message) if message.message.role() == "assistant")
                && is_omitted(entry)
        })
        && suffix.iter().all(|entry| {
            entry.source_entry.kind() != "compaction"
                && (!is_intrinsically_visible(entry) || is_omitted(entry))
        });
    if is_recovery_omission_suffix {
        cut_index += 1;
    }

    // 与条目版一致的元数据回扫：把切点前连续的无投影消息条目并入保留区。
    while cut_index > start_index {
        let previous = &entries[cut_index - 1];
        if previous.source_entry.kind() == "compaction" || !previous.messages.is_empty() {
            break;
        }
        cut_index -= 1;
    }

    // 切点落在 turn 中间时记录 turn 起点，供 compact 生成前缀摘要。
    let starts_turn = entries.get(cut_index).is_some_and(is_projected_turn_start);
    let turn_start_index = if starts_turn {
        None
    } else {
        find_projected_turn_start_index(entries, &paired, cut_index, start_index)
    };
    CutPointResult {
        first_kept_entry_index: cut_index,
        is_split_turn: !starts_turn && turn_start_index.is_some(),
        turn_start_index,
    }
}

/// 返回 `context_edit` 的 `(replacement !== null, targetId)`。
fn context_edit_state(entry: &SessionEntry) -> Option<(bool, String)> {
    match entry {
        SessionEntry::ContextEdit(edit) => {
            Some((edit.replacement.is_some(), edit.target_id.clone()))
        }
        SessionEntry::Unknown(object) if entry.kind() == "context_edit" => Some((
            !matches!(object.get("replacement"), Some(JsonValue::Null)),
            object
                .get("targetId")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string(),
        )),
        _ => None,
    }
}

/// TS `array.slice(start, end)` 的 Rust 版本：越界裁剪，`end <= start` 返回空切片。
pub(super) fn slice_range<T>(items: &[T], start: usize, end: usize) -> &[T] {
    if start >= items.len() || end <= start {
        return &[];
    }
    &items[start..end.min(items.len())]
}
