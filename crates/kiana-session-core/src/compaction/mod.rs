//! core/compaction（历史压缩、工具结果裁剪、分支摘要）。
//!
//! 纯函数式的压缩逻辑：token 估算、切点选择、摘要 prompt 组装，以及所有摘要调用共用的
//! LLM 收敛点 [`complete_summarization`]。会话管理（I/O）由 kiana-session 负责。
//!
//! # 这个模块解决什么问题
//! 上下文窗口接近上限时，继续把完整历史发给模型会失败或超出预算。压缩把旧历史交给 LLM
//! 生成一份结构化摘要，后续请求只携带“摘要 + 最近消息”，任务仍能继续。本模块只负责
//! 决定总结哪些消息、保留哪些消息，以及调用模型生成摘要；把摘要写成压缩条目、落盘、
//! 发事件等 I/O 由 `kiana-session` 的 `AgentSession` 完成。
//!
//! # 在系统中的位置
//! - 上游：`kiana-session` 的自动/手动压缩先调用 [`prepare_compaction`] 得到
//!   [`CompactionPreparation`]，再调用 [`compact`]；`session_before_compact` 扩展事件把
//!   同一份 preparation 暴露给 `kiana-extensions`，扩展可以取消压缩或直接提供
//!   [`CompactionResult`]。
//! - 下游：`kiana-ai`（模型/消息类型、`complete_simple`、重试与取消）、
//!   会话条目、投影、`convert_to_llm` 与本模块的 [`utils`]
//!   （文件操作收集、消息序列化）。
//! - 分支摘要（`branch_summarization` 模块）复用本模块的 [`CompactionError`]、
//!   [`complete_summarization`] 与 `build_summarization_context`，两条摘要链路共享重试与
//!   错误语义。
//!
//! # 一次压缩的执行流程
//! 1. [`prepare_compaction`]：修复 session-core 无法类型化的 `message` 条目，构建投影，
//!    定位上一次压缩边界，按 `keep_recent_tokens` 选切点，产出待摘要消息、turn 前缀消息、
//!    文件操作与 `tokens_before`。
//! 2. [`compact`]：普通情况一次 LLM 摘要；切分 turn 时先摘要历史、再摘要 turn 前缀，
//!    最后拼成一份文本。
//! 3. 文件列表拼到摘要末尾并写入 `details`，由调用方保存。
//!
//! # 重要约束
//! TS 兼容路径保留 UTF-16 长度、`Number()` 与 `NaN` 语义，也保留畸形会话的降级行为。
//! - prompt 常量属于当前稳定契约，由模块测试锁定长度；它们直接进入模型上下文，改动需同步测试。
//! - 取消信号来自 `StreamOptions.signal`，经 `AbortScope` 传给重试循环；在重试层面它只
//!   负责打断退避，更底层的请求中断由 `kiana-ai` 的流实现处理。

mod answer_room;
pub mod branch_summarization;
pub mod cliff;
mod context_usage;
mod cut_point;
mod error;
mod estimate;
mod execution;
pub mod fallback;
pub mod gate;
pub mod pipeline;
mod preparation;
mod projection;
pub mod pruning;
pub mod ptl;
pub mod recovery;
pub mod structured_summary;
mod summary;
mod summary_window;
#[cfg(test)]
mod tests;
mod types;
pub mod utils;

pub use answer_room::{AnswerRoomEstimate, answer_room_fits, estimate_answer_room};
pub use branch_summarization::*;
pub use cliff::{CliffOptions, CliffResult, CliffToolSignature, CompactionMode, cliff_compact};
pub use context_usage::{
    calculate_context_tokens, estimate_context_tokens, estimate_projected_context_tokens,
    get_last_assistant_usage, should_compact,
};
pub use cut_point::{find_cut_point, find_turn_start_index};
pub use error::CompactionError;
pub use estimate::estimate_plain_text_tokens;
pub use estimate::{estimate_tokens, estimate_tool_result_tokens};
pub use execution::compact;
pub use preparation::{prepare_compaction, prepare_compaction_scoped};
pub use summary::{
    complete_summarization, generate_summary, generate_summary_with_usage,
    get_summarization_failure,
};

pub(crate) use estimate::{estimate_tokens_f64, json_content_chars_f64};
pub(crate) use preparation::entry_from_hook_truthy;
pub(crate) use projection::context_messages_for_entry;
pub(crate) use summary::{
    build_summarization_context, create_summarization_options, summarization_failure,
};
pub(crate) use summary_window::{SummaryRequest, fold_summary};

pub use pruning::{
    DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS, DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
    plan_aggregate_tool_result_budget_hysteresis,
};
pub use types::*;
pub use utils::*;
