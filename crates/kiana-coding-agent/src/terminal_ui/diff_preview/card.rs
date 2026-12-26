//! 审批卡空间不够时的按块概览。
use super::super::{clean, style::*};
use super::FileChange;
use super::parse::{LineKind, parse_diff};
use super::render::{line_widths, render_line, styled_rows};

struct RenderedBlock {
    lines: Vec<Vec<String>>,
    keep: Vec<bool>,
    note: Vec<String>,
}

struct RenderedChange {
    header: Vec<String>,
    error: Option<Vec<String>>,
    blocks: Vec<RenderedBlock>,
}

fn build_views(theme: Theme, changes: &[FileChange], width: usize) -> (Vec<RenderedChange>, usize) {
    let mut views = Vec::new();
    let mut total_lines = 0usize;
    for change in changes {
        let header = styled_rows(theme, &theme.ink(Strong, &change.header()), width);
        if let Some(error) = &change.error {
            let rows = styled_rows(
                theme,
                &theme.ink(Peach, &format!("无法预览：{error}")),
                width,
            );
            views.push(RenderedChange {
                header,
                error: Some(rows),
                blocks: Vec::new(),
            });
            continue;
        }
        let Some(diff) = change.diff.as_deref() else {
            let rows = styled_rows(
                theme,
                &theme.ink(Peach, "无法预览：没有可显示的差异"),
                width,
            );
            views.push(RenderedChange {
                header,
                error: Some(rows),
                blocks: Vec::new(),
            });
            continue;
        };
        let blocks = parse_diff(&clean(diff), &change.kind);
        let (old_width, new_width) = line_widths(&blocks);
        let mut rendered = Vec::new();
        for block in &blocks {
            let lines: Vec<Vec<String>> = block
                .lines
                .iter()
                .map(|line| render_line(theme, line, old_width, new_width, width))
                .collect();
            total_lines += lines.len();
            let mut keep = vec![false; lines.len()];
            if let Some(index) = block
                .lines
                .iter()
                .position(|line| line.kind == LineKind::Removed)
            {
                keep[index] = true;
            }
            if let Some(index) = block
                .lines
                .iter()
                .position(|line| line.kind == LineKind::Added)
            {
                keep[index] = true;
            }
            if !keep.iter().any(|kept| *kept) && !keep.is_empty() {
                keep[0] = true;
            }
            let note = block
                .note
                .as_deref()
                .map(|note| styled_rows(theme, &theme.ink(Hint, note), width))
                .unwrap_or_default();
            rendered.push(RenderedBlock { lines, keep, note });
        }
        views.push(RenderedChange {
            header,
            error: None,
            blocks: rendered,
        });
    }
    (views, total_lines)
}

fn card_metrics(views: &[RenderedChange]) -> (usize, usize, usize, usize, usize) {
    let kept_essentials: usize = views
        .iter()
        .flat_map(|view| view.blocks.iter())
        .map(|block| block.keep.iter().filter(|kept| **kept).count())
        .sum();
    let header_rows: usize = views.iter().map(|view| view.header.len()).sum();
    let note_rows: usize = views
        .iter()
        .flat_map(|view| view.blocks.iter())
        .map(|block| block.note.len())
        .sum();
    let error_rows: usize = views
        .iter()
        .filter_map(|view| view.error.as_ref())
        .map(Vec::len)
        .sum();
    let essential_line_rows: usize = views
        .iter()
        .flat_map(|view| view.blocks.iter())
        .map(|block| {
            block
                .lines
                .iter()
                .enumerate()
                .filter(|(index, _)| block.keep[*index])
                .map(|(_, rows)| rows.len())
                .sum::<usize>()
        })
        .sum();
    (
        kept_essentials,
        header_rows,
        note_rows,
        error_rows,
        essential_line_rows,
    )
}

fn card_hint(theme: Theme, omitted: usize, width: usize) -> Vec<String> {
    if omitted == 0 {
        Vec::new()
    } else {
        styled_rows(
            theme,
            &theme.ink(Hint, &format!("还有 {omitted} 行，PgDn 查看")),
            width,
        )
    }
}

