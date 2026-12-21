//! 压缩流水线：独立减压、带配对校验的摘要与确定性回退。
//!
//! # all-or-nothing 契约
//!
//! [`HistorySnapshot`] 在流水线开始时对条目做一次字节级快照；流水线只返回**新的**
//! `Vec<SessionEntry>`，从不就地修改入参。因此：
//!
//! - 摘要生成失败且 fallback 也不可用时，返回 [`PipelineOutcome::Failed`]，其中
//!   `entries` 是**原始条目**（不是 prune 后的版本），`history_unchanged == true`；
//! - `Compacted` / `Fallback` 可提交新的压缩记录。
//!   `NothingToCompact` 的 `pruned.applied` 为真时，减压本身已足够。
//!
//! # split-turn
//!
//! 进入摘要前调用 [`check_split_turn_pairing`]：`messages_to_summarize` 与
//! `turn_prefix_messages` 都必须保持 tool pair 完整；任何一侧出现无配对
//! `tool_result` 时返回 [`PipelineError::PairingBroken`]，不调用模型、不改历史。
//!
//! # fallback
//!
//! LLM 失败时若提供 [`FallbackConfig`]，使用 [`crate::compaction::fallback::build_fallback_result`]
//! 生成确定性摘要；它保证严格更小且在 recovery target 内。fallback 也失败时返回
//! `Failed` 并保留原始历史。

use crate::session_manager::SessionEntry;
use crate::usage_totals::combine_usage;
use kiana_agent_core::types::{AgentMessage, StreamFn, ThinkingLevel};
use kiana_ai::types::{JsonValue, Model, ProviderEnv, ProviderHeaders};
use kiana_ai::utils::abort::AbortScope;
use kiana_ai::utils::retry::{RetryCallbacks, RetryPolicy};
use kiana_core::locale::OutputLanguage;
use thiserror::Error;

use crate::compaction::fallback::{FallbackConfig, build_fallback_result_with_language};
use crate::compaction::pruning::{
    PairingViolation, PruneConfig, PruneOutcome, messages_pairing_violations, prune_tool_outputs,
    tool_pairing_violations,
};
use crate::compaction::structured_summary::language::summary_language_instruction;
use crate::compaction::structured_summary::{
    replace_summary_file_section, structured_summary_prompt,
};
use crate::compaction::utils::{
    compute_file_lists, escape_boundary_tags, strip_file_operation_suffix, summary_file_items,
};
use crate::compaction::{
    CompactionDetails, CompactionError, CompactionPreparation, CompactionResult,
    CompactionSettings, SummaryRequest, SummaryWithUsage, create_summarization_options,
    fold_summary, prepare_compaction, should_compact,
};

/// 流水线错误（在摘要错误之外）。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PipelineError {
    /// 条目历史无法序列化（理论上不可达）。
    #[error(
        "Your conversation history is unchanged. Kiana could not prepare the saved conversation for compaction. Run /export to save a copy, then /new to continue in a new conversation."
    )]
    Serialize(String),
    /// split-turn 两侧的 tool pair 不完整。
    #[error(
        "Your conversation history is unchanged. Compaction could separate actions from their results. Run /tree to return to an earlier point, or /export to save a copy and /new to start again."
    )]
    PairingBroken(String),
}

/// 字节级历史快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySnapshot {
    bytes: Vec<u8>,
}

impl HistorySnapshot {
    /// 对条目序列化（每条一行 JSON）并计算 hash。
    pub fn capture(entries: &[SessionEntry]) -> Result<Self, PipelineError> {
        let mut bytes = Vec::new();
        for entry in entries {
            let line = serde_json::to_value(entry)
                .map_err(|error| PipelineError::Serialize(error.to_string()))?;
            bytes.extend_from_slice(kiana_json::stringify(&line).as_bytes());
            bytes.push(b'\n');
        }
        Ok(Self { bytes })
    }

    /// 快照字节。
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// 与当前条目是否逐字节一致。
    pub fn matches(&self, entries: &[SessionEntry]) -> bool {
        match Self::capture(entries) {
            Ok(current) => current.bytes == self.bytes,
            Err(_) => false,
        }
    }

    /// no-op 缓存使用的历史 hash。
    pub fn hash(&self) -> u64 {
        crate::compaction::gate::history_hash(&self.bytes)
    }
}

