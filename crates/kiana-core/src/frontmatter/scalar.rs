use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Number, Value};

pub(super) static INT_DECIMAL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[-+]?[0-9]+$").expect("valid decimal integer regex"));
pub(super) static INT_OCTAL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^0o[0-7]+$").expect("valid octal integer regex"));
pub(super) static INT_HEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^0x[0-9a-fA-F]+$").expect("valid hex integer regex"));
pub(super) static FLOAT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[-+]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)(?:[eE][-+]?[0-9]+)?$")
        .expect("valid float regex")
});
/// `yaml` 包 `floatExp` tag 的 test（必须有指数）。
pub(super) static FLOAT_EXP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[-+]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)[eE][-+]?[0-9]+$")
        .expect("valid float exp regex")
});
/// `yaml` 包 `float` tag 的 test（必须有小数点；不接受裸整数）。
pub(super) static FLOAT_DOT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[-+]?(?:\.[0-9]+|[0-9]+\.[0-9]*)$").expect("valid float dot regex")
});
pub(super) static INFINITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[-+]?\.(?:inf|Inf|INF)$").expect("valid infinity regex"));
pub(super) static NAN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.(?:nan|NaN|NAN)$").expect("valid nan regex"));

/// `f64` → `serde_json::Value`（整数值写成 `i64`，与 JS `JSON.stringify` 的 `1` 一致）。
pub(super) fn number_value(value: f64) -> Value {
    if !value.is_finite() {
        // JS 是 Infinity/NaN；JSON 无法表示（JSON.stringify → null），见模块文档。
        return Value::Null;
    }
    // `value as i64` 在越界时饱和：2^63 会落成 `i64::MAX`，而 `i64::MAX as f64` 又恰好
    // 等于 2^63，旧判据 `as_i64 as f64 == value` 会错误地接受它（存成 9223372036854775807）。
    // JS 的 Number 是 double：2^63 只能存成 f64。这里把 i64 快速路径限制在
    // `[-2^63, 2^63)`；-2^63 本身可精确表示，仍写 i64（数值相等）。
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if value.fract() == 0.0 && (-TWO_POW_63..TWO_POW_63).contains(&value) {
        let as_i64 = value as i64;
        if as_i64 as f64 == value {
            return Value::Number(Number::from(as_i64));
        }
    }
    match Number::from_f64(value) {
        Some(number) => Value::Number(number),
        None => Value::Null,
    }
}

pub(super) fn parse_radix_digits(digits: &str, radix: u32) -> f64 {
    let mut value = 0.0_f64;
    for c in digits.chars() {
        let digit = c.to_digit(radix).unwrap_or(0);
        value = value * f64::from(radix) + f64::from(digit);
    }
    value
}

/// TS `yaml` 包（YAML 1.2 core schema）的 plain scalar 解析。
///
/// 判定顺序：空串/`~`/`null`（含大小写变体）→ null；`true`/`false` 三写法 → bool；
/// `.inf`/`.nan` → 值侧 null（JS 的 Infinity/NaN 无法用 `serde_json` 表示）；
/// 十进制/八进制（`0o`）/十六进制（`0x`）整数与浮点 → 数字；其余保持字符串。
/// 数字统一经 `number_value` 转换（整数值优先写成 i64，非有限数落为 null）。
pub(super) fn resolve_plain_scalar(text: &str) -> Value {
    if text.is_empty() || matches!(text, "~" | "null" | "Null" | "NULL") {
        return Value::Null;
    }
    match text {
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    if INFINITY_RE.is_match(text) || NAN_RE.is_match(text) {
        return Value::Null;
    }
    if INT_DECIMAL_RE.is_match(text) {
        return match text.parse::<f64>() {
            Ok(value) => number_value(value),
            Err(_) => Value::String(text.to_string()),
        };
    }
    if INT_OCTAL_RE.is_match(text) {
        return number_value(parse_radix_digits(&text[2..], 8));
    }
    if INT_HEX_RE.is_match(text) {
        return number_value(parse_radix_digits(&text[2..], 16));
    }
    if FLOAT_RE.is_match(text) {
        return match text.parse::<f64>() {
            Ok(value) => number_value(value),
            Err(_) => Value::String(text.to_string()),
        };
    }
    Value::String(text.to_string())
}
