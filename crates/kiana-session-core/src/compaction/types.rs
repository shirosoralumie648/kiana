//! Compaction settings, preparation, and result types.

use kiana_agent_core::types::{AgentMessage, StreamFn, ThinkingLevel};
use kiana_ai::types::{JsonValue, Model, ProviderEnv, ProviderHeaders, TranscriptContext, Usage};
use kiana_ai::utils::abort::AbortScope;
use kiana_ai::utils::retry::{RetryCallbacks, RetryPolicy};
use serde::{Deserialize, Serialize};

use super::utils::{FileOperations, FileValue};

/// `CompactionEntry.details` 中保存的文件跟踪信息。
///
/// 该结构同时是 [`CompactionResult`] 的 `details` 内容与会话条目 `details` 的读回形状：
/// 下一次 [`super::prepare_compaction`] 会把 `readFiles` / `modifiedFiles` 重新并入文件跟踪。
/// 路径元素保留原始 JSON 值（[`FileValue`]），排序与渲染由 `utils` 按 JS 规则处理。
///
/// TS: `compaction.ts#CompactionDetails`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionDetails {
    /// 只读文件。
    pub read_files: Vec<FileValue>,
    /// 修改过的文件。
    pub modified_files: Vec<FileValue>,
}

/// 保留显式 `null`：`details?: T` 里省略与 `null` 是两种不同的 JSON 形状。
fn deserialize_present_json<'de, D>(deserializer: D) -> Result<Option<JsonValue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    JsonValue::deserialize(deserializer).map(Some)
}

/// `compact()` 的返回值；SessionManager 保存时会补 uuid/parentUuid。
///
/// 字段流转：[`super::compact`] 填好 `summary` / `first_kept_entry_id` / `tokens_before` /
/// `usage` / `details`，`estimated_tokens_after` 留空；调用方追加条目后重新估算上下文并
/// 回填该字段（`kiana-session` 的 `AgentSession` 即如此）。扩展也可以通过
/// `session_before_compact` 直接提供本结构，此时扩展负责 `summary` / `first_kept_entry_id` /
/// `tokens_before` / `usage` / `details`；`estimated_tokens_after` 仍由调用方重新估算并覆盖
/// （`AgentSession` 在自动与手动路径都会用重算值替换扩展传入的值）。
///
/// TS: `compaction.ts#CompactionResult`（TS 的泛型 `<T>` 在 Rust 侧用任意 JSON 表达）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionResult {
    /// 摘要文本（含文件列表）。
    pub summary: String,
    /// 保留区起点的条目 id。
    pub first_kept_entry_id: String,
    /// 压缩前的上下文 token 数。
    pub tokens_before: u64,
    /// 压缩后的估算 token 数（`compact()` 不设置）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_tokens_after: Option<u64>,
    /// 生成摘要的 LLM 调用用量。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// 扩展私有数据（例如结构化压缩的版本标记）。
    ///
    /// 显式 `null` 会保留（TS 里 `details: null` 与缺省是两种 JSON 形状）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_json"
    )]
    pub details: Option<JsonValue>,
}

// ============================================================================
// 类型
// ============================================================================

/// [`Default`] 与 [`DEFAULT_COMPACTION_SETTINGS`] 的数值相同，但两者是独立定义，
/// 修改其中一处必须同步另一处，否则“缺省设置”的含义会随入口不同而变化。
///
/// TS: `compaction.ts#CompactionSettings`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionSettings {
    /// 是否启用自动压缩。
    pub enabled: bool,
    /// 为 prompt + 回复保留的 token 数。
    pub reserve_tokens: u64,
    /// 最近需要保留的 token 数。
    pub keep_recent_tokens: u64,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        CompactionSettings {
            enabled: true,
            reserve_tokens: 16384,
            keep_recent_tokens: 20000,
        }
    }
}

/// 默认压缩设置。
///
/// 这是 `CompactionSettings::default()` 的常量副本；`Default` 实现不是 `const fn`，
/// 无法复用，因此两处数值需手工保持一致。
///
/// TS: `compaction.ts#DEFAULT_COMPACTION_SETTINGS`
pub const DEFAULT_COMPACTION_SETTINGS: CompactionSettings = CompactionSettings {
    enabled: true,
    reserve_tokens: 16384,
    keep_recent_tokens: 20000,
};

/// 上下文 token 估算结果。
///
/// 不变量：`tokens == usage_tokens + trailing_tokens`（两处都用饱和加法）。有有效 usage
/// 时，`usage_tokens` 是锚点值、`trailing_tokens` 只统计锚点之后的消息；没有有效 usage
/// 时 `usage_tokens` 为 0，`tokens` 与 `trailing_tokens` 都等于对全部消息的纯字符估算，
/// `last_usage_index` 为 `None`。
///
/// TS: `compaction.ts#ContextUsageEstimate`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContextUsageEstimate {
    /// 估算的上下文 token 总数。
    pub tokens: u64,
    /// 来自最后一次 assistant usage 的 token 数。
    pub usage_tokens: u64,
    /// usage 之后的尾随消息估算 token 数。
    pub trailing_tokens: u64,
    /// 最后一次有效 usage 在消息列表中的下标。
    pub last_usage_index: Option<usize>,
}

