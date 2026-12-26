//! 截断行的只读片段入口：解析 rg 的 `submatches`，生成可直接照抄的 read 提示，
//! 以及按需读文件渲染匹配行与上下文行的 [`format_block`]。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use kiana_ai::types::JsonValue;

use super::{
    GREP_MAX_LINE_LENGTH, GrepOperations, format_path, js_array_get, js_number, split_file_lines,
};
use crate::truncate::truncate_line;

/// 通知里最多列出的逐条片段入口数量，避免单条匹配就撑爆输出。
pub(super) const MAX_FRAGMENT_HINTS: usize = 8;

/// `rg --json` 里一条 submatch 的字节范围（相对行文本，半开区间）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SubmatchSpan {
    pub(super) start: usize,
    pub(super) end: usize,
}

/// 从 `data.submatches` 解析命中范围：去掉 `lines.text` 末尾的 `\n`/`\r` 后把偏移
/// clamp 到行文本长度；保留原顺序，不按行去重。
pub(super) fn parse_submatches(
    data: Option<&JsonValue>,
    line_text: Option<&str>,
) -> Vec<SubmatchSpan> {
    let Some(body) = line_text.map(|text| text.trim_end_matches(['\n', '\r'])) else {
        return Vec::new();
    };
    let line_len = body.len();
    let Some(items) = data
        .and_then(|data| data.get("submatches"))
        .and_then(JsonValue::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let start = item.get("start").and_then(JsonValue::as_u64)?;
            let end = item.get("end").and_then(JsonValue::as_u64)?;
            let clamp = |value: u64| usize::try_from(value).unwrap_or(usize::MAX).min(line_len);
            let start = clamp(start);
            let end = clamp(end).max(start);
            Some(SubmatchSpan { start, end })
        })
        .collect()
}

/// 一条截断行命中的可照抄片段入口。
struct FragmentHit {
    path: String,
    line: usize,
    start: usize,
    end: usize,
    version: u64,
    hit_index: usize,
    hit_total: usize,
}

/// 收集本次 grep 输出里被截断且带 `submatches` 的匹配行入口。
#[derive(Default)]
pub(super) struct FragmentHints {
    hits: Vec<FragmentHit>,
    omitted: usize,
}

impl FragmentHints {
    /// 记录一条匹配行：只有行被截断且 `spans` 非空时才生成入口；行号不是正整数时跳过。
    pub(super) fn record(
        &mut self,
        file_path: &Path,
        cwd: &str,
        line_number: f64,
        body: &str,
        spans: &[SubmatchSpan],
    ) {
        if spans.is_empty()
            || !line_number.is_finite()
            || line_number.fract() != 0.0
            || line_number < 1.0
        {
            return;
        }
        let line = line_number as usize;
        let path = crate::path_utils::display_path_relative_to(file_path, cwd);
        let version = crate::read::fingerprint_bytes(body.as_bytes());
        let hit_total = spans.len();
        for (index, span) in spans.iter().enumerate() {
            if self.hits.len() < MAX_FRAGMENT_HINTS {
                self.hits.push(FragmentHit {
                    path: path.clone(),
                    line,
                    start: span.start,
                    end: span.end,
                    version,
                    hit_index: index + 1,
                    hit_total,
                });
            } else {
                self.omitted += 1;
            }
        }
    }

    /// 追加到 `linesTruncated` 通知后面的逐条入口文本；没有命中时为空串。
    pub(super) fn notice_suffix(&self) -> String {
        if self.hits.is_empty() {
            return String::new();
        }
        let mut output = String::new();
        for hit in &self.hits {
            output.push_str(&format!(
                "\n{}:{} offset={} limit=1 byteStart={} byteEnd={} previewVersion={:016x} (hit {}/{})",
                hit.path,
                hit.line,
                hit.line,
                hit.start,
                hit.end,
                hit.version,
                hit.hit_index,
                hit.hit_total
            ));
        }
        if self.omitted > 0 {
            output.push_str(&format!(
                "\n... {} more truncated line hits not shown; narrow the pattern or use read with byteStart/byteEnd.",
                self.omitted
            ));
        }
        output
    }
}

/// `formatBlock(filePath, lineNumber)`：匹配行与 context 行。
///
/// 参数数量与 TS 函数的自由变量一一对应；拆成结构体只会掩盖调用点。
///
/// 文件内容按路径缓存（键是 lossy 后的绝对路径），同一文件的多次匹配只读一次；读取
/// 失败时缓存空内容并输出固定的 `路径:行号: (unable to read file)`。`lines_truncated`
/// 是跨调用累加的「有行被截断」标志，最终变成 `linesTruncated` 通知与 details 字段。
#[allow(clippy::too_many_arguments)]
pub(super) async fn format_block(
    operations: &Arc<dyn GrepOperations>,
    file_cache: &mut HashMap<String, Vec<String>>,
    file_path: &Path,
    line_number: f64,
    context_value: f64,
    search_path: &Path,
    is_directory: bool,
    cwd: &str,
    spans: &[SubmatchSpan],
    lines_truncated: &mut bool,
    fragment_hints: &mut FragmentHints,
) -> Vec<String> {
    let relative_path = format_path(file_path, search_path, is_directory);
    // 同一文件可能出现在多条匹配里；缓存避免重复读盘，也让「读取失败」的结果保持一致。
    let cache_key = file_path.to_string_lossy().into_owned();
    let lines = if let Some(lines) = file_cache.get(&cache_key) {
        lines.clone()
    } else {
        let lines = match operations.read_file(file_path).await {
            Ok(content) => split_file_lines(&content),
            Err(_) => Vec::new(),
        };
        file_cache.insert(cache_key, lines.clone());
        lines
    };
    // 空 Vec 只可能来自读取失败：即使文件为空，`split_file_lines("")` 也会返回一个空行。
    if lines.is_empty() {
        return vec![format!(
            "{relative_path}:{}: (unable to read file)",
            js_number(line_number)
        )];
    }
    let mut block: Vec<String> = Vec::new();
    // TS 不取整：`context: 1.5` 会产生 2.5/3.5/… 的小数行号与空文本（`lines[1.5]` 是 undefined）。
    let start = if context_value > 0.0 {
        (line_number - context_value).max(1.0)
    } else {
        line_number
    };
    let end = if context_value > 0.0 {
        (line_number + context_value).min(lines.len() as f64)
    } else {
        line_number
    };
    let mut current = start;
    // 按 JS number 逐格递增（可能是小数）；非整数下标在 `js_array_get` 里返回 None，
    // 文本退化为空串，对应 TS 的 `lines[current - 1] ?? ""`。
    while current <= end {
        let line_text = js_array_get(&lines, current - 1.0).unwrap_or_default();
        let sanitized = line_text.replace('\r', "");
        let truncated = truncate_line(&sanitized, GREP_MAX_LINE_LENGTH);
        if truncated.was_truncated {
            *lines_truncated = true;
        }
        // 匹配行用 `path:line: text`，上下文行用 `path-line- text`（TS 的两种模板）。
        if current == line_number {
            if truncated.was_truncated {
                fragment_hints.record(file_path, cwd, current, &sanitized, spans);
            }
            block.push(format!(
                "{relative_path}:{}: {}",
                js_number(current),
                truncated.text
            ));
        } else {
            block.push(format!(
                "{relative_path}-{}- {}",
                js_number(current),
                truncated.text
            ));
        }
        current += 1.0;
    }
    block
}
