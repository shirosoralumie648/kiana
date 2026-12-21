//! 压缩前的 tool-result pruning（确定性、无 LLM）。
//!
//! 设计来源（只借鉴行为，不复制代码）：
//! - `reference_project/oh-my-pi/packages/agent/src/compaction/pruning.ts`：
//!   `protectTokens = 40_000`、`minimumSavings = 20_000`、`MIN_PRUNE_TOKENS = 50`、
//!   superseded read 优先、skill/plan 保护、精确 placeholder、原地 blank；
//! - `reference_project/oh-my-pi/packages/agent/src/compaction/tool-protection.ts`：
//!   工具调用配对查找与 `skill://` / active plan 的 read 保护；
//! - `reference_project/ClaudeCode/src/services/compact/microCompact.ts`：
//!   `[Old tool result content cleared]` 占位符与“只改内容、不删消息”的 microcompact
//!   形态。
//!
//! # 不变量
//!
//! 1. **只原地改内容**：entry 的 id、parentId、顺序、`toolCallId`、`toolName` 都不变，
//!    assistant(tool_calls) 与 tool_result 的配对始终合法；
//! 2. **保护窗口**：最新 [`DEFAULT_PROTECT_TOKENS`] 个 tool-output token 原样保留；
//!    superseded / useless 结果可以穿透该窗口。仍有明确缓存命中或写入的活跃前缀始终保留；
//! 3. **回收门槛**：估算节省 < [`DEFAULT_MINIMUM_SAVINGS`] 时返回原始历史（`applied=false`），
//!    避免为一点收益破坏 prompt cache；
//! 4. **小结果不动**：token 数 < [`MIN_PRUNE_TOKENS`] 的结果 blank 后反而变大；
//! 5. **失败证据**：错误结果仅在同范围已重试或被更新的成功读取覆盖时可清除。
//!
//! # 与调用方的关系
//!
//! [`prune_tool_outputs`] 返回纯计算的候选与新历史，压缩编排可在提交时用候选编辑保留区。
//! 聚合预算由 [`enforce_aggregate_tool_result_budget`] 在构建请求前执行。

use crate::session_manager::SessionEntry;

mod active_history;
mod aggregate_budget;
mod history;
mod messages;
mod protection;

pub use aggregate_budget::{
    enforce_aggregate_tool_result_budget, plan_aggregate_tool_result_budget,
    plan_aggregate_tool_result_budget_hysteresis,
    plan_aggregate_tool_result_budget_with_replacements,
};
pub use history::{classify_useless, prune_tool_outputs};
pub use messages::{
    collect_tool_calls, is_tool_result, message_entry, messages_pairing_violations,
    tool_pairing_violations, tool_result_message, tool_result_text, typed_user_text,
};
pub use protection::{is_complete_read_result, is_protected_result, read_supersede_key};

/// 默认保护的最新 tool-output token 数。
pub const DEFAULT_PROTECT_TOKENS: u64 = 40_000;
/// 默认最小回收量（token）；低于它不做任何改动。
pub const DEFAULT_MINIMUM_SAVINGS: u64 = 20_000;
/// 小于该 token 数的结果不 blank（占位符本身有成本）。
pub const MIN_PRUNE_TOKENS: u64 = 50;
/// 聚合 tool-result token 超过此水位时触发批量清除。
pub const DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS: u64 = 120_000;
/// 批量清除的默认目标水位（tool-result token）。
pub const DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS: u64 = 40_000;

/// 被更新一次同文件读取覆盖时的精确占位符。
pub const SUPERSEDED_NOTICE: &str = "[Superseded by a newer read of this file]";
/// 零结果 grep / 等待类结果的精确占位符。
pub const USELESS_NOTICE: &str = "[Uneventful result elided]";
/// 聚合预算清除结果、但没有 artifact 时的占位符。
pub const CLEARED_NOTICE: &str = "[Old tool result content cleared]";

/// 聚合预算清除结果、完整内容已落盘时的占位符。
pub fn cleared_with_artifact_notice(path: &str) -> String {
    format!("[Old tool result content cleared; artifact: {path}]")
}

/// 年龄裁剪的占位符（保留原 token 数，便于诊断）。
pub fn truncated_notice(tokens: u64) -> String {
    format!("[Output truncated - {tokens} tokens]")
}

/// tool-result 保护匹配器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtectedToolMatcher {
    /// 按工具名保护（例如 `skill`）。
    ToolName(String),
    /// 保护 `read` 的 skill 文档（`skill://` URL、`/skills/…/SKILL.md`）。
    SkillRead,
    /// 保护 active plan 的 read 结果（路径精确匹配，忽略 `local:/` 与读取器后缀）。
    PlanRead {
        /// 当前会话的 plan 路径；空集合表示没有 active plan。
        paths: Vec<String>,
    },
    /// 保护对 artifact 自身的回读（清除它只会产生新的 artifact，可能无限循环）。
    ArtifactRead,
}

