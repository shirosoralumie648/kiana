//! diff 预览的排版：行号前缀、折行、行内改动高亮和完整/折叠渲染。
use super::super::{clean, style::*};
use super::parse::{Block, DiffLine, LineKind, parse_diff};
use super::{CONTEXT_LINES, FileChange};
use kiana_tui::text::wrap_text_with_ansi;

fn changed_text(theme: Theme, text: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut position = 0usize;
    for &(start, end) in ranges {
        if start < position || end > text.len() || start >= end {
            continue;
        }
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        out.push_str(&text[position..start]);
        out.push_str(&theme.changed(&text[start..end]));
        position = end;
    }
    out.push_str(&text[position..]);
    super::super::prose::word_overlay(text, &out).unwrap_or_else(|| text.to_owned())
}

pub(super) fn styled_rows(theme: Theme, styled: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let inner = width.saturating_sub(3).max(1);
    let pieces = if styled.is_empty() {
        vec![String::new()]
    } else {
        wrap_text_with_ansi(styled, inner)
    };
    pieces
        .into_iter()
        .map(|piece| {
            let label = format!(" {} {}", theme.ink(Rule, "│"), piece);
            theme.paper(Sheet, &fill(&label, width))
        })
        .collect()
}

fn push_styled(out: &mut Vec<String>, theme: Theme, styled: &str, width: usize) {
    out.extend(styled_rows(theme, styled, width));
}

fn push_header(out: &mut Vec<String>, theme: Theme, header: &str, width: usize) {
    push_styled(out, theme, &theme.ink(Strong, header), width);
}

fn push_error(out: &mut Vec<String>, theme: Theme, text: &str, width: usize) {
    push_styled(out, theme, &theme.ink(Peach, text), width);
}

pub(super) fn line_widths(blocks: &[Block]) -> (usize, usize) {
    let mut old = 1usize;
    let mut new = 1usize;
    for block in blocks {
        for line in &block.lines {
            if let Some(number) = line.old {
                old = old.max(number);
            }
            if let Some(number) = line.new {
                new = new.max(number);
            }
        }
    }
    (old.to_string().len(), new.to_string().len())
}

pub(super) fn render_line(
    theme: Theme,
    line: &DiffLine,
    old_width: usize,
    new_width: usize,
    width: usize,
) -> Vec<String> {
    let old = line.old.map(|n| n.to_string()).unwrap_or_default();
    let new = line.new.map(|n| n.to_string()).unwrap_or_default();
    let sign = match line.kind {
        LineKind::Removed => "-",
        LineKind::Added => "+",
        LineKind::Context => " ",
    };
    let tone = match line.kind {
        LineKind::Removed => Red,
        LineKind::Added => Mint,
        LineKind::Context => Text,
    };
    let prefix = format!(
        "{:>ow$} {:>nw$} {} ",
        old,
        new,
        sign,
        ow = old_width,
        nw = new_width
    );
    let body = changed_text(theme, &line.text, &line.changed);
    let styled = format!("{}{}", theme.ink(Hint, &prefix), theme.ink(tone, &body));
    styled_rows(theme, &styled, width)
}

fn push_line(
    out: &mut Vec<String>,
    theme: Theme,
    line: &DiffLine,
    old_width: usize,
    new_width: usize,
    width: usize,
) {
    out.extend(render_line(theme, line, old_width, new_width, width));
}

fn push_blocks(out: &mut Vec<String>, theme: Theme, blocks: &[Block], width: usize) {
    let (old_width, new_width) = line_widths(blocks);
    for block in blocks {
        for line in &block.lines {
            push_line(out, theme, line, old_width, new_width, width);
        }
        if let Some(note) = &block.note {
            push_styled(out, theme, &theme.ink(Hint, note), width);
        }
    }
}

pub(crate) fn render_full(theme: Theme, changes: &[FileChange], width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for change in changes {
        push_header(&mut out, theme, &change.header(), width);
        if let Some(error) = &change.error {
            push_error(&mut out, theme, &format!("无法预览：{error}"), width);
            continue;
        }
        let Some(diff) = change.diff.as_deref() else {
            push_error(&mut out, theme, "无法预览：没有可显示的差异", width);
            continue;
        };
        let diff = clean(diff);
        let blocks = parse_diff(&diff, &change.kind);
        push_blocks(&mut out, theme, &blocks, width);
    }
    out
}

