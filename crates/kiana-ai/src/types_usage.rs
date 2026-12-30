//! Provider usage and cache-read evidence.

use crate::types::UsageCost;
use serde::{Deserialize, Serialize};

/// Evidence for cache reads and the prompt tokens covered by those readings.
/// Missing evidence on older usage records must not be interpreted as zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheReadEvidence {
    /// Cache reads from requests that reported a valid reading.
    pub reported_read: u64,
    /// Net input plus cache reads and writes for those same requests.
    pub reported_prompt: u64,
    pub reported_requests: u64,
    pub unreported_requests: u64,
    /// At least one older or otherwise unclassified usage was combined in.
    pub legacy_unknown: bool,
}

impl CacheReadEvidence {
    /// Create evidence for one provider usage receipt.
    pub fn reported(input: u64, read: u64, write: u64) -> Self {
        Self {
            reported_read: read,
            reported_prompt: input.saturating_add(read).saturating_add(write),
            reported_requests: 1,
            ..Self::default()
        }
    }

    /// Create evidence for a receipt that did not report cache reads.
    pub fn unreported() -> Self {
        Self {
            unreported_requests: 1,
            ..Self::default()
        }
    }

    /// Reject internally inconsistent external or persisted evidence.
    pub fn checked(&self) -> Self {
        if self.reported_read > self.reported_prompt
            || (self.reported_requests == 0
                && (self.reported_read != 0 || self.reported_prompt != 0))
        {
            Self {
                legacy_unknown: true,
                ..Self::default()
            }
        } else {
            *self
        }
    }

    /// Combine independent readings without attributing unknown input to them.
    pub fn combine(&self, other: &Self) -> Self {
        let first = self.checked();
        let other = other.checked();
        Self {
            reported_read: first.reported_read.saturating_add(other.reported_read),
            reported_prompt: first.reported_prompt.saturating_add(other.reported_prompt),
            reported_requests: first
                .reported_requests
                .saturating_add(other.reported_requests),
            unreported_requests: first
                .unreported_requests
                .saturating_add(other.unreported_requests),
            legacy_unknown: first.legacy_unknown || other.legacy_unknown,
        }
    }
}

/// `Usage`。
///
/// 一次模型调用的 token 用量与费用。字段口径由各适配器统一：`input` 通常是**已扣除**
/// 缓存命中与缓存写入后的净输入，缓存部分单列在 `cache_read`/`cache_write`。
/// `total_tokens` 有的直接采用 provider 上报值、有的由适配器重算；下游
/// `utils::estimate::calculate_context_tokens` 只在它为 0 时才回退到四项之和。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// 净输入 token（不含缓存命中/写入）。
    pub input: u64,
    /// 输出 token（含 reasoning）。
    pub output: u64,
    /// 命中 prompt cache 的输入 token。
    pub cache_read: u64,
    /// Coverage of cache-read measurements; absent on historical usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_evidence: Option<CacheReadEvidence>,
    /// 写入 prompt cache 的输入 token。
    pub cache_write: u64,
    /// Subset of `cacheWrite` written with 1h retention. Only Anthropic reports this split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write1h: Option<u64>,
    /// Reasoning tokens; a subset of `output`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    /// 总 token 数；口径由适配器保证（provider 上报值或四项之和）。为 0 时下游会回退到
    /// `input + output + cache_read + cache_write`。
    pub total_tokens: u64,
    /// 本调用费用明细。
    pub cost: UsageCost,
    /// provider 服务端联网搜索的执行次数（Anthropic `server_tool_use.web_search_requests`、
    /// OpenAI Responses `tool_usage.web_search.num_requests`）。0 时省略，旧会话照常解码。
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub web_search_requests: u32,
}

impl Usage {
    /// Record whether this provider receipt included a valid cache-read count.
    /// Call only after the input and cache-write buckets are finalized.
    pub fn set_cache_read_evidence(&mut self, reported: bool) {
        self.cache_read_evidence = Some(if reported {
            CacheReadEvidence::reported(self.input, self.cache_read, self.cache_write)
        } else {
            CacheReadEvidence::unreported()
        });
    }
}

/// serde 跳过默认的 0 值。
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}
