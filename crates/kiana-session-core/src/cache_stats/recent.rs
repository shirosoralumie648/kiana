//! 最近一次 cache 未命中的归类，以及久置回来提示的估算。
//!
//! 与 [`super`] 的扫描模型同源：这里从会话条目自己推导最近一次 miss，因为交互式终端
//! 拿不到 `CacheLedgerView`（只有服务端 daemon 有 `ContextXRay`）。

use super::*;

/// 1 小时缓存保留的 TTL：模型没声明 `prompt_cache` 时长时 Long 档的回落值。
pub const LONG_CACHE_TTL_MS: f64 = 60.0 * 60.0 * 1000.0;

/// cache 未命中的原因归类。
///
/// 全仓库共用这一套枚举：`kiana_session::cockpit_projection::cache_ledger` 的
/// `CacheMissReason` 直接从这里重导出，daemon 的 `CacheLedgerSnapshot` 与 `/status`、
/// `/cost`、`/usage` 的最近未命中提示都按同一套归类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheMissReason {
    /// 普通新增后缀：上一轮的前缀都命中了，只有新追加的 token 未缓存。
    NormalSuffixGrowth,
    /// 刚压缩过上下文：压缩摘要改变了前缀，本轮重新写入缓存。
    CompactionRepay,
    /// 距上次请求的空闲时间达到缓存 TTL，上游缓存已过期。
    UpstreamTtlExpired,
    /// 换了模型（provider/model 变了）。
    ModelOrPrefixChanged,
    /// 没有上面这些理由，本应命中却没命中：服务商那边没命中。
    ProviderMiss,
}

/// 最近一次 cache 未命中的事实，供 `/status`、`/cost`、`/usage` 的提示文案使用。
#[derive(Debug, Clone, PartialEq)]
pub struct RecentCacheMiss {
    pub cause: CacheMissReason,
    pub missed_tokens: f64,
    pub missed_cost: f64,
    pub idle_ms: f64,
    /// 产生这次未命中的 assistant 消息时间戳（Unix 毫秒）。
    pub timestamp_ms: f64,
    /// 判定 `UpstreamTtlExpired` 用的阈值（毫秒）。
    pub ttl_ms: f64,
    /// `ttl_ms` 是否来自发生未命中时写入的快照；`false` 表示没有当时的快照，
    /// 是按当前设置估算的回退值（展示文案要注明）。
    pub ttl_from_snapshot: bool,
}

/// 最近一次 cache 未命中；没有 miss 时返回 `None`。
///
/// 先取 [`collect_cache_misses`] 的最后一条（普通轮次的 miss），再单独找“刚压缩后的
/// 第一条 assistant 消息”作为 `CompactionRepay` 候选（`scan` 遇 compaction 会清空基线，
/// 所以它不会出现在 `collect_cache_misses` 里）；两者取条目下标更靠后的那条。
/// `model_changed` 记为 `ModelOrPrefixChanged`，`idle_ms >= ttl_ms` 记为
/// `UpstreamTtlExpired`，其余记为 `ProviderMiss`。
pub fn recent_cache_miss(
    entries: &[SessionEntry],
    models: &dyn ModelPriceSource,
    ttl_ms: f64,
) -> Option<RecentCacheMiss> {
    let suffix = collect_cache_misses(entries, models).last().cloned();
    let compaction = last_compaction_repay(entries, models);

    let (index, miss, compaction_repay) = match (suffix, compaction) {
        (Some((suffix_index, miss)), Some((compaction_index, compaction_miss))) => {
            if compaction_index > suffix_index {
                (compaction_index, compaction_miss, true)
            } else {
                (suffix_index, miss, false)
            }
        }
        (Some((index, miss)), None) => (index, miss, false),
        (None, Some((index, miss))) => (index, miss, true),
        (None, None) => return None,
    };
    let (ttl_ms, ttl_from_snapshot) = snapshot_ttl_ms(entries, index, ttl_ms);
    let cause = if compaction_repay {
        CacheMissReason::CompactionRepay
    } else {
        classify_cause(&miss, ttl_ms)
    };
    Some(RecentCacheMiss {
        cause,
        missed_tokens: miss.missed_tokens,
        missed_cost: miss.missed_cost,
        idle_ms: miss.idle_ms,
        timestamp_ms: assistant_timestamp(entries, index)?,
        ttl_ms,
        ttl_from_snapshot,
    })
}

/// 发生这次未命中时的缓存保留阈值快照：从这条 assistant 往前找最近一条带 cache 写入的
/// usage，按 `cache_write1h` 判断当时是长保留（1h）还是短保留（5m）。
///
/// 只扫严格早于当前条目的记录：当前这轮自己也会写缓存，它的 `cacheWrite1h` 是本轮的，
/// 不能当成被 miss 前缀当时的阈值。往前遇到压缩、分支摘要、模型切换或 provider/model
/// 变了就回退到当前阈值；没有 `cacheWrite1h` 数据的 provider 同样回退。
/// 返回 `(阈值, 是否来自快照)`：`false` 表示阈值是按当前设置估算的。
fn snapshot_ttl_ms(entries: &[SessionEntry], index: usize, fallback: f64) -> (f64, bool) {
    let Some(SessionEntry::Message(current)) = entries.get(index) else {
        return (fallback, false);
    };
    let Some(current_view) = assistant_view(&current.message) else {
        return (fallback, false);
    };
    for entry in entries.iter().take(index).rev() {
        match entry {
            SessionEntry::Compaction(_)
            | SessionEntry::BranchSummary(_)
            | SessionEntry::ModelChange(_) => return (fallback, false),
            SessionEntry::Unknown(_)
                if matches!(
                    entry.kind(),
                    "compaction" | "branch_summary" | "model_change"
                ) =>
            {
                return (fallback, false);
            }
            SessionEntry::Message(message_entry) => {
                let Some(view) = assistant_view(&message_entry.message) else {
                    continue;
                };
                if view.provider != current_view.provider || view.model != current_view.model {
                    return (fallback, false);
                }
                if view.usage.cache_write > 0.0 {
                    return match cache_write1h_tokens(&message_entry.message) {
                        Some(long_tokens) if long_tokens > 0.0 => (LONG_CACHE_TTL_MS, true),
                        Some(_) => (CACHE_TTL_MS, true),
                        None => (fallback, false),
                    };
                }
            }
            _ => {}
        }
    }
    (fallback, false)
}

