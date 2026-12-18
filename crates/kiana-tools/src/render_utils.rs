//! core/tools/render-utils.ts（TUI 渲染共享工具）。
//!
//! 所有函数都是 TS 导出面的逐字移植。关键 JS 语义：
//!
//! - `str` 区分「类型错误」（`None` -> `[invalid arg]`）与 `null`/`undefined`（`Some("")`）。
//! - [`format_read_line_range`] 必须精确返回 `""` / `:N` / `:N-M`（`end === 0` 时省略 `-0`）。
//! - [`format_tool_duration`] 的 `< 60s` 分支与 `formatSize` 共用 JS 风格的 `toFixed(1)`
//!   （`1250ms -> "1.3s"`）。
//! - `format_tool_call_with_args` 的折叠参数按 **UTF-16 code unit** 截到 97 + `...`。
//!
//! # 调用方
//!
//! - `renderers/*`（bash/read/write/edit/ls/find/grep）用本模块组装工具行的调用头与结果文本；
//! - `kiana-interactive` 的工具执行组件复用 `format_tool_call_with_args` 与
//!   `get_text_output`，并提供 `tool_timer_text` 所需的 `invalidate` 回调；
//! - `kiana-extensions::builtins`（codemode、MCP 渲染器）也按 TS 的导出面直接调用；
//! - `kiana-extensions` 的 `@earendil-works/kiana-coding-agent` 虚拟模块通过桥接成员
//!   `formatReadLineRange` 调用本模块。
//!
use kiana_ai::types::{JsonValue, UserContentBlock};

#[cfg(feature = "tui")]
mod tui;
#[cfg(feature = "tui")]
pub use tui::*;

/// `shortenPath(path)`：`os.homedir()` 前缀压缩成 `~/...`；非字符串返回空串。
pub fn shorten_path(path: Option<&JsonValue>) -> String {
    match path {
        Some(JsonValue::String(value)) => shorten_path_str(value),
        _ => String::new(),
    }
}

/// [`shorten_path`] 的字符串形态（渲染器已用 `str` 取到字符串时使用）。
///
/// 取不到 home 时原样返回。判断是**纯词法前缀**比较（`path.starts_with(home)`），不检查
/// 路径分隔符也不做规范化：home 为 `/home/u` 时 `/home/ubuntu/x` 也会被写成 `~buntu/x`
/// （TS 的 `path.startsWith(os.homedir())` 同样是这个行为，见
/// `docs/wiki/reference/spec/ca-tools-compaction-export.md` §2.16）。
pub fn shorten_path_str(path: &str) -> String {
    let Some(home) = kiana_core::home_dir() else {
        return path.to_string();
    };
    let home = home.to_string_lossy();
    if path.starts_with(home.as_ref()) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

/// `str(value)`：字符串原样；`null`/`undefined` -> `Some("")`；其它类型 -> `None`。
///
/// `None` 是「参数类型错误」的判定入口：渲染成 `[invalid arg]`。
///
/// 严格 schema 会把省略的可选参数补成 `null`，所以 `None`（键不存在）与 `Null` 都表示
/// 「空值」；只有 number/boolean/object/array 才是真正的类型错误。
pub fn str(value: Option<&JsonValue>) -> Option<String> {
    match value {
        Some(JsonValue::String(value)) => Some(value.clone()),
        None | Some(JsonValue::Null) => Some(String::new()),
        Some(_) => None,
    }
}

/// JS 模板字符串里的 `${number}`（`String(value)`）：走 ECMAScript `Number::toString`；
/// 非有限值保留 `NaN` / `Infinity` / `-Infinity`（与 `JSON.stringify` 的 `null` 不同）。
fn js_number_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == f64::INFINITY {
        return "Infinity".to_string();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    kiana_json::js_num::format_js_number(value)
}

/// `parseLineNumber(value)`：数字字符串先 `Number()`；非有限数视为非法。
///
/// 空串与纯空白必须先排除：JS 的 `Number("")` 是 0，但 TS 的 `value.trim() !== ""` 守卫让
/// 字符串保持原样，最终被当作非法值（否则 `limit: ""` 会被显示成 0 行）。`"Infinity"` /
/// `"NaN"` 能通过 `Number()`，再由 `Number.isFinite` 判为非法。
fn parse_line_number(value: Option<&JsonValue>) -> Option<f64> {
    match value {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::String(text)) => {
            if kiana_json::js_string::js_trim(text).is_empty() {
                // TS：`value.trim() !== ""` 不成立 → 保持字符串 → 非 number → undefined。
                return None;
            }
            let value = kiana_json::js_num::parse_js_number(text);
            value.is_finite().then_some(value)
        }
        Some(other) => other.as_f64().filter(|value| value.is_finite()),
    }
}

