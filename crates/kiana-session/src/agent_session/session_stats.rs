//! Public session statistics.

use super::*;

/// TS: `agent-session.ts#SessionStats`。键序固定（ca-rpc-print.md §2.5.4）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    /// 会话文件路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// 会话 id。
    pub session_id: String,
    /// 用户消息数。
    pub user_messages: u64,
    /// assistant 消息数。
    pub assistant_messages: u64,
    /// 工具调用数。
    pub tool_calls: u64,
    /// 工具结果数。
    pub tool_results: u64,
    /// 消息总数。
    pub total_messages: u64,
    /// 累计 token。
    pub tokens: SessionStatsTokens,
    /// 累计成本。
    pub cost: f64,
    /// 上下文用量。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<kiana_ext_api::types::ContextUsage>,
}

/// [`SessionStats`] 的 `tokens`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatsTokens {
    /// 输入 token。
    pub input: f64,
    /// 输出 token。
    pub output: f64,
    /// 缓存读 token。
    pub cache_read: f64,
    /// 缓存写 token。
    pub cache_write: f64,
    /// 总计。
    pub total: f64,
    /// 缓存读取量的报告证据；空会话没有证据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_evidence: Option<kiana_ai::types::CacheReadEvidence>,
}
