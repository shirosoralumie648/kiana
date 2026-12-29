//! Plans tool-result trimming when the aggregate projected output reaches its token budget.

use std::collections::HashMap;

use crate::session_manager::SessionEntry;
use kiana_ai::types::{JsonValue, ToolResultMessage};
use kiana_core::artifact_store::ArtifactStore;

use crate::compaction::estimate_tool_result_tokens;

use super::active_history::{ActiveHistory, replacement_tokens};
use super::archive_blocks::archive_text;
use super::messages::{
    blank_result, collect_tool_calls, plain_text_tokens, tool_result_message, tool_result_text,
};
use super::protection::{
    ArtifactReads, artifact_path_from_notice, is_cleared_result, is_protected_result_with_artifacts,
};
use super::{
    AggregateBudgetOutcome, AggregateClearPlan, CLEARED_NOTICE, PruneConfig, PruneRecord,
    cleared_with_artifact_notice,
};

// ============================================================================
// 聚合预算
// ============================================================================

/// 聚合 tool-result token 超限时，从最旧的结果开始清除。
///
/// 原内容在 `store` 存在时完整落盘，占位符写入归档 URI 和工具来源；清空只改
/// `content`，不删除消息、不拆 tool pair。skill/plan/artifact 回读受保护。
///
/// 每次请求前都会跑一次；只需要清除计划的调用方用
/// [`plan_aggregate_tool_result_budget`] 可以避免整段历史的深拷贝。
pub fn enforce_aggregate_tool_result_budget(
    entries: &[SessionEntry],
    max_tokens: u64,
    store: Option<&ArtifactStore>,
    config: &PruneConfig,
) -> AggregateBudgetOutcome {
    let plan = plan_aggregate_tool_result_budget(entries, max_tokens, store, config);
    if plan.cleared.is_empty() {
        return AggregateBudgetOutcome {
            entries: entries.to_vec(),
            cleared: plan.cleared,
            tokens_after: plan.tokens_after,
            cleared_without_artifact: plan.cleared_without_artifact,
        };
    }
    let mut cleared_entries = entries.to_vec();
    for record in &plan.cleared {
        if let Some(index) = entries
            .iter()
            .position(|entry| entry.id() == record.entry_id)
        {
            blank_result(&mut cleared_entries[index], &record.notice);
        }
    }
    AggregateBudgetOutcome {
        entries: cleared_entries,
        cleared: plan.cleared,
        tokens_after: plan.tokens_after,
        cleared_without_artifact: plan.cleared_without_artifact,
    }
}

/// 计算聚合预算需要清除哪些条目。
///
/// 两个不变量：
/// - **清除最新结果必须换来预算达标**：错误/图片等不可清除的结果本身也计入预算，
///   当它们单独就超过 `max_tokens` 时，继续清到模型刚拿到的输出只会让模型看不到
///   本轮工具结果，预算却仍然超标；这种情况下保留最新结果（它前面可清除的结果
///   照常清除）。
/// - 计划阶段不复制历史：生产路径每次 provider 请求前都会调用，`entries.to_vec()`
///   会把整段上下文深拷贝一遍。
///
/// 分支中的 `context_edit` 会自动生效。分支之外的替换可通过
/// [`plan_aggregate_tool_result_budget_with_replacements`] 补充。
pub fn plan_aggregate_tool_result_budget(
    entries: &[SessionEntry],
    max_tokens: u64,
    store: Option<&ArtifactStore>,
    config: &PruneConfig,
) -> AggregateClearPlan {
    plan_aggregate_tool_result_budget_with_replacements(
        entries,
        &HashMap::new(),
        max_tokens,
        store,
        config,
    )
}

/// [`plan_aggregate_tool_result_budget`] 的投影感知版本，触发与停止共用 `max_tokens`。
pub fn plan_aggregate_tool_result_budget_with_replacements(
    entries: &[SessionEntry],
    replacements: &HashMap<String, JsonValue>,
    max_tokens: u64,
    store: Option<&ArtifactStore>,
    config: &PruneConfig,
) -> AggregateClearPlan {
    plan_aggregate_tool_result_budget_hysteresis(
        entries,
        replacements,
        max_tokens,
        max_tokens,
        store,
        config,
    )
}

