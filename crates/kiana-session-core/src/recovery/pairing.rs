//! 请求视图与结构问题的按段位置配对（multiset，不按 id 全局去重）。
//!
//! 按 `user` 消息切分 turn 段；段内 tool result 与调用槽位一对一配对，避免跨 turn
//! 复用 `tool_call_id` 或同批重复 id 时被误判为孤儿或已应答。

use std::cmp::Reverse;
use std::collections::HashMap;

use kiana_agent_core::AgentMessage;

use super::{
    DEFAULT_RECOVERY_ERROR_MAX_CHARS, DegradedIssue, DegradedIssueKind, RecoveryPlan,
    RepairedRequestView, RequestViewRepair, ToolCallRef, synthetic_failed_tool_result, tool_result,
};

struct Slot<'a> {
    entry_id: &'a str,
    call_id: String,
    tool_name: String,
    msg_idx: usize,
    matched: bool,
}

struct Fold {
    /// 每个输入消息下标：true 表示该 result 已配对、应保留。
    keep_result: Vec<bool>,
    /// 未匹配 result 的消息下标（按输入顺序）。
    unmatched_results: Vec<usize>,
    /// 未配对 result 是否连段内同名槽位都没有（孤儿），否则为重复。
    orphan_flags: Vec<bool>,
    /// 未配对槽位的消息下标、条目 id、call_id、tool_name（按槽位顺序）。
    unfilled_slots: Vec<(usize, String, String, String)>,
}

fn has_call_in(items: &[(&str, &AgentMessage)], start: usize, end: usize, id: &str) -> bool {
    items[start..end]
        .iter()
        .any(|(_, message)| slots_of(message).iter().any(|call| call.call_id == id))
}

fn slots_of(message: &AgentMessage) -> Vec<ToolCallRef> {
    super::tool_call_ids(message)
}

fn fold_segments(items: &[(&str, &AgentMessage)]) -> Fold {
    let mut fold = Fold {
        keep_result: vec![false; items.len()],
        unmatched_results: Vec::new(),
        orphan_flags: Vec::new(),
        unfilled_slots: Vec::new(),
    };
    let mut seg_start = 0;
    while seg_start < items.len() {
        let mut seg_end = seg_start + 1;
        while seg_end < items.len() && items[seg_end].1.role() != "user" {
            seg_end += 1;
        }
        fold_segment(items, seg_start, seg_end, &mut fold);
        seg_start = seg_end;
    }
    fold
}

fn fold_segment(items: &[(&str, &AgentMessage)], start: usize, end: usize, fold: &mut Fold) {
    let mut slots: Vec<Slot<'_>> = Vec::new();
    for (offset, (entry_id, message)) in items[start..end].iter().enumerate() {
        for call in slots_of(message) {
            slots.push(Slot {
                entry_id,
                call_id: call.call_id,
                tool_name: call.tool_name,
                msg_idx: start + offset,
                matched: false,
            });
        }
    }

    for (offset, (_, message)) in items[start..end].iter().enumerate() {
        let Some((result_id, _)) = tool_result(message) else {
            continue;
        };
        let r_idx = start + offset;
        // 1. 优先配前面最近一个未占槽位（同一条 assistant 内按槽位顺序）；2. 否则配后面最近的槽位。
        let before = slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.matched && slot.call_id == result_id && slot.msg_idx < r_idx)
            .max_by_key(|(k, slot)| (slot.msg_idx, Reverse(*k)))
            .map(|(k, _)| k);
        let target = before.or_else(|| {
            slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| {
                    !slot.matched && slot.call_id == result_id && slot.msg_idx > r_idx
                })
                .min_by_key(|(k, slot)| (slot.msg_idx, *k))
                .map(|(k, _)| k)
        });
        if let Some(k) = target {
            slots[k].matched = true;
            fold.keep_result[r_idx] = true;
        } else {
            let has_slot_anywhere = has_call_in(items, start, end, result_id);
            fold.unmatched_results.push(r_idx);
            fold.orphan_flags.push(!has_slot_anywhere);
        }
    }
    for slot in slots {
        if !slot.matched {
            fold.unfilled_slots.push((
                slot.msg_idx,
                slot.entry_id.to_string(),
                slot.call_id,
                slot.tool_name,
            ));
        }
    }
}