/// pruning 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneConfig {
    /// 保护的最新 tool-output token 数。
    pub protect_tokens: u64,
    /// 最小回收量；不足时整次 prune 回滚为 no-op。
    pub minimum_savings: u64,
    /// 保护匹配器。
    pub protected_tools: Vec<ProtectedToolMatcher>,
    /// 是否清除工具标记为 useless 的结果（零结果 grep / wait）。
    pub prune_useless: bool,
    /// 最新压缩条目的 `firstKeptEntryId`；它之前的条目不会被发送，跳过。
    pub keep_boundary_id: Option<String>,
    /// 是否启用 superseded read 检测（默认启用）。
    pub prune_superseded: bool,
    /// 用于缓存空闲期限的当前 Unix 毫秒数。缺省时使用可用的本机时钟。
    pub cache_now_ms: Option<i64>,
    /// A scoped writer supplied by the owning session. No history is
    /// changed when an explicitly configured write fails.
    pub archive: Option<kiana_core::artifact_store::ProjectionArchive>,
}

impl Default for PruneConfig {
    fn default() -> Self {
        Self {
            protect_tokens: DEFAULT_PROTECT_TOKENS,
            minimum_savings: DEFAULT_MINIMUM_SAVINGS,
            protected_tools: vec![
                ProtectedToolMatcher::SkillRead,
                ProtectedToolMatcher::ArtifactRead,
                ProtectedToolMatcher::PlanRead { paths: Vec::new() },
                // 新版 `skill` 工具的结果不带 `skill://` / `SKILL.md` 路径，必须按工具名保护，
                // 否则活跃技能正文会在输出超过保护窗口后被当作旧结果清除。
                ProtectedToolMatcher::ToolName("skill".to_string()),
            ],
            prune_useless: true,
            keep_boundary_id: None,
            prune_superseded: true,
            cache_now_ms: None,
            archive: None,
        }
    }
}

impl PruneConfig {
    /// 设置 active plan 路径。
    pub fn with_plan_paths(mut self, paths: Vec<String>) -> Self {
        for matcher in &mut self.protected_tools {
            if let ProtectedToolMatcher::PlanRead { paths: configured } = matcher {
                *configured = paths.clone();
            }
        }
        if !self
            .protected_tools
            .iter()
            .any(|matcher| matches!(matcher, ProtectedToolMatcher::PlanRead { .. }))
        {
            self.protected_tools
                .push(ProtectedToolMatcher::PlanRead { paths });
        }
        self
    }

    /// 设置压缩边界。
    pub fn with_boundary(mut self, first_kept_entry_id: Option<String>) -> Self {
        self.keep_boundary_id = first_kept_entry_id;
        self
    }

    /// 为可重放的裁剪决策或无系统时钟的宿主提供 Unix 毫秒数。
    pub fn with_cache_time(mut self, now_ms: i64) -> Self {
        self.cache_now_ms = Some(now_ms);
        self
    }
}

/// 一次 prune 的产物。
#[derive(Debug, Clone, PartialEq)]
pub struct PruneOutcome {
    /// 处理后的条目（纯函数结果；入参未被修改）。
    pub entries: Vec<SessionEntry>,
    /// 被 blank 的结果。
    pub pruned: Vec<PruneRecord>,
    /// 估算节省的 token。
    pub tokens_saved: u64,
    /// 是否真正应用（false 表示收益不足或没有候选）。
    pub applied: bool,
}

impl PruneOutcome {
    fn untouched(entries: &[SessionEntry]) -> Self {
        Self {
            entries: entries.to_vec(),
            pruned: Vec::new(),
            tokens_saved: 0,
            applied: false,
        }
    }

    /// 是否没有任何改动。
    pub fn is_noop(&self) -> bool {
        !self.applied
    }
}

/// 单条被 blank 的记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneRecord {
    /// 会话条目 id。
    pub entry_id: String,
    /// 工具名。
    pub tool_name: String,
    /// 占位符。
    pub notice: String,
}

/// 一次 result 的“无用”分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UselessKind {
    /// grep 零匹配。
    ZeroResultGrep,
    /// 成功的等待/睡眠。
    Wait,
    /// 工具在 details 里显式标记 `useless: true`。
    Flagged,
}

/// 聚合 tool-result 预算的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateBudgetOutcome {
    /// 处理后的条目。
    pub entries: Vec<SessionEntry>,
    /// 被清除的条目及其占位符（可直接用于 `append_context_edit`）。
    pub cleared: Vec<PruneRecord>,
    /// 清除后的估算 tool-result token 总数。
    pub tokens_after: u64,
    /// 因没有 artifact 而只能使用无路径占位符的条目数。
    pub cleared_without_artifact: usize,
}

/// 聚合预算的清除计划（不复制 `entries`）。
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateClearPlan {
    /// 需要清除的条目及其占位符（可直接用于 `append_context_edit`）。
    pub cleared: Vec<PruneRecord>,
    /// 清除后的估算 tool-result token 总数。
    pub tokens_after: u64,
    /// 因没有 artifact 而只能使用无路径占位符的条目数。
    pub cleared_without_artifact: usize,
}

/// tool call/result 配对违规（用于 split-turn 与压缩后自检）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingViolation {
    /// 条目下标。
    pub index: usize,
    /// 说明。
    pub message: String,
}

#[cfg(test)]
mod tests;