/// 单次压缩的模型调用参数（与 [`crate::compaction::compact`] 的位置参数一一对应，但可整体传递）。
#[derive(Clone, Default)]
pub struct CompactModelOptions {
    /// 摘要模型。
    pub model: Model,
    /// API key。
    pub api_key: Option<String>,
    /// 请求头。
    pub headers: Option<ProviderHeaders>,
    /// 额外关注点。
    pub custom_instructions: Option<String>,
    /// Optional output language setting for summary prose.
    pub output_language: Option<String>,
    /// 取消信号。
    pub signal: Option<AbortScope>,
    /// thinking level。
    pub thinking_level: Option<ThinkingLevel>,
    /// 自定义 stream 函数（测试/离线）。
    pub stream_fn: Option<StreamFn>,
    /// provider 环境变量。
    pub env: Option<ProviderEnv>,
    /// 重试策略。
    pub retry: Option<RetryPolicy>,
    /// 重试回调。
    pub callbacks: Option<RetryCallbacks>,
    /// routing session id。
    pub session_id: Option<String>,
}

/// 流水线选项。
#[derive(Clone, Default)]
pub struct PipelineOptions {
    /// pruning 配置。
    pub prune: PruneConfig,
    /// 普通 LLM 失败的可选回退；输入溢出另有默认回退。
    pub fallback: Option<FallbackConfig>,
    /// 模型调用参数。
    pub model: CompactModelOptions,
}

/// 流水线结果。
#[derive(Debug, Clone, PartialEq)]
pub enum PipelineOutcome {
    /// 没有可压缩内容，或只需进行工具输出减压。
    NothingToCompact {
        /// 可提交的减压结果；没有减压时为原始条目。
        entries: Vec<SessionEntry>,
        /// prune 结果（`applied` 可能为 false）。
        pruned: PruneOutcome,
    },
    /// LLM 摘要成功。
    Compacted {
        /// 应提交的条目（prune 后的版本；未应用 prune 时等于原始条目）。
        entries: Vec<SessionEntry>,
        /// 压缩结果。
        result: CompactionResult,
        /// prune 结果。
        pruned: PruneOutcome,
        /// 原始历史是否逐字节未变（恒为 true；用于自检）。
        history_unchanged: bool,
    },
    /// LLM 失败，但确定性 fallback 成功。
    Fallback {
        /// 应提交的条目。
        entries: Vec<SessionEntry>,
        /// fallback 压缩结果。
        result: CompactionResult,
        /// LLM 的原始错误。
        llm_error: CompactionError,
        /// prune 结果。
        pruned: PruneOutcome,
        /// 原始历史是否逐字节未变。
        history_unchanged: bool,
    },
    /// 全部失败：历史保持不变。
    Failed {
        /// 原始条目（未 prune）。
        entries: Vec<SessionEntry>,
        /// LLM 错误。
        error: CompactionError,
        /// 原始历史是否逐字节未变。
        history_unchanged: bool,
    },
}

impl PipelineOutcome {
    /// 是否产生了可提交的压缩结果。
    pub fn result(&self) -> Option<&CompactionResult> {
        match self {
            PipelineOutcome::Compacted { result, .. }
            | PipelineOutcome::Fallback { result, .. } => Some(result),
            _ => None,
        }
    }

    /// 应提交的条目（失败时为原始条目）。
    pub fn entries(&self) -> &[SessionEntry] {
        match self {
            PipelineOutcome::NothingToCompact { entries, .. }
            | PipelineOutcome::Compacted { entries, .. }
            | PipelineOutcome::Fallback { entries, .. }
            | PipelineOutcome::Failed { entries, .. } => entries,
        }
    }

    /// 原始历史是否逐字节未变。
    pub fn history_unchanged(&self) -> bool {
        match self {
            PipelineOutcome::Compacted {
                history_unchanged, ..
            }
            | PipelineOutcome::Fallback {
                history_unchanged, ..
            }
            | PipelineOutcome::Failed {
                history_unchanged, ..
            } => *history_unchanged,
            PipelineOutcome::NothingToCompact { .. } => true,
        }
    }
}