pub(super) fn structural_issues(items: &[(&str, &AgentMessage)]) -> Vec<DegradedIssue> {
    let fold = fold_segments(items);
    let mut issues = Vec::new();
    for (idx, r_idx) in fold.unmatched_results.iter().enumerate() {
        let (entry_id, message) = items[*r_idx];
        let (tool_call_id, tool_name) = tool_result(message).unwrap_or(("", None));
        issues.push(DegradedIssue {
            kind: if fold.orphan_flags[idx] {
                DegradedIssueKind::OrphanToolResult
            } else {
                DegradedIssueKind::DuplicateToolResult
            },
            entry_id: entry_id.to_string(),
            tool_call_id: tool_call_id.to_string(),
            tool_name: tool_name.map(str::to_string),
        });
    }
    for (_, entry_id, call_id, tool_name) in &fold.unfilled_slots {
        issues.push(DegradedIssue {
            kind: DegradedIssueKind::DanglingToolCall,
            entry_id: entry_id.clone(),
            tool_call_id: call_id.clone(),
            tool_name: Some(tool_name.clone()),
        });
    }
    issues
}

pub(super) fn repair_view(messages: &[AgentMessage], plan: &RecoveryPlan) -> RepairedRequestView {
    let items: Vec<(&str, &AgentMessage)> = messages.iter().map(|m| ("", m)).collect();
    let fold = fold_segments(&items);

    let mut synth_budget: HashMap<String, usize> = HashMap::new();
    let mut synth_names: HashMap<String, String> = HashMap::new();
    for repair in &plan.request_view_repairs {
        if let RequestViewRepair::InsertSyntheticToolResult {
            tool_call_id,
            tool_name,
            ..
        } = repair
        {
            *synth_budget.entry(tool_call_id.clone()).or_insert(0) += 1;
            synth_names
                .entry(tool_call_id.clone())
                .or_insert_with(|| tool_name.clone());
        }
    }

    // 只在计划允许的位置补合成结果，避免审批持有或跨段重复时多补。
    let mut synth_after: HashMap<usize, Vec<ToolCallRef>> = HashMap::new();
    let mut synthesized_tool_results = Vec::new();
    for (msg_idx, _, call_id, tool_name) in &fold.unfilled_slots {
        let Some(budget) = synth_budget.get_mut(call_id) else {
            continue;
        };
        if *budget == 0 {
            continue;
        }
        *budget -= 1;
        let name = synth_names
            .get(call_id)
            .cloned()
            .unwrap_or_else(|| tool_name.clone());
        synth_after.entry(*msg_idx).or_default().push(ToolCallRef {
            call_id: call_id.clone(),
            tool_name: name,
        });
        synthesized_tool_results.push(call_id.clone());
    }

    let mut out = Vec::with_capacity(messages.len());
    let mut removed_orphan_results = Vec::new();
    for (idx, message) in messages.iter().enumerate() {
        if tool_result(message).is_some() && !fold.keep_result[idx] {
            removed_orphan_results.push(
                tool_result(message)
                    .map(|(id, _)| id)
                    .unwrap_or("")
                    .to_string(),
            );
            continue;
        }
        out.push(message.clone());
        if let Some(extra) = synth_after.get(&idx) {
            for call in extra {
                out.push(synthetic_failed_tool_result(
                    call,
                    DEFAULT_RECOVERY_ERROR_MAX_CHARS,
                ));
            }
        }
    }

    RepairedRequestView {
        messages: out,
        removed_orphan_results,
        synthesized_tool_results,
    }
}
