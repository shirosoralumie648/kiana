//! 压缩准备、文件操作收集与 Work 作用域。

use crate::session_manager::{
    LeafId, ProjectedSessionEntry, SessionEntry, SessionProjection, build_session_projection,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::JsonValue;

use crate::compaction::utils::{
    FileOperations, FileValue, create_file_ops, extract_file_ops_from_message,
};

use super::context_usage::estimate_messages_without_usage;
use super::cut_point::{find_projected_cut_point, slice_range};
use super::estimate::js_truthy;
use super::projection::recovered_path_entries;
use super::{CompactionPreparation, CompactionSettings, estimate_projected_context_tokens};

/// 条目 `fromHook` 的 JS 真值判断。
///
/// TS 直接读取条目对象的 `fromHook`：任意真值（`1`、`"yes"`、非空数组/对象……）都算
/// “扩展生成”，其 details 不再参与文件跟踪。typed 字段把非布尔值归一成 `None`
/// （kiana-session-core 的宽松反序列化），因此从文件解析的条目优先读 `raw_entry`；通过
/// append API 新建的条目没有原始对象，回退到 typed 布尔值。
///
/// TS: `compaction.ts#extractFileOperations` / `branch-summarization.ts#prepareBranchEntries`
pub(crate) fn entry_from_hook_truthy(entry: &SessionEntry) -> bool {
    let raw = match entry {
        SessionEntry::Compaction(compaction) => compaction.raw_entry.as_ref(),
        SessionEntry::BranchSummary(branch) => branch.raw_entry.as_ref(),
        SessionEntry::Unknown(object) => return object.get("fromHook").is_some_and(js_truthy),
        _ => None,
    };
    match raw.and_then(|raw| raw.get("fromHook")) {
        Some(value) => js_truthy(value),
        None => match entry {
            SessionEntry::Compaction(compaction) => compaction.from_hook == Some(true),
            SessionEntry::BranchSummary(branch) => branch.from_hook == Some(true),
            _ => false,
        },
    }
}

/// 从消息与前一次压缩条目中提取文件操作。
///
/// 两个来源：`prev_compaction_index` 指向的压缩条目 `details`（仅当它不由 `fromHook`
/// 生成时），以及 `messages` 里 toolCall 推导出的读写操作。`entries` 是投影后的来源条目
/// 列表，`prev_compaction_index` 与投影条目下标一一对应。
///
/// TS: `compaction.ts#extractFileOperations`
fn extract_file_operations(
    messages: &[AgentMessage],
    entries: &[SessionEntry],
    prev_compaction_index: Option<usize>,
) -> FileOperations {
    let mut file_ops = create_file_ops();

    // 上一次压缩的 details（仅 kiana 生成的条目；fromHook 的条目跳过）。
    if let Some(entry) = prev_compaction_index.and_then(|index| entries.get(index)) {
        let details = match entry {
            SessionEntry::Compaction(compaction) => compaction.details.as_ref(),
            SessionEntry::Unknown(object) => {
                object.get("details").filter(|details| js_truthy(details))
            }
            _ => None,
        };
        if !entry_from_hook_truthy(entry)
            && let Some(details) = details
        {
            if let Some(read_files) = details.get("readFiles").and_then(JsonValue::as_array) {
                for path in read_files {
                    // TS 的 Set 接受任意元素（不做 `typeof === "string"` 检查）：原始值入集合，
                    // 只在渲染时按 JS 规则转换（见 [`FileValue`]）。
                    file_ops.read.insert(FileValue::from(path.clone()));
                }
            }
            if let Some(modified_files) = details.get("modifiedFiles").and_then(JsonValue::as_array)
            {
                for path in modified_files {
                    file_ops.edited.insert(FileValue::from(path.clone()));
                }
            }
        }
    }

    // 消息中的 toolCall。
    for message in messages {
        extract_file_ops_from_message(message, &mut file_ops);
    }

    file_ops
}

/// 从一个投影条目中取出压缩用的 AgentMessage。
///
/// `compaction` 来源条目不贡献对话；system 消息属于提示状态而不是对话，因此被过滤。
///
/// TS: `compaction.ts#getMessagesFromProjectedEntryForCompaction`
fn messages_from_projected_entry_for_compaction(
    entry: &ProjectedSessionEntry,
) -> Vec<AgentMessage> {
    if entry.source_entry.kind() == "compaction" {
        return Vec::new();
    }
    entry
        .messages
        .iter()
        .filter(|message| message.role() != "system")
        .cloned()
        .collect()
}

/// 读取压缩条目的摘要文本（typed 或原始对象）。
///
/// TS 直接读原始条目的运行期值：`summary` 为 `null` 或缺失时 `previousSummary` 是
/// `null` / `undefined`，下游的真值判断（选择 prompt）与 `?? "No prior history."`
/// 都把它们当作“没有前次摘要”。typed 字段是 JS `String(value)`（`null` → `"null"`、
/// 缺失 → `""`），因此从文件加载的条目按 `raw_entry` 还原这两种情形。
///
/// TS: `prepareCompaction` 里的 `(projectedEntries[i].sourceEntry as CompactionEntry).summary`
fn compaction_summary_text(entry: &SessionEntry) -> Option<String> {
    match entry {
        SessionEntry::Compaction(compaction) => match &compaction.raw_entry {
            Some(raw) => match raw.get("summary") {
                None | Some(JsonValue::Null) => None,
                Some(_) => Some(compaction.summary.clone()),
            },
            None => Some(compaction.summary.clone()),
        },
        SessionEntry::Unknown(object) => match object.get("summary")? {
            JsonValue::Null => None,
            value => Some(crate::compaction::utils::js_value_to_string(value)),
        },
        _ => None,
    }
}

/// 会话历史是否需要压缩；需要时返回压缩准备数据。
///
/// 输入 `path_entries` 是当前分支路径（`kiana-session` 由树导航得到），`settings` 提供
/// `keep_recent_tokens`。返回 `None` 的情形：路径最后一条已是压缩条目（已压缩到底）；
/// 投影为空或切点处取不到条目；切点条目没有 id；待摘要消息与 turn 前缀消息都为空。
///
/// 流程：
/// 1. 先修复 session-core 降级为 `Unknown` 的 `message` 条目，再构建投影；
/// 2. 在投影中找到最近一次压缩（`build_context_entries` 总是把它放在首位），其 `summary`
///    作为 `previous_summary`，切点扫描区间从它之后开始：压缩条目之前的历史不再参与本次
///    摘要（保留区内未被切走的旧消息仍可能被重新总结，以满足 keep_recent_tokens）；
/// 3. `find_projected_cut_point` 选切点；切分 turn 时，turn 起点到切点之间的消息进入
///    `turn_prefix_messages`，切点之前的历史进入 `messages_to_summarize`；
/// 4. 从上一次压缩的 `details` 与待摘要消息的 toolCall 中收集文件操作。
///
/// 本函数只读输入、不产生副作用；调用方拿到 `Some` 后仍可通过 `before_compact` 扩展
/// 取消或替换压缩。
///
/// TS: `compaction.ts#prepareCompaction`
pub fn prepare_compaction(
    path_entries: &[SessionEntry],
    settings: &CompactionSettings,
) -> Option<CompactionPreparation> {
    if path_entries
        .last()
        .is_some_and(|entry| entry.kind() == "compaction")
    {
        return None;
    }

    // 阶段 1：修复投影前无法类型化的消息条目。
    // kiana-session-core 把结构字段异常的 `message` 条目降级为 Unknown 并在投影时丢弃消息；
    // TS 不校验字段，这些消息仍参与投影/切点/token 估算。投影前先修复路径条目。
    let recovered_entries = recovered_path_entries(path_entries);
    let path_entries: &[SessionEntry] = recovered_entries.as_ref();

    // 阶段 2：投影会应用压缩裁剪（最新压缩条目排首位），后续切点与消息提取都基于它。
    let projection = build_session_projection(path_entries, LeafId::Unspecified, None);
    let projected_entries = &projection.entries;
    let source_entries: Vec<SessionEntry> = projected_entries
        .iter()
        .map(|entry| entry.source_entry.clone())
        .collect();
    // 最新的压缩最先被投影；更老的压缩条目可能仍在保留的原始区间里，但投影贡献为空。
    let prev_compaction_index = projected_entries
        .iter()
        .position(|entry| entry.source_entry.kind() == "compaction" && !entry.messages.is_empty());

    let mut previous_summary = None;
    let mut boundary_start = 0usize;
    if let Some(index) = prev_compaction_index {
        previous_summary = compaction_summary_text(&projected_entries[index].source_entry);
        boundary_start = index + 1;
    }
    let tokens_before = estimate_projected_context_tokens(&projection, path_entries).tokens;
    prepare_from_projected(
        projected_entries,
        &source_entries,
        prev_compaction_index,
        previous_summary,
        boundary_start,
        tokens_before,
        settings,
    )
}

/// Work-scoped 压缩准备：只对 `include_entry_ids` 指定的条目做切点与摘要输入。
///
/// 活动 Work 下不写全局 compaction，因此没有“最近压缩边界”可继承；`previous_summary`
/// 由调用方从该 Work 的最新 checkpoint（或作用域内旧压缩）提供。其余切点/消息/文件
/// 逻辑与 [`prepare_compaction`] 共用 `prepare_from_projected`。
pub fn prepare_compaction_scoped(
    path_entries: &[SessionEntry],
    include_entry_ids: &std::collections::HashSet<String>,
    previous_summary: Option<String>,
    settings: &CompactionSettings,
) -> Option<CompactionPreparation> {
    let path_entries = recovered_path_entries(path_entries);
    let projection = build_session_projection(path_entries.as_ref(), LeafId::Unspecified, None);
    let message_count = projection.messages.len();
    let entries: Vec<_> = projection
        .entries
        .into_iter()
        .filter(|entry| include_entry_ids.contains(entry.source_entry.id()))
        .collect();
    let messages = entries
        .iter()
        .flat_map(|entry| entry.messages.iter().cloned())
        .collect();
    let scoped_projection = SessionProjection {
        entries,
        messages,
        thinking_level: projection.thinking_level,
        model: projection.model,
    };
    let projected_entries = &scoped_projection.entries;
    if projected_entries.is_empty() {
        return None;
    }
    let source_entries: Vec<SessionEntry> = projected_entries
        .iter()
        .map(|entry| entry.source_entry.clone())
        .collect();
    // usage 覆盖生成该消息的请求历史，不能归属于筛选后的 Work 子集。
    let tokens_before = if scoped_projection.messages.len() == message_count {
        estimate_projected_context_tokens(&scoped_projection, path_entries.as_ref()).tokens
    } else {
        estimate_messages_without_usage(&scoped_projection.messages).tokens
    };
    prepare_from_projected(
        projected_entries,
        &source_entries,
        None,
        previous_summary,
        0,
        tokens_before,
        settings,
    )
}

/// 阶段 3–5：在给定的投影条目上选切点、切分消息并收集文件操作。
#[allow(clippy::too_many_arguments)]
fn prepare_from_projected(
    projected_entries: &[ProjectedSessionEntry],
    source_entries: &[SessionEntry],
    prev_compaction_index: Option<usize>,
    previous_summary: Option<String>,
    boundary_start: usize,
    tokens_before: u64,
    settings: &CompactionSettings,
) -> Option<CompactionPreparation> {
    let boundary_end = projected_entries.len();
    // 阶段 3：只在压缩边界之后选切点，压缩条目本身与它之前的历史不参与。
    // Invert the same scale used for trailing message estimates: an
    // under-estimating counter must walk fewer local units for a fixed budget.
    let estimate = projected_entries
        .iter()
        .flat_map(|entry| &entry.messages)
        .map(super::estimate_tokens)
        .fold(0, u64::saturating_add);
    let scaled = super::context_usage::calibrated_tokens(estimate, estimate, tokens_before);
    let keep = if estimate == scaled {
        settings.keep_recent_tokens
    } else {
        ((settings.keep_recent_tokens as f64 * estimate as f64) / scaled as f64).ceil() as u64
    };
    let cut_point = find_projected_cut_point(projected_entries, boundary_start, boundary_end, keep);

    let first_kept_entry = projected_entries.get(cut_point.first_kept_entry_index)?;
    let first_kept_entry_id = first_kept_entry.source_entry.id().to_string();
    if first_kept_entry_id.is_empty() {
        return None;
    }

    let history_end = if cut_point.is_split_turn {
        // 切分 turn 时 `turn_start_index` 一定是 `Some`（构造不变式）。
        cut_point
            .turn_start_index
            .unwrap_or(cut_point.first_kept_entry_index)
    } else {
        cut_point.first_kept_entry_index
    };

    // 阶段 4：按切点把消息分成“将被摘要的历史”和“被切开 turn 的前缀”两部分。
    let messages_to_summarize: Vec<AgentMessage> =
        slice_range(projected_entries, boundary_start, history_end)
            .iter()
            .flat_map(messages_from_projected_entry_for_compaction)
            .collect();
    let turn_prefix_messages: Vec<AgentMessage> = if cut_point.is_split_turn {
        let turn_start = cut_point
            .turn_start_index
            .unwrap_or(cut_point.first_kept_entry_index);
        slice_range(
            projected_entries,
            turn_start,
            cut_point.first_kept_entry_index,
        )
        .iter()
        .flat_map(messages_from_projected_entry_for_compaction)
        .collect()
    } else {
        Vec::new()
    };

    if messages_to_summarize.is_empty() && turn_prefix_messages.is_empty() {
        return None;
    }

    // 阶段 5：文件操作 = 上一次压缩 details + 本次消息中的 toolCall（turn 前缀也计入）。
    let mut file_ops = extract_file_operations(
        &messages_to_summarize,
        source_entries,
        prev_compaction_index,
    );
    if cut_point.is_split_turn {
        for message in &turn_prefix_messages {
            extract_file_ops_from_message(message, &mut file_ops);
        }
    }

    Some(CompactionPreparation {
        first_kept_entry_id,
        messages_to_summarize,
        turn_prefix_messages,
        is_split_turn: cut_point.is_split_turn,
        tokens_before,
        previous_summary,
        file_ops,
        settings: settings.clone(),
    })
}
