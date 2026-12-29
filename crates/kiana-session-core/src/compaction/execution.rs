//! 压缩摘要执行与切分 turn 的前缀摘要。

use crate::usage_totals::combine_usage;
use kiana_agent_core::types::{AgentMessage, StreamFn, ThinkingLevel};
use kiana_ai::types::{JsonValue, Model, ProviderEnv, ProviderHeaders, Usage};
use kiana_ai::utils::abort::AbortScope;
use kiana_ai::utils::retry::{RetryCallbacks, RetryPolicy};

use crate::compaction::pipeline::check_split_turn_pairing;
use crate::compaction::utils::{compute_file_lists, escape_boundary_tags, format_file_operations};

use super::summary::TURN_PREFIX_SUMMARIZATION_PROMPT;
use super::{
    CompactionDetails, CompactionError, CompactionPreparation, CompactionResult,
    GenerateSummaryOptions, SummaryRequest, SummaryWithUsage, create_summarization_options,
    fold_summary, generate_summary_with_usage,
};

/// turn prefix 摘要的内部参数。
///
/// 字段与 [`GenerateSummaryOptions`] 基本对应，但没有 `previous_summary`（turn 前缀摘要
/// 不与旧摘要合并）；`model` / `api_key` 用借用，`compact` 的切分分支不需要再克隆它们。
struct TurnPrefixOptions<'a> {
    model: &'a Model,
    api_key: Option<&'a str>,
    headers: Option<ProviderHeaders>,
    env: Option<ProviderEnv>,
    signal: Option<AbortScope>,
    thinking_level: Option<ThinkingLevel>,
    stream_fn: Option<StreamFn>,
    retry: Option<RetryPolicy>,
    callbacks: Option<RetryCallbacks>,
    session_id: Option<String>,
    custom_instructions: Option<String>,
}

