//! `combineUsage` 的合并实现。
//!
//! 从 `usage_totals` 拆出，保持主文件在架构行数限制内；
//! 公开路径仍由 `usage_totals::combine_usage` 重新导出。

use kiana_ai::types::{Usage, UsageCost};

/// `combineUsage(first, second)`：保留任一侧报告的可选 token 拆分。
///
/// # 合并规则
///
/// - 四个基础 token 字段与 `total_tokens` 逐项相加（`saturating_add`），`total_tokens`
///   不按四项重算。
/// - `cache_write1h` / `reasoning` 是可选拆分：**两侧都是 `None` 时结果才是 `None`**；
///   否则把 `None` 当 0 相加。这与 TS 的“任一侧 `!== undefined` 才写出键”对应。
/// - `cost` 的五个数值逐项相加（`total` 相加，不重算）。
/// - `total_from_provider` 恒为 `Some(bool)`：只有两侧都是 `Some(true)` 才为 `true`；
///   `None` 视为 false（TS 的 `a === true && b === true`）。
///
/// 因此合并结果不是“重新计价”，而是两个已定价结果的算术和。
///
/// TS: `usage-totals.ts#combineUsage`
pub fn combine_usage(first: &Usage, second: &Usage) -> Usage {
    Usage {
        input: first.input.saturating_add(second.input),
        output: first.output.saturating_add(second.output),
        cache_read: first.cache_read.saturating_add(second.cache_read),
        cache_read_evidence: match (&first.cache_read_evidence, &second.cache_read_evidence) {
            (None, None) => None,
            (Some(first), Some(second)) => Some(first.combine(second)),
            (Some(known), None) | (None, Some(known)) => {
                let mut evidence = known.checked();
                evidence.legacy_unknown = true;
                Some(evidence)
            }
        },
        cache_write: first.cache_write.saturating_add(second.cache_write),
        // 任一侧报告过 1h 拆分就输出和（缺省按 0）；两侧都缺省时保持 `None`，序列化省略该键。
        cache_write1h: match (first.cache_write1h, second.cache_write1h) {
            (None, None) => None,
            (first, second) => Some(first.unwrap_or(0).saturating_add(second.unwrap_or(0))),
        },
        reasoning: match (first.reasoning, second.reasoning) {
            (None, None) => None,
            (first, second) => Some(first.unwrap_or(0).saturating_add(second.unwrap_or(0))),
        },
        total_tokens: first.total_tokens.saturating_add(second.total_tokens),
        cost: UsageCost {
            input: first.cost.input + second.cost.input,
            output: first.cost.output + second.cost.output,
            cache_read: first.cost.cache_read + second.cost.cache_read,
            cache_write: first.cost.cache_write + second.cost.cache_write,
            total: first.cost.total + second.cost.total,
            // 只有两侧都是 provider 报告的总额时，和才是 provider 报告。
            total_from_provider: Some(
                first.cost.total_from_provider == Some(true)
                    && second.cost.total_from_provider == Some(true),
            ),
        },
        web_search_requests: first
            .web_search_requests
            .saturating_add(second.web_search_requests),
    }
}
