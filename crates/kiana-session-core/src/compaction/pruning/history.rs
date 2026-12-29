//! Classifies stale or superseded tool output and plans its removal from projected history.

use std::collections::{HashMap, HashSet};

use crate::session_manager::SessionEntry;
use kiana_ai::types::{JsonValue, ToolCall};

use crate::compaction::estimate_tool_result_tokens;

use super::active_history::{ActiveHistory, replacement_tokens};
use super::archive_blocks::archive_text;
use super::messages::{
    blank_result, collect_tool_calls, plain_text_tokens, tool_result_message, tool_result_text,
};
use super::protection::{
    ArtifactReads, artifact_path_from_notice, is_cleared_result, is_complete_read_result,
    is_protected_result_with_artifacts, read_supersede_key,
};
use super::{
    MIN_PRUNE_TOKENS, PruneConfig, PruneOutcome, PruneRecord, SUPERSEDED_NOTICE, USELESS_NOTICE,
    UselessKind, truncated_notice,
};

/// 判断结果是否可以在保护窗口内直接清除。
///
/// - `grep` 的零结果：内容只有 “No matches found” 或 “No matches found in <目录>” 之类；
/// - `wait` / `sleep` 的成功结果：短文本；
/// - `details.useless == true`：工具自己声明。
pub fn classify_useless(
    tool_name: &str,
    content: &str,
    details: Option<&JsonValue>,
) -> Option<UselessKind> {
    if details
        .and_then(|details| details.get("useless"))
        .and_then(JsonValue::as_bool)
        == Some(true)
    {
        return Some(UselessKind::Flagged);
    }
    let trimmed = content.trim();
    let lower = trimmed.to_ascii_lowercase();
    if matches!(tool_name, "grep" | "grep_search" | "search") {
        let zero = lower.is_empty()
            || lower == "no matches found"
            || lower == "no matches found."
            || lower.starts_with("no matches found in ")
            || lower == "no matches"
            || lower == "no matches."
            || lower == "found 0 matches"
            || lower == "0 matches"
            || lower == "0 results";
        if zero {
            return Some(UselessKind::ZeroResultGrep);
        }
    }
    if matches!(tool_name, "wait" | "sleep" | "task_wait" | "wait_for")
        && !lower.contains("error")
        && !lower.contains("failed")
        && trimmed.chars().count() <= 200
    {
        return Some(UselessKind::Wait);
    }
    None
}