/// 用准备好的数据生成压缩摘要。
///
/// 输入来自 [`prepare_compaction`](super::prepare_compaction)；本函数不读会话，只做 LLM 调用与文本拼接。
/// `preparation.settings` 不参与计算（摘要长度由模型输出上限决定）。
///
/// - 普通切点：对 `messages_to_summarize` 调一次摘要；`previous_summary` 存在时使用
///   更新 prompt。
/// - 切分 turn 且存在前缀消息：先摘要历史（没有历史时用前次摘要，仍没有则用
///   `"No prior history."`），再对 `turn_prefix_messages` 单独摘要；两份 usage 用
///   `combine_usage` 合并。最终文本是历史摘要 + 分隔线 + `**Turn Context (split turn):**`
///   + 前缀摘要。前缀消息为空时退化为普通单次摘要。
/// - 最后把文件列表追加到摘要末尾，并把 `CompactionDetails` 放进 `details`。
///
/// 返回值中 `estimated_tokens_after` 恒为 `None`（由调用方回填），`usage` 恒为
/// `Some(...)`。被分类为失败的摘要会立即返回错误，不会产生半成品结果；但 `aborted`
/// 响应不算失败（见 [`generate_summary_with_usage`]），取消时调用方需自行丢弃结果。
/// `first_kept_entry_id` 为空（手工构造的 preparation）时返回
/// [`CompactionError::FirstKeptEntryMissing`]。
///
/// TS 的位置参数保持原顺序（冻结的调用约定），因此显式关闭 `too_many_arguments`。
///
/// TS: `compaction.ts#compact`
#[allow(clippy::too_many_arguments)]
pub async fn compact(
    preparation: &CompactionPreparation,
    model: &Model,
    api_key: Option<&str>,
    headers: Option<ProviderHeaders>,
    custom_instructions: Option<&str>,
    signal: Option<AbortScope>,
    thinking_level: Option<ThinkingLevel>,
    stream_fn: Option<StreamFn>,
    env: Option<ProviderEnv>,
    retry: Option<RetryPolicy>,
    callbacks: Option<RetryCallbacks>,
    session_id: Option<String>,
) -> Result<CompactionResult, CompactionError> {
    check_split_turn_pairing(preparation).map_err(CompactionError::UnsafeHistory)?;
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

    let (summary, summary_usage): (String, Usage);

    if *is_split_turn && !turn_prefix_messages.is_empty() {
        let mut history_text =
            escape_boundary_tags(previous_summary.as_deref().unwrap_or("No prior history."))
                .into_owned();
        let mut history_usage: Option<Usage> = None;
        // 切点之前还有历史时才调用模型；否则直接复用前次摘要/占位文本。
        if !messages_to_summarize.is_empty() {
            let history_result = generate_summary_with_usage(
                messages_to_summarize,
                GenerateSummaryOptions {
                    model: model.clone(),
                    api_key: api_key.map(str::to_string),
                    headers: headers.clone(),
                    signal: signal.clone(),
                    custom_instructions: custom_instructions.map(str::to_string),
                    previous_summary: previous_summary.clone(),
                    thinking_level,
                    stream_fn: stream_fn.clone(),
                    env: env.clone(),
                    retry: retry.clone(),
                    callbacks: callbacks.clone(),
                    session_id: session_id.clone(),
                    prefix: None,
                },
            )
            .await?;
            history_text = history_result.text;
            history_usage = Some(history_result.usage);
        }
        // turn 前缀单独摘要：它描述被切开的 turn 的前半段，不能丢。
        let turn_prefix_result = generate_turn_prefix_summary(
            turn_prefix_messages,
            TurnPrefixOptions {
                model,
                api_key,
                headers,
                env,
                signal,
                thinking_level,
                stream_fn,
                retry,
                callbacks,
                session_id,
                custom_instructions: custom_instructions.map(str::to_string),
            },
        )
        .await?;
        summary = format!(
            "{history_text}\n\n---\n\n**Turn Context (split turn):**\n\n{}",
            turn_prefix_result.text
        );
        summary_usage = match history_usage {
            Some(history) => combine_usage(&history, &turn_prefix_result.usage),
            None => turn_prefix_result.usage,
        };
    } else {
        let result = generate_summary_with_usage(
            messages_to_summarize,
            GenerateSummaryOptions {
                model: model.clone(),
                api_key: api_key.map(str::to_string),
                headers,
                signal,
                custom_instructions: custom_instructions.map(str::to_string),
                previous_summary: previous_summary.clone(),
                thinking_level,
                stream_fn,
                env,
                retry,
                callbacks,
                session_id,
                prefix: None,
            },
        )
        .await?;
        summary = result.text;
        summary_usage = result.usage;
    }

    // 同步保存正文文件清单与下一次压缩用的 details。
    let mut summary = summary;
    let lists = compute_file_lists(file_ops);
    summary.push_str(&format_file_operations(
        &lists.read_files,
        &lists.modified_files,
    ));

    // `compact` 是公开 API，调用方可以传入手工构造的 preparation，因此这里再校验一次。
    if first_kept_entry_id.is_empty() {
        return Err(CompactionError::FirstKeptEntryMissing);
    }

    // `to_value` 对纯数据结构的失败理论上不可达；失败时退化为 JSON null，保持与 TS
    // `details: null` 的序列化形状一致。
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

/// 为切分 turn 生成 turn prefix 摘要。
///
/// prompt 由 `# Conversation` + 序列化消息 + `# Instructions` +
/// `TURN_PREFIX_SUMMARIZATION_PROMPT` 组成，`customInstructions` 非空时追加。与
/// [`generate_summary_with_usage`] 一样，调用后检查 stopReason 与 toolCall，错误 label 为
/// `"Turn prefix summarization"`。
///
/// TS: `compaction.ts#generateTurnPrefixSummary`
async fn generate_turn_prefix_summary(
    messages: &[AgentMessage],
    options: TurnPrefixOptions<'_>,
) -> Result<SummaryWithUsage, CompactionError> {
    let TurnPrefixOptions {
        model,
        api_key,
        headers,
        env,
        signal,
        thinking_level,
        stream_fn,
        retry,
        callbacks,
        session_id,
        custom_instructions,
    } = options;
    let instructions = custom_instructions
        .as_deref()
        .filter(|text| !text.is_empty())
        .map(escape_boundary_tags);
    fold_summary(
        messages,
        None,
        SummaryRequest {
            prefix: None,
            model,
            completion_options: create_summarization_options(
                model, api_key.map(str::to_string), headers, env, signal, thinking_level, session_id,
            ),
            stream_fn,
            retry,
            callbacks,
            label: "Turn prefix summarization",
            structured: false,
            output_language: None,
        },
        |conversation, previous| {
            let mut prompt = format!(
                "# Conversation\n{conversation}\n\n# Instructions\n{TURN_PREFIX_SUMMARIZATION_PROMPT}"
            );
            if let Some(previous) = previous {
                prompt.push_str(&format!(
                    "\n\nUse the previous checkpoint with the newer conversation above.\n<previous-summary>\n{previous}\n</previous-summary>"
                ));
            }
            if let Some(instructions) = &instructions {
                prompt.push_str(&format!("\n\nAdditional focus: {instructions}"));
            }
            prompt
        },
        |_| String::new(),
    )
    .await
}
