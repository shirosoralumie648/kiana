use super::*;

/// 已归档的内容；不属于当前请求 token 估算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedItem {
    /// 可用于读取的归档引用。
    pub uri: String,
    /// 归档来源。
    pub source: String,
    /// 归档原文的估计 token 数。
    pub tokens: u64,
}

/// 上下文报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextReport {
    /// 模型 id。
    pub model: String,
    /// provider id。
    pub provider: String,
    /// 重建后的下一次请求 token 总量。
    pub total_tokens: u64,
    /// 最后一条 assistant usage 提供的锚点 token（没有则为 0）。
    pub usage_tokens: u64,
    /// usage 之后追加消息的估算 token。
    pub trailing_tokens: u64,
    /// 上下文窗口。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// 使用率（`total_tokens / context_window`）。
    pub utilization: f64,
    /// 工具类合计。
    pub tool_tokens: u64,
    /// prompt 类合计。
    pub prompt_tokens: u64,
    /// turn-context 类合计。
    pub turn_context_tokens: u64,
    /// 普通消息类合计。
    pub segment_tokens: u64,
    /// 工具分段。
    pub tools: Vec<ContextSegment>,
    /// prompt 分段。
    pub prompt: Vec<ContextSegment>,
    /// turn-context 分段。
    pub turn_context: Vec<ContextSegment>,
    /// 普通消息分段。
    pub segments: Vec<ContextSegment>,
    /// 不属于当前请求的归档条目。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<ArchivedItem>,
    /// 重建后的消息数量（含 stand-in）。
    pub request_message_count: usize,
}

impl ContextReport {
    /// 归档原文的估计 token 总数，不计入当前请求。
    pub fn archived_tokens(&self) -> u64 {
        self.archived
            .iter()
            .fold(0_u64, |total, item| total.saturating_add(item.tokens))
    }

    /// 所有分段。
    pub fn all_segments(&self) -> Vec<&ContextSegment> {
        self.tools
            .iter()
            .chain(self.prompt.iter())
            .chain(self.turn_context.iter())
            .chain(self.segments.iter())
            .collect()
    }
}