/// 用第 6 周结构化模板生成一份摘要（并合并 prior summary）。
async fn generate_structured_summary(
    messages: &[AgentMessage],
    previous_summary: Option<&str>,
    options: &CompactModelOptions,
    prefix: Option<kiana_ai::types::TranscriptContext>,
) -> Result<SummaryWithUsage, CompactionError> {
    let instructions = options
        .custom_instructions
        .as_deref()
        .filter(|text| !text.is_empty())
        .map(escape_boundary_tags);
    let language_instruction = options
        .output_language
        .as_deref()
        .filter(|language| OutputLanguage::from(*language) != OutputLanguage::Auto)
        .map(summary_language_instruction);
    let completion_options = create_summarization_options(
        &options.model,
        options.api_key.clone(),
        options.headers.clone(),
        options.env.clone(),
        options.signal.clone(),
        options.thinking_level,
        options.session_id.clone(),
    );
    fold_summary(
        messages,
        previous_summary,
        SummaryRequest {
            prefix,
            model: &options.model,
            completion_options,
            stream_fn: options.stream_fn.clone(),
            retry: options.retry.clone(),
            callbacks: options.callbacks.clone(),
            label: "Summarization",
            structured: true,
            output_language: options.output_language.as_deref(),
        },
        |conversation, previous| {
            let mut prompt = format!("<conversation>\n{conversation}\n</conversation>\n\n");
            prompt.push_str(&structured_summary_prompt(previous));
            if let Some(instructions) = &instructions {
                prompt.push_str(&format!("\n\nAdditional focus: {instructions}"));
            }
            if let Some(language_instruction) = &language_instruction {
                prompt.push_str("\n\n");
                prompt.push_str(language_instruction);
            }
            prompt
        },
    )
    .await
}

/// 第 6 周的主压缩函数：模板固定为 objective/details/completed-active-blocked/next/files。
///
/// 结构化摘要使用独立 prompt 和旧摘要合并规则，并在末尾展示一份文件清单。
/// Split-turn 拼接格式与 `details` 会话字段沿用原有格式。
///
/// 该函数只调用模型并返回结果，不读/写会话；调用方仍负责扩展的
/// `session_before_compact` 与提交事务。
pub async fn compact_with_structured_template(
    preparation: &CompactionPreparation,
    options: &CompactModelOptions,
) -> Result<CompactionResult, CompactionError> {
    compact_with_prefix(preparation, options, None).await
}

/// Summarize an authorized conversation prefix in its original wire shape.
/// If the prefix does not fit one request, fall back to budgeted windows.
pub async fn compact_with_prefix(
    preparation: &CompactionPreparation,
    options: &CompactModelOptions,
    prefix: Option<kiana_ai::types::TranscriptContext>,
) -> Result<CompactionResult, CompactionError> {
    check_split_turn_pairing(preparation).map_err(CompactionError::UnsafeHistory)?;
    match run_prepared_pipeline(preparation, options, None, prefix).await {
        PreparedOutcome::Compacted(result) | PreparedOutcome::Fallback(result, _) => Ok(result),
        PreparedOutcome::Failed(error) => Err(error),
    }
}

async fn compact_structured_once(
    preparation: &CompactionPreparation,
    options: &CompactModelOptions,
    prefix: Option<kiana_ai::types::TranscriptContext>,
) -> Result<CompactionResult, CompactionError> {
    let CompactionPreparation {
        first_kept_entry_id,
        messages_to_summarize,
        turn_prefix_messages,
        is_split_turn,
        tokens_before,
        previous_summary,
        file_ops,
        ..
    } = preparation;

    let summary: String;
    let summary_usage: kiana_ai::types::Usage;
    if *is_split_turn && !turn_prefix_messages.is_empty() {
        let previous = previous_summary.as_deref().unwrap_or("No prior history.");
        let mut history_text =
            escape_boundary_tags(strip_file_operation_suffix(previous)).into_owned();
        let mut history_usage = None;
        if !messages_to_summarize.is_empty() {
            let result = generate_structured_summary(
                messages_to_summarize,
                previous_summary.as_deref(),
                options,
                None,
            )
            .await?;
            history_text = result.text;
            history_usage = Some(result.usage);
        }
        let prefix = generate_structured_summary(turn_prefix_messages, None, options, None).await?;
        summary = format!(
            "{history_text}\n\n---\n\n**Turn Context (split turn):**\n\n{}",
            prefix.text
        );
        summary_usage = match history_usage {
            Some(history) => combine_usage(&history, &prefix.usage),
            None => prefix.usage,
        };
    } else {
        let result = generate_structured_summary(
            messages_to_summarize,
            previous_summary.as_deref(),
            options,
            prefix,
        )
        .await?;
        summary = result.text;
        summary_usage = result.usage;
    }

    let lists = compute_file_lists(file_ops);
    let summary = replace_summary_file_section(&summary, &summary_file_items(&lists));
    if first_kept_entry_id.is_empty() {
        return Err(CompactionError::FirstKeptEntryMissing);
    }
    let details = serde_json::to_value(CompactionDetails {
        read_files: lists.read_files,
        modified_files: lists.modified_files,
    })
    .unwrap_or(JsonValue::Null);
    Ok(CompactionResult {
        summary,
        first_kept_entry_id: first_kept_entry_id.clone(),
        tokens_before: *tokens_before,
        estimated_tokens_after: None,
        usage: Some(summary_usage),
        details: Some(details),
    })
}

