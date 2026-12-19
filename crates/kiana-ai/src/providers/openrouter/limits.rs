//! Interpreting provider-specific numeric limits.

/// JS 数字真值（`0`、`NaN` 为假）。
///
/// 用于复刻 TS 里 `top_provider.context_length || context_length` 与
/// `top_provider.max_completion_tokens` 的判定：OpenRouter 把“没有限额”表示为缺键、
/// `null` 或 `0`，这三种都必须回落到下一个来源，所以不能只判 `Option::is_some`。
/// 它只处理数字限额；pricing 的真值判断走 `is_truthy`（见调用处），后者还能表达
/// 对象/数组为真、空串为假等本函数做不到的判定。
pub(super) fn truthy_number(value: Option<f64>) -> Option<f64> {
    value.filter(|value| *value != 0.0 && !value.is_nan())
}

/// 把 JS 的 `number` 写进 `Model` 的 `Option<u64>` 字段。
///
/// TS 的 `contextWindow`/`maxTokens` 是 `number`，原样保存任意数值；Rust 的 `Model` 用 `u64`
/// 承载 token 数（spec §2.1.2 的类型选择），所以小数被截断、负数与超过 `u64::MAX` 的值饱和。
/// 只影响上游返回非法数字的情况（OpenRouter 的 `context_length`/`max_completion_tokens`）。
/// 非数值的 JSON 值（如字符串 `"1000"`）在 TS 里是真值并被原样赋值，Rust 的 `as_f64` 取不到
/// 数字，因此退回目录里的原值（固定结构体无法表达非数字）。
///
/// `as u64` 是 Rust 的饱和转换：负数变 `0`、超过 `u64::MAX` 的值封顶、小数向零截断。
/// 调用方（`personalize_open_router_catalog`）已先用 `truthy_number` 过滤掉 0/NaN，
/// 但负数与 `+∞` 仍可能传进来（`truthy_number` 不拦它们），由上面的饱和转换兜底。
pub(super) fn to_token_count(value: Option<f64>) -> Option<u64> {
    value.map(|value| value as u64)
}