/// 这条消息 `usage.cacheWrite1h` 的 token 数（仅 Anthropic/Bedrock 类 provider 会报）。
fn cache_write1h_tokens(message: &AgentMessage) -> Option<f64> {
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            assistant.usage.cache_write1h.map(|tokens| tokens as f64)
        }
        AgentMessage::Custom(object) => object
            .get("usage")
            .and_then(JsonValue::as_object)
            .and_then(|usage| usage.get("cacheWrite1h"))
            .and_then(JsonValue::as_f64),
        _ => None,
    }
}

fn classify_cause(miss: &CacheMiss, ttl_ms: f64) -> CacheMissReason {
    if miss.model_changed {
        CacheMissReason::ModelOrPrefixChanged
    } else if miss.idle_ms >= ttl_ms {
        CacheMissReason::UpstreamTtlExpired
    } else {
        CacheMissReason::ProviderMiss
    }
}

fn assistant_timestamp(entries: &[SessionEntry], index: usize) -> Option<f64> {
    let SessionEntry::Message(message_entry) = entries.get(index)? else {
        return None;
    };
    assistant_view(&message_entry.message).map(|view| view.timestamp)
}

/// 刚压缩后的第一条 assistant 消息，按 `CompactionRepay` 计算一次 miss。
///
/// `scan` 在 compaction 处清空基线，因此这条消息不会进 `collect_cache_misses`。这里把
/// 它自己当作基线（`reported_cache = true`），`detect_miss` 会得到“本轮 prompt 全量
/// 重新计费”的 token 与多花费用；`missed_tokens <= 1024` 时仍按噪声过滤。
fn last_compaction_repay(
    entries: &[SessionEntry],
    models: &dyn ModelPriceSource,
) -> Option<(usize, CacheMiss)> {
    let mut pending = false;
    let mut last = None;
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            SessionEntry::Compaction(_) | SessionEntry::BranchSummary(_) => pending = true,
            SessionEntry::Unknown(_) if matches!(entry.kind(), "compaction" | "branch_summary") => {
                pending = true;
            }
            SessionEntry::Message(message_entry) if pending => {
                let Some(view) = assistant_view(&message_entry.message) else {
                    continue;
                };
                pending = false;
                let prev = PreviousRequest {
                    prompt_tokens: view.usage.prompt_tokens(),
                    model_key: format!("{}/{}", view.provider, view.model),
                    timestamp: view.timestamp,
                    reported_cache: true,
                };
                if let Some(miss) = detect_miss(Some(&prev), &view, models) {
                    last = Some((index, miss));
                }
            }
            _ => {}
        }
    }
    last
}

/// 久置回来提示的上下文门槛：低于该 token 数不提示（重发的钱不值得打扰）。
///
/// 与 `kiana-session` 的 `AUTO_LONG_CACHE_MIN_INPUT_TOKENS` 数值同为 32k，但一个按
/// 久置提示的门槛、一个按 `cacheRetention=auto` 的自动长保留，判定的是不同的事，
/// 有意各自独立，不共用。
pub const STALE_CACHE_MIN_CONTEXT_TOKENS: u64 = 32_000;

/// “这条消息预计约花多少（估算）”的结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaleCacheEstimate {
    /// 估算的美元金额（按未缓存输入单价 × 当前上下文 token 数）。
    pub estimate_usd: f64,
    pub idle_ms: f64,
    pub ttl_ms: f64,
}

/// 久置回来的发送前提示：`idle_ms >= ttl_ms` 且上下文够长时给出估算。
///
/// `input_price_per_million` 是模型的未缓存输入单价（美元 / 百万 token）；估算只按当前
/// 上下文 token 数算，不含输出。返回 `None` 表示不提示。金额只是**估算**，实际用量与
/// 费用始终以 provider 上报的 usage 为准。
pub fn stale_cache_estimate(
    idle_ms: f64,
    ttl_ms: f64,
    context_tokens: u64,
    input_price_per_million: f64,
) -> Option<StaleCacheEstimate> {
    let expired = idle_ms
        .partial_cmp(&ttl_ms)
        .is_some_and(std::cmp::Ordering::is_ge);
    if context_tokens < STALE_CACHE_MIN_CONTEXT_TOKENS || !expired {
        return None;
    }
    Some(StaleCacheEstimate {
        estimate_usd: context_tokens as f64 * input_price_per_million / 1_000_000.0,
        idle_ms,
        ttl_ms,
    })
}

impl StaleCacheEstimate {
    /// 发送前确认文案；金额必须带“估算”字样。
    pub fn notice(&self) -> String {
        format!(
            "这条消息预计约花 ${:.2}（估算），缓存可能已过期；可先压缩再发送 · Enter 直接发送 / Ctrl+R 先压缩再发送 / Esc 取消",
            self.estimate_usd
        )
    }
}
