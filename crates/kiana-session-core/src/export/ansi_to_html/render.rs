//! Scan ANSI sequences and render or strip them.

use super::style::{TextStyle, apply_sgr_code};

/// TS `escapeHtml`：按 `&`、`<`、`>`、`"`、`'` 的顺序替换；单引号是 `&#039;`。
///
/// 这里用逐字符单遍替换而不是链式 `replace`：既避免把刚生成的 `&amp;` 再转义一次，
/// 也与 TS 五步链式替换的最终结果相同。
fn escape_html_into(text: &str, output: &mut String) {
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#039;"),
            _ => output.push(character),
        }
    }
}

/// 解析 SGR 参数串（`parseInt(p, 10) || 0`）：空参数串 → `[0]`。
///
/// 对应 TS `paramStr ? paramStr.split(";").map(p => parseInt(p, 10) || 0) : [0]`：
/// 空参数串（裸 `ESC[m`）等价于 reset；每个分段只取前导十进制数字（`"12x"` → 12），
/// 没有数字的分段（`""`、`"abc"`）按 0 处理，所以 `1;;3` 中间的 `0` 也是一次 reset。
fn parse_sgr_params(param_str: &str) -> Vec<f64> {
    if param_str.is_empty() {
        return vec![0.0];
    }
    param_str
        .split(';')
        .map(|part| {
            // `parseInt(part, 10)`：取最长的前导十进制数字前缀；没有数字或为 0 都按 0。
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                return 0.0;
            }
            digits.parse::<f64>().unwrap_or(0.0)
        })
        .collect()
}

/// 在 `text[start..]`（`start` 是 ESC 的下标）尝试匹配一个 SGR 序列。
///
/// 返回 `(参数串结束下标, 序列结束下标)`：`param_end` 指向 `m`，`end` 是 `m` 之后。
/// `tool_renderer` 的空白行判定复用该扫描器。
///
/// 只接受 ASCII 数字与 `;`，所以 `ESC[1;2H` 这类 CSI 不匹配；参数串本身不解析值，
/// 调用方用 `start + 2 .. param_end` 切片即可，边界都是 ASCII。
fn match_sgr_at(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    if bytes.get(start) != Some(&0x1b) || bytes.get(start + 1) != Some(&b'[') {
        return None;
    }
    let mut cursor = start + 2;
    while let Some(&byte) = bytes.get(cursor) {
        if byte.is_ascii_digit() || byte == b';' {
            cursor += 1;
        } else {
            break;
        }
    }
    if bytes.get(cursor) == Some(&b'm') {
        Some((cursor, cursor + 1))
    } else {
        None
    }
}

/// 把 ANSI 转义文本转成带内联样式的 HTML。
///
/// 每个 SGR 序列都会关闭并重新打开 span（即使样式未变），因此相邻同色文本会生成
/// 相邻的空 span 片段。
///
/// 算法是单遍线性扫描：普通字节逐个前进；命中 SGR 时跳过整段序列。样式状态
/// `TextStyle` 在整段文本内延续（同一行里未 reset 的颜色会影响后续文本），但每次
/// 调用都从默认样式重新开始，所以 [`ansi_lines_to_html`] 的各行互不影响。
///
/// 输入非法或序列被截断都不会报错：无法匹配的部分作为普通文本转义后输出。
pub fn ansi_to_html(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut style = TextStyle::default();
    let mut result = String::with_capacity(text.len());
    let mut last_index = 0_usize;
    let mut in_span = false;
    let mut cursor = 0_usize;

    while cursor < bytes.len() {
        if let Some((param_end, sequence_end)) = match_sgr_at(bytes, cursor) {
            let before = &text[last_index..cursor];
            if !before.is_empty() {
                escape_html_into(before, &mut result);
            }

            let params = parse_sgr_params(&text[cursor + 2..param_end]);
            if in_span {
                result.push_str("</span>");
                in_span = false;
            }
            apply_sgr_code(&params, &mut style);
            if style.has_style() {
                result.push_str("<span style=\"");
                result.push_str(&style.to_inline_css());
                result.push_str("\">");
                in_span = true;
            }

            last_index = sequence_end;
            cursor = sequence_end;
            continue;
        }
        cursor += 1;
    }

    let remaining = &text[last_index..];
    if !remaining.is_empty() {
        escape_html_into(remaining, &mut result);
    }
    if in_span {
        result.push_str("</span>");
    }
    result
}

/// 去掉一行里的所有 SGR 序列（其它字节原样保留）。
///
/// 识别规则复用 `ansi_to_html` 的 `match_sgr_at`：只去掉完整的 `ESC [ 数字/; m`
/// 序列，光标控制等其它转义保留，因此在 `trim` 判定中不会被误当成空白。
pub fn strip_sgr(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut output = String::with_capacity(line.len());
    let mut last_index = 0_usize;
    let mut cursor = 0_usize;
    while cursor < bytes.len() {
        if let Some((_, sequence_end)) = match_sgr_at(bytes, cursor) {
            output.push_str(&line[last_index..cursor]);
            last_index = sequence_end;
            cursor = sequence_end;
            continue;
        }
        cursor += 1;
    }
    output.push_str(&line[last_index..]);
    output
}

/// 把 ANSI 行数组转成 HTML：每行包一个 `<div class="ansi-line">`。
///
/// 各行的 `div` 直接相连，空行用 `&nbsp;` 保留可见高度。每行独立转换，
/// 上一行的样式不会延续到下一行。
///
/// 工具渲染器的组件先按
/// 固定宽度渲染成 ANSI 行，再交给本函数拼成 HTML。
pub fn ansi_lines_to_html(lines: &[String]) -> String {
    let mut result = String::new();
    for line in lines {
        let converted = ansi_to_html(line);
        result.push_str("<div class=\"ansi-line\">");
        if converted.is_empty() {
            result.push_str("&nbsp;");
        } else {
            result.push_str(&converted);
        }
        result.push_str("</div>");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_html_uses_ts_entities() {
        let mut output = String::new();
        escape_html_into("&<>\"'", &mut output);
        assert_eq!(output, "&amp;&lt;&gt;&quot;&#039;");
    }

    #[test]
    fn parses_js_parse_int_semantics() {
        assert_eq!(parse_sgr_params(""), vec![0.0]);
        assert_eq!(parse_sgr_params("1;;3"), vec![1.0, 0.0, 3.0]);
        assert_eq!(parse_sgr_params("12x"), vec![12.0]);
        assert_eq!(parse_sgr_params("abc"), vec![0.0]);
    }
}