/// 压缩前的 tool-result pruning。
///
/// 返回处理后的 entries（入参不变）。收益不足时 `applied == false` 且 entries
/// 与入参逐项相等。
pub fn prune_tool_outputs(entries: &[SessionEntry], config: &PruneConfig) -> PruneOutcome {
    let history = ActiveHistory::new(entries, config);
    let calls = collect_tool_calls(entries);
    let artifacts = ArtifactReads::new(entries, None);

    let superseded_ids = collect_superseded_ids(entries, &history, &calls, config, &artifacts);

    // 第二遍：从新到旧累计 tool-output token，选候选。
    let mut accumulated: u64 = 0;
    let mut candidates = Vec::new();
    let mut tokens_saved = 0u64;
    for index in (history.boundary.max(history.cache_prefix_end)..entries.len()).rev() {
        let entry = &entries[index];
        let Some(result) = tool_result_message(entry) else {
            continue;
        };
        if let Some(replacement) = history.replacements.get(entry.id()) {
            accumulated = accumulated.saturating_add(replacement_tokens(replacement, true));
            continue;
        }
        let tokens = estimate_tool_result_tokens(result);
        let text = tool_result_text(result);
        let call = calls.get(&result.tool_call_id);
        let protected =
            is_protected_result_with_artifacts(result, call, &config.protected_tools, &artifacts)
                || artifact_path_from_notice(&text).is_some();
        let already_cleared = is_cleared_result(&text);

        let superseded = superseded_ids.contains(entry.id());
        let useless = config.prune_useless
            && !result.is_error
            && classify_useless(&result.tool_name, &text, result.details.as_ref()).is_some();

        if already_cleared {
            accumulated = accumulated.saturating_add(tokens);
            continue;
        }

        // `MIN_PRUNE_TOKENS` 必须对所有清除分支生效：superseded / useless 的小结果换成
        // 占位符后反而更大（模块文档第 4 条不变量）。保护匹配器命中的结果任何分支都不动。
        let notice = if !protected && superseded && tokens >= MIN_PRUNE_TOKENS {
            Some(SUPERSEDED_NOTICE.to_string())
        } else if !protected && useless && tokens >= MIN_PRUNE_TOKENS {
            Some(USELESS_NOTICE.to_string())
        } else if !protected
            && !result.is_error
            && accumulated >= config.protect_tokens
            && tokens >= MIN_PRUNE_TOKENS
        {
            Some(truncated_notice(tokens))
        } else {
            None
        };

        if let Some(notice) = notice {
            let notice = match &config.archive {
                Some(archive) => {
                    let source = format!("{}:{}", result.tool_name, result.tool_call_id);
                    let Some(reference) = archive.notice(&source, &archive_text(result)) else {
                        continue;
                    };
                    if plain_text_tokens(&reference) >= tokens {
                        continue;
                    }
                    reference
                }
                None => notice,
            };
            tokens_saved =
                tokens_saved.saturating_add(tokens.saturating_sub(plain_text_tokens(&notice)));
            candidates.push((index, notice));
        }
        accumulated = accumulated.saturating_add(tokens);
    }

    if candidates.is_empty() || tokens_saved < config.minimum_savings {
        return PruneOutcome::untouched(entries);
    }

    let mut pruned_entries = entries.to_vec();
    let mut records = Vec::new();
    for (index, notice) in candidates {
        let entry = &mut pruned_entries[index];
        let tool_name = tool_result_message(entry)
            .map(|result| result.tool_name.clone())
            .unwrap_or_default();
        if blank_result(entry, &notice) {
            records.push(PruneRecord {
                entry_id: entry.id().to_owned(),
                tool_name,
                notice,
            });
        }
    }

    PruneOutcome {
        entries: pruned_entries,
        pruned: records,
        tokens_saved,
        applied: true,
    }
}

fn collect_superseded_ids(
    entries: &[SessionEntry],
    history: &ActiveHistory<'_>,
    calls: &HashMap<String, ToolCall>,
    config: &PruneConfig,
    artifacts: &ArtifactReads<'_>,
) -> HashSet<String> {
    // 第一遍：标记 superseded（从新到旧）。
    let mut superseded_ids: HashSet<String> = HashSet::new();
    if config.prune_superseded {
        #[derive(Default)]
        struct NewerRead {
            success: bool,
            complete: bool,
        }
        let mut newer_by_key: HashMap<String, NewerRead> = HashMap::new();
        for index in (history.boundary.max(history.cache_prefix_end)..entries.len()).rev() {
            let entry = &entries[index];
            if history.replacements.contains_key(entry.id()) {
                continue;
            }
            let Some(result) = tool_result_message(entry) else {
                continue;
            };
            let Some(call) = calls.get(&result.tool_call_id) else {
                continue;
            };
            if is_protected_result_with_artifacts(
                result,
                Some(call),
                &config.protected_tools,
                artifacts,
            ) || is_cleared_result(&tool_result_text(result))
            {
                continue;
            }
            let arguments = serde_json::to_value(&call.arguments).unwrap_or(JsonValue::Null);
            let Some(key) = read_supersede_key(&call.name, &arguments) else {
                continue;
            };
            let separator = key.find('\u{0}');
            let same_key = newer_by_key.get(&key);
            let parent = separator.and_then(|index| newer_by_key.get(&key[..index]));
            let superseded = if result.is_error {
                same_key.is_some() || parent.is_some_and(|newer| newer.success)
            } else {
                same_key.is_some_and(|newer| newer.success)
                    || parent.is_some_and(|newer| newer.complete)
            };
            let newer = newer_by_key.entry(key).or_default();
            if !result.is_error && !newer.success {
                newer.success = true;
                newer.complete = is_complete_read_result(result);
            }
            if superseded {
                superseded_ids.insert(entry.id().to_string());
            }
        }
    }
    superseded_ids
}