/// 折叠预览：每个改动块至少保留一行删除和一行新增，其余标成“还有 N 行”。
pub(crate) fn render_compact(
    theme: Theme,
    changes: &[FileChange],
    width: usize,
    paging_hint: bool,
    with_header: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for change in changes {
        if with_header {
            push_header(&mut out, theme, &change.header(), width);
        }
        if let Some(error) = &change.error {
            let message = if with_header {
                format!("无法预览：{error}")
            } else {
                format!("无法预览 {}：{error}", change.path)
            };
            push_error(&mut out, theme, &message, width);
            continue;
        }
        let Some(diff) = change.diff.as_deref() else {
            let message = if with_header {
                "无法预览：没有可显示的差异".to_owned()
            } else {
                format!("无法预览 {}：没有可显示的差异", change.path)
            };
            push_error(&mut out, theme, &message, width);
            continue;
        };
        let diff = clean(diff);
        let blocks = parse_diff(&diff, &change.kind);
        let (old_width, new_width) = line_widths(&blocks);
        for block in &blocks {
            let keep = compact_indices(&block.lines);
            for &index in &keep {
                push_line(
                    &mut out,
                    theme,
                    &block.lines[index],
                    old_width,
                    new_width,
                    width,
                );
            }
            let omitted = block.lines.len().saturating_sub(keep.len());
            if omitted > 0 {
                let note = if paging_hint {
                    format!("还有 {omitted} 行，PgDn 查看")
                } else {
                    format!("还有 {omitted} 行")
                };
                push_styled(&mut out, theme, &theme.ink(Hint, &note), width);
            }
            if let Some(note) = &block.note {
                push_styled(&mut out, theme, &theme.ink(Hint, note), width);
            }
        }
    }
    out
}

fn compact_indices(lines: &[DiffLine]) -> Vec<usize> {
    if lines.len() <= 6 {
        return (0..lines.len()).collect();
    }
    let mut keep = Vec::new();
    if let Some(index) = lines.iter().position(|line| line.kind == LineKind::Removed) {
        keep.push(index);
    }
    if let Some(index) = lines.iter().position(|line| line.kind == LineKind::Added) {
        keep.push(index);
    }
    let first_change = lines.iter().position(|line| line.kind != LineKind::Context);
    let last_change = lines
        .iter()
        .rposition(|line| line.kind != LineKind::Context);
    if let Some(first) = first_change {
        let before: Vec<usize> = (0..first)
            .filter(|&index| lines[index].kind == LineKind::Context)
            .collect();
        for &index in before.iter().rev().take(CONTEXT_LINES) {
            if !keep.contains(&index) {
                keep.push(index);
            }
        }
    }
    if let Some(last) = last_change {
        let after: Vec<usize> = (last + 1..lines.len())
            .filter(|&index| lines[index].kind == LineKind::Context)
            .collect();
        for &index in after.iter().take(CONTEXT_LINES) {
            if !keep.contains(&index) {
                keep.push(index);
            }
        }
    }
    if keep.is_empty() {
        return (0..lines.len().min(CONTEXT_LINES * 2)).collect();
    }
    keep.sort_unstable();
    keep.dedup();
    keep
}

pub(crate) fn counts(changes: &[FileChange]) -> (usize, usize) {
    let (mut added, mut removed) = (0usize, 0usize);
    for change in changes {
        if change.error.is_some() {
            continue;
        }
        let Some(diff) = change.diff.as_deref() else {
            continue;
        };
        let diff = clean(diff);
        for block in parse_diff(&diff, &change.kind) {
            for line in block.lines {
                match line.kind {
                    LineKind::Added => added += 1,
                    LineKind::Removed => removed += 1,
                    LineKind::Context => {}
                }
            }
        }
    }
    (added, removed)
}

pub(crate) fn render_text(theme: Theme, text: &str, width: usize) -> Vec<String> {
    let diff = clean(text);
    let blocks = parse_diff(&diff, "update");
    let mut out = Vec::new();
    push_blocks(&mut out, theme, &blocks, width);
    out
}
