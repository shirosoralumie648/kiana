//! Keep a bounded first/last page even for a single, very long line.
use super::*;

pub(super) fn render(
    text: &str,
    handle: Option<&ArtifactHandle>,
    limit: u64,
    complete: bool,
) -> (String, usize) {
    let lines = text.lines().count();
    (
        render_lines(text, text, handle, limit, lines, complete),
        lines,
    )
}

pub(super) fn render_lines(
    head_source: &str,
    tail_source: &str,
    handle: Option<&ArtifactHandle>,
    limit: u64,
    total: usize,
    complete: bool,
) -> String {
    let label = label(handle, total, complete);
    let room = limit.saturating_sub(estimate_plain_text_tokens(&label) + 4);
    let head_room = room / 2;
    let tail_room = room - head_room;
    let before = take_prefix_lines(head_source, head_room, total == 1);
    let after = if total == 1 && tail_source.is_empty() {
        clip(head_source, tail_room, true)
    } else {
        take_suffix_lines(tail_source, tail_room)
    };
    format!(
        "{}\n{label}\n{}",
        before.trim_end_matches('\n'),
        after.trim_start_matches('\n')
    )
}

fn label(handle: Option<&ArtifactHandle>, total: usize, complete: bool) -> String {
    match handle {
        Some(h) => format!(
            "[{} · {total} 行 · source={} · read(path=\"{}\"){}]",
            if complete {
                "完整输出已存档"
            } else {
                "已存档当前输出（原文之前已截断）"
            },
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
        None if complete => format!("[存档失败 · {total} 行 · 仅保留预览，请缩小范围重试]"),
        None => format!("[存档失败 · {total} 行 · 原文之前已截断，仅保留当前预览]"),
    }
}

fn take_prefix_lines(text: &str, room: u64, single_line: bool) -> &str {
    if room == 0 {
        return "";
    }
    if single_line {
        return clip(text, room, false);
    }
    if estimate_plain_text_tokens(text) <= room {
        return text;
    }
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        let next = end + line.len();
        if estimate_plain_text_tokens(&text[..next]) <= room {
            end = next;
        } else {
            break;
        }
    }
    if end > 0 {
        &text[..end]
    } else {
        clip(text.split('\n').next().unwrap_or(text), room, false)
    }
}

fn take_suffix_lines(text: &str, room: u64) -> &str {
    if room == 0 {
        return "";
    }
    if estimate_plain_text_tokens(text) <= room {
        return text;
    }
    let parts: Vec<&str> = text.split_inclusive('\n').collect();
    let last_line = parts.last().copied().unwrap_or(text);
    let mut start = text.len();
    for line in parts.into_iter().rev() {
        if line.is_empty() {
            continue;
        }
        let next = start - line.len();
        if estimate_plain_text_tokens(&text[next..]) <= room {
            start = next;
        } else {
            break;
        }
    }
    if start < text.len() {
        &text[start..]
    } else {
        let last = last_line.strip_suffix('\n').unwrap_or(last_line);
        clip(last, room, true)
    }
}

pub(super) fn clip(text: &str, room: u64, reverse: bool) -> &str {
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
    // Include `text.len()` as a candidate even when every intermediate byte
    // length rounds down to an empty prefix (for example, one wide character).
    let (mut low, mut high) = (0, text.len().saturating_add(1));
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
    fn clip_keeps_one_wide_character_at_a_tight_limit() {
        assert_eq!(clip("中中", 1, false), "中");
        assert_eq!(clip("中中", 1, true), "中");
    }

    #[test]
    fn limits_chinese_single_line_and_does_not_duplicate_the_middle() {
        let original = "中".repeat(10000);
        let (preview, lines) = render(&original, None, 100, true);
        assert_eq!(lines, 1);
        assert!(preview.starts_with('中') && preview.ends_with('中'));
        assert!(estimate_plain_text_tokens(&preview) <= 100);
    }

    #[test]
    fn fills_the_budget_with_head_and_tail_lines_instead_of_forty() {
        let original = (1..=10_000)
            .map(|n| format!("row {n}\n"))
            .collect::<String>();
        let (preview, lines) = render(&original, None, 8000, true);
        assert_eq!(lines, 10_000);
        assert!(preview.lines().count() > 81);
        assert!(preview.contains("row 1\n"));
        assert!(preview.ends_with("row 10000\n"));
        assert!(estimate_plain_text_tokens(&preview) <= 8000);
    }

    #[test]
    fn incomplete_source_output_is_not_called_complete() {
        let original = "x".repeat(100_000);
        let (preview, _) = render(&original, None, 100, false);
        assert!(preview.contains("原文之前已截断"));
        assert!(!preview.contains("完整输出已存档"));
    }
}
