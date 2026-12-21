//! Keep a bounded first/last page even for a single, very long line.
use super::*;

pub(super) fn render(text: &str, handle: Option<&ArtifactHandle>, limit: u64) -> (String, usize) {
    let lines = text.lines().count();
    (render_lines(text, handle, limit, lines), lines)
}

pub(super) fn render_lines(
    text: &str,
    handle: Option<&ArtifactHandle>,
    limit: u64,
    total: usize,
) -> String {
    let lines = text.lines().count();
    let label = match handle {
        Some(h) => format!(
            "[完整输出已存档 · {total} 行 · source={} · read(path=\"{}\"){}]",
            h.path
                .file_stem()
                .and_then(|name| name.to_str())
                .and_then(|name| name.split_once('.'))
                .map_or_else(
                    || "tool".into(),
                    |(_, tool)| tool
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                        .take(24)
                        .collect::<String>()
                ),
            h.uri(),
            if h.redacted { " · 已脱敏" } else { "" }
        ),
        None => format!("[存档失败 · {total} 行 · 仅保留预览，请缩小范围重试]"),
    };
    let room = limit.saturating_sub(estimate_plain_text_tokens(&label) + 2) / 2;
    // Use a line boundary whenever it fits. For fewer than 80 lines, do
    // not echo the same text twice just to fill out the preview.
    let first = text
        .split_inclusive('\n')
        .take(40.min(lines.div_ceil(2)))
        .map(str::len)
        .sum::<usize>();
    let suffix = text.strip_suffix('\n').unwrap_or(text);
    let tail_start = suffix
        .rmatch_indices('\n')
        .nth(40.min(lines / 2).saturating_sub(1))
        .map_or(0, |(index, _)| index + 1);
    let last = &text[tail_start..];
    let before = clip(&text[..first], room, false);
    let after = clip(if lines == 1 { text } else { last }, room, true);
    format!(
        "{}\n{label}\n{}",
        before.trim_end_matches('\n'),
        after.trim_start_matches('\n')
    )
}

fn clip(text: &str, room: u64, reverse: bool) -> &str {
    if room == 0 {
        return "";
    }
    if estimate_plain_text_tokens(text) <= room {
        return text;
    }
    // Search in bytes, rounding toward the retained slice. Token estimates
    // are monotonic and UTF-8 boundaries are kept on both sides.
    let slice = |length: usize| {
        if reverse {
            &text[text.ceil_char_boundary(text.len() - length)..]
        } else {
            &text[..text.floor_char_boundary(length)]
        }
    };
    let (mut low, mut high) = (0, text.len());
    while low + 1 < high {
        let mid = low + (high - low) / 2;
        if estimate_plain_text_tokens(slice(mid)) <= room {
            low = mid;
        } else {
            high = mid;
        }
    }
    slice(low)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_chinese_single_line_and_does_not_duplicate_the_middle() {
        let original = "中".repeat(10000);
        let (preview, lines) = render(&original, None, 100);
        assert_eq!(lines, 1);
        assert!(preview.starts_with('中') && preview.ends_with('中'));
        assert!(estimate_plain_text_tokens(&preview) <= 100);
        let original = (1..=3000).map(|n| format!("row {n}\n")).collect::<String>();
        let (preview, lines) = render(&original, None, 8000);
        assert_eq!(lines, 3000);
        assert_eq!(preview.lines().count(), 81);
        assert!(preview.contains("row 40\n"));
        assert!(!preview.contains("row 41\n"));
        assert!(preview.contains("row 2961\n"));
        assert!(preview.ends_with("row 3000\n"));
    }
}