/// 切点选择结果。
///
/// 所有下标都是调用方传入的 entries 切片下标（不是消息下标）。`turn_start_index` 为
/// `None` 表示未识别到被切开的 turn：切点落在 turn 起点，或区间内找不到 turn 起点
/// （TS 同样用 `-1` 表达这两种情形）；`is_split_turn` 为真时
/// `turn_start_index` 必然为 `Some`（由 [`super::find_cut_point`] 与 `find_projected_cut_point`
/// 的构造方式保证；后者是私有函数，仅在此说明）。
///
/// TS: `compaction.ts#CutPointResult`（TS 的 `turnStartIndex: -1` 用 `None` 表达）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CutPointResult {
    /// 保留区起点条目下标。
    pub first_kept_entry_index: usize,
    /// 被切开的 turn 的起始条目下标（未切开时为 `None`）。
    pub turn_start_index: Option<usize>,
    /// 切点是否落在 turn 中间。
    pub is_split_turn: bool,
}

/// 压缩前的准备数据（供扩展在 `before_compact` 检查/修改）。
///
/// 由 [`super::prepare_compaction`] 构造，随后同时交给 `before_compact` 扩展与 [`super::compact`]。
/// `messages_to_summarize` 与 `turn_prefix_messages` 覆盖两种切点情形：普通切点全部进
/// 前者；切分 turn 时，turn 起点到切点之间的消息进后者、切点之前的历史进前者。两者都
/// 为空时 [`super::prepare_compaction`] 返回 `None`，因此不会生成空摘要。
///
/// TS: `compaction.ts#CompactionPreparation`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionPreparation {
    /// 保留区起点条目 id。
    pub first_kept_entry_id: String,
    /// 将被总结并丢弃的消息。
    pub messages_to_summarize: Vec<AgentMessage>,
    /// 将被总结成 turn prefix 摘要的消息（切分 turn 时）。
    pub turn_prefix_messages: Vec<AgentMessage>,
    /// 切点是否落在 turn 中间。
    pub is_split_turn: bool,
    /// 压缩前的上下文 token 数。
    pub tokens_before: u64,
    /// 上一次压缩的摘要（用于迭代更新）。
    ///
    /// `None` 同时表示 TS 的 `undefined`（条目缺 `summary`）与 `null`（`summary: null`）：
    /// 两者在下游的真值判断与 `??` 里语义相同，`Option<String>` 无法区分；序列化时省略该
    /// 键（TS 对 `undefined` 也省略，对 `null` 会输出 `null`——畸形会话才有的差异）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_summary: Option<String>,
    /// 从 `messages_to_summarize` 提取的文件操作。
    pub file_ops: FileOperations,
    /// 当前压缩设置。
    pub settings: CompactionSettings,
}

/// `generateSummary` 的具名参数。未提供模型流时使用 `complete_simple`；
/// 未提供 routing session id 时由摘要请求分配一个。
#[derive(Default)]
pub struct GenerateSummaryOptions {
    /// 用于摘要的模型。
    pub model: Model,
    /// API key。
    pub api_key: Option<String>,
    /// 请求头。
    pub headers: Option<ProviderHeaders>,
    /// 取消信号。
    pub signal: Option<AbortScope>,
    /// 追加到 prompt 的自定义焦点。
    pub custom_instructions: Option<String>,
    /// 上一次压缩的摘要（存在时使用更新 prompt）。
    pub previous_summary: Option<String>,
    /// thinking level。
    pub thinking_level: Option<ThinkingLevel>,
    /// 可选的会话 stream 函数。
    pub stream_fn: Option<StreamFn>,
    /// provider 作用域环境变量。
    pub env: Option<ProviderEnv>,
    /// 重试策略。
    pub retry: Option<RetryPolicy>,
    /// 重试回调。
    pub callbacks: Option<RetryCallbacks>,
    /// routing session id。
    pub session_id: Option<String>,
    /// 复用对话前缀的摘要请求上下文；`None` 时按独立摘要窗口处理。
    pub prefix: Option<TranscriptContext>,
}

/// 摘要结果与其 usage。
///
/// TS: `compaction.ts#generateSummaryWithUsage` 的返回对象 `{ text, usage }`
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryWithUsage {
    /// 摘要文本。
    pub text: String,
    /// 生成摘要的 LLM 调用用量。
    pub usage: Usage,
}