/// 聚合 tool-result token 严格超过高水位时，从最旧的可清除结果开始批量清除。
///
/// `replacements` 是分支上 `context_edit` 生效后的替换内容（`target_id -> content`，
/// 后出现的覆盖先出现的）。替换过的条目按替换内容计 token，且不会再次清除。
/// 总量不超过高水位时返回空计划，不落盘 artifact，调用方也无需追加 `context_edit`。
/// 触发后以 `min(low_water_tokens, high_water_tokens)` 为目标。活跃缓存前缀、
/// 受保护内容和占位符仍计入预算，清除后可能高于目标。
pub fn plan_aggregate_tool_result_budget_hysteresis(
    entries: &[SessionEntry],
    replacements: &HashMap<String, JsonValue>,
    high_water_tokens: u64,
    low_water_tokens: u64,
    store: Option<&ArtifactStore>,
    config: &PruneConfig,
) -> AggregateClearPlan {
    let history = ActiveHistory::new(entries, config);
    let effective_low = low_water_tokens.min(high_water_tokens);
    let has_hysteresis = effective_low < high_water_tokens;
    let results = budget_results(entries, &history, replacements, has_hysteresis);
    if results.tokens <= high_water_tokens || results.candidates.is_empty() {
        return AggregateClearPlan {
            cleared: Vec::new(),
            tokens_after: results.tokens,
            cleared_without_artifact: 0,
        };
    }

    let calls = collect_tool_calls(entries);
    let artifacts = ArtifactReads::new(entries, store.map(ArtifactStore::root));
    let plain_notice_tokens = plain_text_tokens(CLEARED_NOTICE);
    let mut cleared = Vec::new();
    let mut cleared_without_artifact = 0usize;
    let mut tokens_after = results.tokens;
    for (index, result, tokens) in results.candidates {
        if tokens_after <= effective_low {
            break;
        }
        // 占位符至少和无路径版本一样长。滞回清理跳过肯定无法回收 token 的结果。
        if (has_hysteresis && tokens <= plain_notice_tokens)
            || result.is_error
            || is_protected_result_with_artifacts(
                result,
                calls.get(&result.tool_call_id),
                &config.protected_tools,
                &artifacts,
            )
        {
            continue;
        }
        // 最新结果只在“清除后预算能达标”时才清除；不可清除的结果本身已超预算时，
        // 牺牲本轮输出也换不来达标，保留它。单阈值保留原有的保守上界。
        if results.newest == Some(index) {
            let notice_tokens = if has_hysteresis && store.is_none() {
                plain_notice_tokens
            } else {
                notice_cost_upper_bound()
            };
            let remaining = tokens_after
                .saturating_sub(tokens)
                .saturating_add(notice_tokens);
            if remaining > effective_low {
                continue;
            }
        }
        let original = tool_result_text(result);
        if is_cleared_result(&original)
            || artifact_path_from_notice(&original).is_some()
            || original.trim().is_empty()
        {
            continue;
        }
        let source = format!("{}:{}", result.tool_name, result.tool_call_id);
        let archived = archive_text(result);
        let notice = if let Some(archive) = &config.archive {
            let Some(notice) = archive.notice(&source, &archived) else {
                continue;
            };
            notice
        } else if let Some(store) = store {
            let Ok(handle) = store.save(&result.tool_name, &archived) else {
                continue;
            };
            kiana_core::artifact_store::archive_notice(&handle.uri(), &source)
        } else {
            cleared_without_artifact += 1;
            CLEARED_NOTICE.to_string()
        };
        tokens_after = tokens_after
            .saturating_sub(tokens)
            .saturating_add(plain_text_tokens(&notice));
        cleared.push(PruneRecord {
            entry_id: entries[index].id().to_string(),
            tool_name: result.tool_name.clone(),
            notice,
        });
    }

    AggregateClearPlan {
        cleared,
        tokens_after,
        cleared_without_artifact,
    }
}

#[derive(Default)]
struct BudgetResults<'a> {
    tokens: u64,
    newest: Option<usize>,
    candidates: Vec<(usize, &'a ToolResultMessage, u64)>,
}

fn budget_results<'a>(
    entries: &'a [SessionEntry],
    history: &ActiveHistory<'_>,
    replacements: &HashMap<String, JsonValue>,
    estimate_blocks: bool,
) -> BudgetResults<'a> {
    let mut results = BudgetResults::default();
    for (index, entry) in entries.iter().enumerate().skip(history.boundary) {
        let Some(result) = tool_result_message(entry) else {
            continue;
        };
        let replacement = history
            .replacements
            .get(entry.id())
            .copied()
            .or_else(|| replacements.get(entry.id()));
        if let Some(replacement) = replacement {
            results.tokens = results
                .tokens
                .saturating_add(replacement_tokens(replacement, estimate_blocks));
            if !replacement.is_null() {
                results.newest = Some(index);
            }
            continue;
        }
        let tokens = estimate_tool_result_tokens(result);
        results.tokens = results.tokens.saturating_add(tokens);
        results.newest = Some(index);
        if index >= history.cache_prefix_end {
            results.candidates.push((index, result, tokens));
        }
    }
    results
}

/// 清除占位符 token 的保守上界（artifact 路径按 512 字符计）。
///
/// 只用于“清掉最新结果能否让预算达标”的前置判断：上界成立时实际占位符一定更短。
fn notice_cost_upper_bound() -> u64 {
    let path = "a".repeat(512);
    plain_text_tokens(&cleared_with_artifact_notice(&path))
}