/// `formatReadLineRange(offset, limit)`：`:N` / `:N-M`；无法解析时返回空串。
///
/// `offset` 缺失/null 时从第 1 行开始；`limit` 缺失/null 时只输出起点。结束行是
/// `start + count - 1`（包含式区间），数字全部按 JS 的 `String(number)` 格式化。
///
/// 这里不做范围校验：负数、小数或 `start + count - 1 == 0` 都按 JS 原样处理。`end === 0`
/// 时只输出 `:start`（TS 用真假值判断 `end`，0 是假值）；其它非法输入（无法解析或非有限）
/// 一律返回空串，让调用方只显示路径。
pub fn format_read_line_range(offset: Option<&JsonValue>, limit: Option<&JsonValue>) -> String {
    let offset_null = offset.is_none_or(JsonValue::is_null);
    let limit_null = limit.is_none_or(JsonValue::is_null);
    // 严格 schema 把省略的可选参数表示成 null。
    if offset_null && limit_null {
        return String::new();
    }
    let start = if offset_null {
        1.0
    } else {
        match parse_line_number(offset) {
            Some(value) => value,
            None => return String::new(),
        }
    };
    if limit_null {
        return format!(":{}", js_number_text(start));
    }
    let Some(count) = parse_line_number(limit) else {
        return String::new();
    };
    let end = start + count - 1.0;
    if end == 0.0 {
        format!(":{}", js_number_text(start))
    } else {
        format!(":{}-{}", js_number_text(start), js_number_text(end))
    }
}

/// `replaceTabs(text)`：每个 `\t` 换成三个空格。
pub fn replace_tabs(text: &str) -> String {
    text.replace('\t', "   ")
}

/// `normalizeDisplayText(text)`：删除所有 `\r`。
pub fn normalize_display_text(text: &str) -> String {
    text.replace('\r', "")
}

/// 结果形状（供渲染器使用）。TS: `ToolRenderResultLike<TDetails>`。
///
/// TS 的渲染器从这个形状读取 `content`/`details`。Rust 渲染器直接接收
/// `AgentToolResult<JsonValue>`，本仓库当前没有构造或消费该类型的代码，这里保留它只是为了
/// 对齐 TS 的公开导出面；`details` 在 TS 里可能是 `undefined`，使用方需要自行放宽。
pub struct ToolRenderResultLike<TDetails> {
    /// 结果内容块。
    pub content: Vec<UserContentBlock>,
    /// 结构化详情。
    pub details: TDetails,
}

/// `formatToolDuration(ms)`：`4.2s`、`1m 30s`、`2h 3m 4s`。
///
/// 三段分支：`seconds < 60` 用 `toFixed(1)`（JS 的中点远离零，`1250ms -> "1.3s"`）；
/// 否则对总秒数取 `floor` 后拆出分钟与秒；分钟再达到 60 时继续拆出小时。分支判断发生在
/// 取整之前，所以 `59_999ms` 经 `toFixed(1)` 得到 `"60.0s"`，而 `60_000ms` 走分钟分支
/// 得到 `"1m 0s"`。
pub fn format_tool_duration(ms: f64) -> String {
    let seconds = ms / 1000.0;
    if seconds < 60.0 {
        return format!("{}s", kiana_ai::model_catalog::js_to_fixed(seconds, 1));
    }

    let total_seconds = seconds.floor();
    let minutes = (total_seconds / 60.0).floor();
    let remainder = total_seconds % 60.0;
    if minutes < 60.0 {
        return format!(
            "{}m {}s",
            js_number_text(minutes),
            js_number_text(remainder)
        );
    }

    format!(
        "{}h {}m {}s",
        js_number_text((minutes / 60.0).floor()),
        js_number_text(minutes % 60.0),
        js_number_text(remainder)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn str_distinguishes_types() {
        assert_eq!(str(None), Some(String::new()));
        assert_eq!(str(Some(&JsonValue::Null)), Some(String::new()));
        assert_eq!(str(Some(&JsonValue::String("x".into()))), Some("x".into()));
        assert_eq!(str(Some(&JsonValue::from(1))), None);
    }

    #[test]
    fn line_ranges_match_the_ts_cases() {
        let cases: Vec<(Option<JsonValue>, Option<JsonValue>, &str)> = vec![
            (
                Some(JsonValue::from(25)),
                Some(JsonValue::from(13)),
                ":25-37",
            ),
            (
                Some(JsonValue::String("25".into())),
                Some(JsonValue::String("13".into())),
                ":25-37",
            ),
            (
                Some(JsonValue::Null),
                Some(JsonValue::String("13".into())),
                ":1-13",
            ),
            (
                Some(JsonValue::String("25".into())),
                Some(JsonValue::Null),
                ":25",
            ),
            (None, None, ""),
            (
                Some(JsonValue::String("abc".into())),
                Some(JsonValue::from(13)),
                "",
            ),
            (
                Some(JsonValue::from(25)),
                Some(JsonValue::String(String::new())),
                "",
            ),
            (
                Some(JsonValue::from(25)),
                Some(JsonValue::String("Infinity".into())),
                "",
            ),
        ];
        for (offset, limit, expected) in cases {
            assert_eq!(
                format_read_line_range(offset.as_ref(), limit.as_ref()),
                expected
            );
        }
    }

    #[test]
    fn durations_match_the_ts_table() {
        let cases = [
            (0.0, "0.0s"),
            (4_200.0, "4.2s"),
            (59_900.0, "59.9s"),
            (59_999.0, "60.0s"),
            (60_000.0, "1m 0s"),
            (90_900.0, "1m 30s"),
            (1_592_200.0, "26m 32s"),
            (3_599_999.0, "59m 59s"),
            (3_600_000.0, "1h 0m 0s"),
            (7_384_900.0, "2h 3m 4s"),
            (1_250.0, "1.3s"),
        ];
        for (ms, expected) in cases {
            assert_eq!(format_tool_duration(ms), expected, "{ms}");
        }
    }
}