fn append_spacious(
    out: &mut Vec<String>,
    views: &[RenderedChange],
    show_headers: bool,
    show_notes: bool,
    extra_budget: usize,
) -> usize {
    // 空间够放保底内容时，用剩余空间按原顺序补充其他行。
    let mut extra_used = 0usize;
    let selections: Vec<Vec<Vec<bool>>> = views
        .iter()
        .map(|view| {
            view.blocks
                .iter()
                .map(|block| {
                    let mut chosen = block.keep.clone();
                    for (index, rows) in block.lines.iter().enumerate() {
                        if chosen[index] {
                            continue;
                        }
                        if extra_used + rows.len() <= extra_budget {
                            chosen[index] = true;
                            extra_used += rows.len();
                        }
                    }
                    chosen
                })
                .collect()
        })
        .collect();
    let mut shown_lines = 0usize;
    for (view_index, view) in views.iter().enumerate() {
        if show_headers {
            out.extend(view.header.iter().cloned());
        }
        if let Some(error) = &view.error {
            out.extend(error.iter().cloned());
            continue;
        }
        for (block_index, block) in view.blocks.iter().enumerate() {
            let chosen = &selections[view_index][block_index];
            for (index, rows) in block.lines.iter().enumerate() {
                if chosen[index] {
                    out.extend(rows.iter().cloned());
                    shown_lines += 1;
                }
            }
            if show_notes {
                out.extend(block.note.iter().cloned());
            }
        }
    }
    shown_lines
}

fn append_narrow(out: &mut Vec<String>, views: &[RenderedChange], available: usize) -> usize {
    // 极端窄时按顺序放错误说明和保底行，放不下的计入“还有 N 行”。
    let mut content_rows = 0usize;
    let mut shown_lines = 0usize;
    for view in views {
        if let Some(error) = &view.error {
            for row in error {
                if content_rows + 1 <= available {
                    out.push(row.clone());
                    content_rows += 1;
                }
            }
            continue;
        }
        for block in &view.blocks {
            for (index, rows) in block.lines.iter().enumerate() {
                if !block.keep[index] {
                    continue;
                }
                if content_rows + rows.len() <= available {
                    out.extend(rows.iter().cloned());
                    content_rows += rows.len();
                    shown_lines += 1;
                }
            }
        }
    }
    shown_lines
}

/// 审批卡空间不够时的首屏：每个改动块至少保留一行删除和一行新增，
/// 其余合并成一行“还有 N 行，PgDn 查看”。输出不会超过 `height` 行。
pub(crate) fn render_card_overview(
    theme: Theme,
    changes: &[FileChange],
    width: usize,
    height: usize,
) -> Vec<String> {
    if height == 0 {
        return Vec::new();
    }
    let (views, total_lines) = build_views(theme, changes, width);
    let (kept_essentials, header_rows, note_rows, error_rows, essential_line_rows) =
        card_metrics(&views);
    let initial_omitted = total_lines.saturating_sub(kept_essentials);
    let hint_rows_max = card_hint(theme, initial_omitted, width).len();
    let body_rows = error_rows + essential_line_rows;

    // 先保证每块的删除和新增各一行、错误说明和分页提示，再尽量保留文件头和换行说明。
    let (show_headers, show_notes) =
        if header_rows + note_rows + body_rows + hint_rows_max <= height {
            (true, true)
        } else if header_rows + body_rows + hint_rows_max <= height {
            (true, false)
        } else {
            (false, false)
        };
    let available = height.saturating_sub(hint_rows_max);
    let base_rows = (if show_headers { header_rows } else { 0 })
        + error_rows
        + essential_line_rows
        + (if show_notes { note_rows } else { 0 });

    let mut out = Vec::new();
    let shown_lines = if base_rows <= available {
        append_spacious(
            &mut out,
            &views,
            show_headers,
            show_notes,
            available.saturating_sub(base_rows),
        )
    } else {
        append_narrow(&mut out, &views, available)
    };
    let omitted = total_lines.saturating_sub(shown_lines);
    if omitted > 0 {
        let hint = card_hint(theme, omitted, width);
        if out.len() + hint.len() <= height {
            out.extend(hint);
        }
    }
    out
}
