//! Width and alignment for the footer status rows.

use kiana_tui::text::{truncate_to_width, visible_width};

const STATUS_GUTTER: usize = 2;
const STATUS_GAP: usize = 3;

pub(super) fn status_width(width: usize) -> usize {
    width.saturating_sub(STATUS_GUTTER * 2)
}

pub(super) fn available_left_width(width: usize, right: &str) -> usize {
    width.saturating_sub(if right.is_empty() {
        0
    } else {
        visible_width(right) + STATUS_GAP
    })
}

pub(super) fn status_row(left: &str, right: &str, width: usize) -> String {
    let content = status_width(width);
    if content == 0 {
        return truncate_to_width(
            if right.is_empty() { left } else { right },
            width,
            "…",
            false,
        );
    }
    let left = truncate_to_width(left, available_left_width(content, right), "…", false);
    let right = truncate_to_width(right, content, "…", false);
    let gap = if right.is_empty() {
        0
    } else {
        content.saturating_sub(visible_width(&left) + visible_width(&right))
    };
    format!(
        "{}{left}{}{right}",
        " ".repeat(STATUS_GUTTER),
        " ".repeat(gap)
    )
}