/// 校验 split-turn 的前缀/历史两侧 tool pair 完整。
pub fn check_split_turn_pairing(preparation: &CompactionPreparation) -> Result<(), PipelineError> {
    let history_violations: Vec<String> =
        messages_pairing_violations(&preparation.messages_to_summarize);
    let prefix_violations: Vec<String> =
        messages_pairing_violations(&preparation.turn_prefix_messages);
    if history_violations.is_empty() && prefix_violations.is_empty() {
        return Ok(());
    }
    let mut details = Vec::new();
    details.extend(
        history_violations
            .into_iter()
            .map(|message| format!("history: {message}")),
    );
    details.extend(
        prefix_violations
            .into_iter()
            .map(|message| format!("turn prefix: {message}")),
    );
    Err(PipelineError::PairingBroken(details.join("; ")))
}

/// `SessionEntry` 层面的配对校验（供调用方在 prune 后自检）。
pub fn check_entry_pairing(entries: &[SessionEntry]) -> Result<(), Vec<PairingViolation>> {
    let violations = tool_pairing_violations(entries);
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

enum PreparedOutcome {
    Compacted(CompactionResult),
    Fallback(CompactionResult, CompactionError),
    Failed(CompactionError),
}

async fn run_prepared_pipeline(
    preparation: &CompactionPreparation,
    options: &CompactModelOptions,
    fallback: Option<&FallbackConfig>,
    prefix: Option<kiana_ai::types::TranscriptContext>,
) -> PreparedOutcome {
    let error = match compact_structured_once(preparation, options, prefix).await {
        Ok(result) => return PreparedOutcome::Compacted(result),
        Err(error) => error,
    };
    if options.signal.as_ref().is_some_and(AbortScope::is_aborted) {
        return PreparedOutcome::Failed(error);
    }
    let mut default_fallback = FallbackConfig::default();
    if let Some(window) = options.model.context_window.filter(|&window| window > 0) {
        default_fallback.recovery_target_tokens =
            default_fallback.recovery_target_tokens.min(window / 4);
    }
    let fallback = fallback.or_else(|| {
        matches!(
            error,
            CompactionError::ContextOverflow { .. }
                | CompactionError::SummaryLanguageChanged { .. }
        )
        .then_some(&default_fallback)
    });
    if let Some(fallback) = fallback.and_then(|config| {
        build_fallback_result_with_language(preparation, config, options.output_language.as_deref())
    }) {
        return PreparedOutcome::Fallback(fallback.result, error);
    }
    PreparedOutcome::Failed(error)
}

/// Run preparation, independent pruning and the shared validated summary pipeline.
pub async fn run_compaction_pipeline(
    entries: &[SessionEntry],
    settings: &CompactionSettings,
    options: &PipelineOptions,
) -> Result<PipelineOutcome, PipelineError> {
    let snapshot = HistorySnapshot::capture(entries)?;
    let Some(preparation) = prepare_compaction(entries, settings) else {
        return Ok(PipelineOutcome::NothingToCompact {
            entries: entries.to_vec(),
            pruned: unpruned(entries),
        });
    };

    if let Some(window) = options
        .model
        .model
        .context_window
        .filter(|&window| window > 0)
        && should_compact(preparation.tokens_before, window, settings)
    {
        let pruned = prune_tool_outputs(entries, &options.prune);
        if pruned.applied
            && !should_compact(
                preparation
                    .tokens_before
                    .saturating_sub(pruned.tokens_saved),
                window,
                settings,
            )
        {
            return Ok(PipelineOutcome::NothingToCompact {
                entries: pruned.entries.clone(),
                pruned,
            });
        }
    }

    check_split_turn_pairing(&preparation)?;
    let pruned = prune_retained_entries(entries, &options.prune, &preparation);
    let summary = run_prepared_pipeline(
        &preparation,
        &options.model,
        options.fallback.as_ref(),
        None,
    )
    .await;
    let history_unchanged = snapshot.matches(entries);
    Ok(match summary {
        PreparedOutcome::Compacted(result) => PipelineOutcome::Compacted {
            entries: pruned.entries.clone(),
            result,
            pruned,
            history_unchanged,
        },
        PreparedOutcome::Fallback(result, llm_error) => PipelineOutcome::Fallback {
            entries: pruned.entries.clone(),
            result,
            llm_error,
            pruned,
            history_unchanged,
        },
        PreparedOutcome::Failed(error) => PipelineOutcome::Failed {
            entries: entries.to_vec(),
            error,
            history_unchanged,
        },
    })
}

fn unpruned(entries: &[SessionEntry]) -> PruneOutcome {
    PruneOutcome {
        entries: entries.to_vec(),
        pruned: Vec::new(),
        tokens_saved: 0,
        applied: false,
    }
}

fn prune_retained_entries(
    entries: &[SessionEntry],
    config: &PruneConfig,
    preparation: &CompactionPreparation,
) -> PruneOutcome {
    let bound = |id: &str| entries.iter().rposition(|entry| entry.id() == id);
    let cut = bound(&preparation.first_kept_entry_id);
    let explicitly_kept = config.keep_boundary_id.as_deref().and_then(bound);
    if explicitly_kept > cut {
        prune_tool_outputs(entries, config)
    } else {
        prune_tool_outputs(
            entries,
            &config
                .clone()
                .with_boundary(Some(preparation.first_kept_entry_id.clone())),
        )
    }
}

/// Prepare the summary from original evidence, and plan edits only in the retained tail.
pub fn prepare_with_pruning(
    entries: &[SessionEntry],
    settings: &CompactionSettings,
    config: &PruneConfig,
) -> (PruneOutcome, Option<CompactionPreparation>) {
    let preparation = prepare_compaction(entries, settings);
    let pruned = match preparation.as_ref() {
        Some(preparation) => prune_retained_entries(entries, config, preparation),
        None => unpruned(entries),
    };
    (pruned, preparation)
}

/// 便捷函数：从消息列表提取 typed user / assistant 文本（恢复与 fallback 共用）。
pub fn recent_assistant_texts(messages: &[AgentMessage], limit: usize) -> Vec<String> {
    let mut texts = Vec::new();
    for message in messages.iter().rev() {
        if let AgentMessage::Standard(kiana_ai::types::Message::Assistant(assistant)) = message {
            let mut text = String::new();
            for block in &assistant.content {
                if let kiana_ai::types::AssistantContentBlock::Text(content) = block {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&content.text);
                }
            }
            if !text.trim().is_empty() {
                texts.push(text);
            }
            if texts.len() >= limit {
                break;
            }
        }
    }
    texts.reverse();
    texts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_snapshot_detects_byte_changes() {
        let entries = Vec::new();
        let snapshot = HistorySnapshot::capture(&entries).unwrap();
        assert!(snapshot.matches(&entries));
        assert_eq!(
            snapshot.hash(),
            crate::compaction::gate::history_hash(snapshot.bytes())
        );
    }

    #[test]
    fn pairing_violations_detect_orphan_results() {
        use crate::session_manager::{SessionEntry, SessionMessageEntry, SessionMessageType};
        use kiana_ai::types::{
            Message, TextContent, TextKind, ToolResultMessage, UserContentBlock,
        };
        let entry = SessionEntry::Message(SessionMessageEntry {
            kind: SessionMessageType::Marker,
            id: "1".to_string(),
            parent_id: None,
            timestamp: String::new(),
            message: AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
                role: Default::default(),
                tool_call_id: "missing".to_string(),
                tool_name: "read".to_string(),
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "x".to_string(),
                    text_signature: None,
                })],
                details: None,
                usage: None,
                nested_calls: None,
                is_error: false,
                timestamp: 0,
                duration_ms: None,
            })),
            raw_message: None,
        });
        let violations = tool_pairing_violations(&[entry]);
        assert_eq!(violations.len(), 1);
    }
}
