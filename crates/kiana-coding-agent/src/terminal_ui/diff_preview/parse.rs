//! unified diff 解析：行号、上下文裁剪和行内改动范围。
use super::CONTEXT_LINES;

const MAX_LCS_CELLS: usize = 250_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LineKind {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Debug)]
pub(super) struct DiffLine {
    pub(super) old: Option<usize>,
    pub(super) new: Option<usize>,
    pub(super) kind: LineKind,
    pub(super) text: String,
    pub(super) changed: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Block {
    pub(super) lines: Vec<DiffLine>,
    pub(super) note: Option<String>,
}

fn split_diff_lines(diff: &str) -> Vec<&str> {
    if diff.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = diff.split('\n').collect();
    if diff.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn split_count(part: &str) -> Option<(usize, usize)> {
    let (start, count) = match part.split_once(',') {
        Some((start, count)) => (start, count),
        None => (part, "1"),
    };
    Some((start.parse().ok()?, count.parse().ok()?))
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_part, rest) = rest.split_once(" +")?;
    let (old_start, old_count) = split_count(old_part)?;
    let (new_part, _) = rest.split_once(" @@")?;
    let (new_start, new_count) = split_count(new_part)?;
    Some((old_start, old_count, new_start, new_count))
}

fn parse_raw(diff: &str, change_kind: &str) -> Vec<Block> {
    let lines = split_diff_lines(diff);
    let mut block = Block::default();
    match change_kind {
        "add" => {
            let mut new = 1usize;
            for line in lines {
                block.lines.push(DiffLine {
                    old: None,
                    new: Some(new),
                    kind: LineKind::Added,
                    text: line.to_owned(),
                    changed: Vec::new(),
                });
                new += 1;
            }
        }
        "delete" => {
            let mut old = 1usize;
            for line in lines {
                block.lines.push(DiffLine {
                    old: Some(old),
                    new: None,
                    kind: LineKind::Removed,
                    text: line.to_owned(),
                    changed: Vec::new(),
                });
                old += 1;
            }
        }
        _ => {
            let (mut old, mut new) = (1usize, 1usize);
            for line in lines {
                if line == "\\ No newline at end of file" {
                    continue;
                }
                if let Some(rest) = line.strip_prefix('-') {
                    block.lines.push(DiffLine {
                        old: Some(old),
                        new: None,
                        kind: LineKind::Removed,
                        text: rest.to_owned(),
                        changed: Vec::new(),
                    });
                    old += 1;
                } else if let Some(rest) = line.strip_prefix('+') {
                    block.lines.push(DiffLine {
                        old: None,
                        new: Some(new),
                        kind: LineKind::Added,
                        text: rest.to_owned(),
                        changed: Vec::new(),
                    });
                    new += 1;
                } else {
                    let text = line.strip_prefix(' ').unwrap_or(line).to_owned();
                    block.lines.push(DiffLine {
                        old: Some(old),
                        new: Some(new),
                        kind: LineKind::Context,
                        text,
                        changed: Vec::new(),
                    });
                    old += 1;
                    new += 1;
                }
            }
        }
    }
    if block.lines.is_empty() {
        Vec::new()
    } else {
        vec![block]
    }
}

struct HunkState {
    block: Block,
    old_line: usize,
    new_line: usize,
    old_left: usize,
    new_left: usize,
    last: Option<LineKind>,
}

fn consume_hunk_line(current: &mut HunkState, line: &str) -> bool {
    if let Some(rest) = line.strip_prefix(' ') {
        current.block.lines.push(DiffLine {
            old: Some(current.old_line),
            new: Some(current.new_line),
            kind: LineKind::Context,
            text: rest.to_owned(),
            changed: Vec::new(),
        });
        current.old_line += 1;
        current.new_line += 1;
        current.old_left = current.old_left.saturating_sub(1);
        current.new_left = current.new_left.saturating_sub(1);
        current.last = Some(LineKind::Context);
    } else if let Some(rest) = line.strip_prefix('-') {
        current.block.lines.push(DiffLine {
            old: Some(current.old_line),
            new: None,
            kind: LineKind::Removed,
            text: rest.to_owned(),
            changed: Vec::new(),
        });
        current.old_line += 1;
        current.old_left = current.old_left.saturating_sub(1);
        current.last = Some(LineKind::Removed);
    } else if let Some(rest) = line.strip_prefix('+') {
        current.block.lines.push(DiffLine {
            old: None,
            new: Some(current.new_line),
            kind: LineKind::Added,
            text: rest.to_owned(),
            changed: Vec::new(),
        });
        current.new_line += 1;
        current.new_left = current.new_left.saturating_sub(1);
        current.last = Some(LineKind::Added);
    } else if line.is_empty() && (current.old_left > 0 || current.new_left > 0) {
        current.block.lines.push(DiffLine {
            old: Some(current.old_line),
            new: Some(current.new_line),
            kind: LineKind::Context,
            text: String::new(),
            changed: Vec::new(),
        });
        current.old_line += 1;
        current.new_line += 1;
        current.old_left = current.old_left.saturating_sub(1);
        current.new_left = current.new_left.saturating_sub(1);
        current.last = Some(LineKind::Context);
    } else {
        return false;
    }
    true
}

pub(super) fn parse_diff(diff: &str, change_kind: &str) -> Vec<Block> {
    let lines = split_diff_lines(diff);
    if !lines.iter().any(|line| line.starts_with("@@ ")) {
        // 新旧内容相同生成的 unified patch 只有两行文件头，没有任何真实内容。
        let header_only = lines.len() == 2
            && lines[0]
                .strip_prefix("--- ")
                .zip(lines[1].strip_prefix("+++ "))
                .is_some_and(|(old, new)| old == new);
        if header_only {
            return Vec::new();
        }
        let mut blocks = parse_raw(diff, change_kind);
        for block in &mut blocks {
            pair_lines(&mut block.lines);
        }
        return blocks;
    }
    let mut blocks = Vec::new();
    let mut state: Option<HunkState> = None;
    let mut old_no_newline = false;
    let mut new_no_newline = false;

    for line in lines {
        if let Some(current) = state.as_ref() {
            if current.old_left == 0
                && current.new_left == 0
                && line != "\\ No newline at end of file"
            {
                let done = state.take().expect("checked");
                blocks.push(done.block);
            }
        }
        if let Some(current) = state.as_mut() {
            if line == "\\ No newline at end of file" {
                match current.last {
                    Some(LineKind::Removed) => old_no_newline = true,
                    Some(LineKind::Added) => new_no_newline = true,
                    Some(LineKind::Context) => {
                        old_no_newline = true;
                        new_no_newline = true;
                    }
                    None => {}
                }
                continue;
            }
            if consume_hunk_line(current, line) {
                continue;
            }
            let done = state.take().expect("checked");
            blocks.push(done.block);
        }
        if let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(line) {
            state = Some(HunkState {
                block: Block::default(),
                old_line: old_start,
                new_line: new_start,
                old_left: old_count,
                new_left: new_count,
                last: None,
            });
        }
    }
    if let Some(done) = state.take() {
        blocks.push(done.block);
    }
    for block in &mut blocks {
        pair_lines(&mut block.lines);
        trim_context(&mut block.lines, CONTEXT_LINES);
    }
    if change_kind == "update" && old_no_newline != new_no_newline {
        if let Some(block) = blocks.last_mut() {
            block.note = Some("文件末尾换行有变化".into());
        }
    }
    blocks
}

fn trim_context(lines: &mut Vec<DiffLine>, keep: usize) {
    let count = lines.len();
    if count == 0 {
        return;
    }
    let mut kept = vec![false; count];
    for (index, line) in lines.iter().enumerate() {
        if line.kind != LineKind::Context {
            kept[index] = true;
        }
    }
    let mut index = 0usize;
    while index < count {
        if lines[index].kind != LineKind::Context {
            index += 1;
            continue;
        }
        let start = index;
        while index < count && lines[index].kind == LineKind::Context {
            index += 1;
        }
        let end = index;
        let before = start > 0;
        let after = end < count;
        if before {
            for slot in kept.iter_mut().take((start + keep).min(end)).skip(start) {
                *slot = true;
            }
        }
        if after {
            let tail_start = end.saturating_sub(keep).max(start);
            for slot in kept.iter_mut().take(end).skip(tail_start) {
                *slot = true;
            }
        }
        if !before && !after {
            for slot in kept.iter_mut().take((start + keep).min(end)).skip(start) {
                *slot = true;
            }
        }
    }
    let mut index = 0usize;
    lines.retain(|_| {
        let keep_line = kept[index];
        index += 1;
        keep_line
    });
}

fn pair_lines(lines: &mut [DiffLine]) {
    let mut index = 0usize;
    while index < lines.len() {
        if lines[index].kind != LineKind::Removed {
            index += 1;
            continue;
        }
        let removed_start = index;
        while index < lines.len() && lines[index].kind == LineKind::Removed {
            index += 1;
        }
        let removed_end = index;
        let added_start = index;
        while index < lines.len() && lines[index].kind == LineKind::Added {
            index += 1;
        }
        let added_end = index;
        if added_end == added_start {
            continue;
        }
        let pairs = (removed_end - removed_start).min(added_end - added_start);
        for offset in 0..pairs {
            let old_text = lines[removed_start + offset].text.clone();
            let new_text = lines[added_start + offset].text.clone();
            let (old_ranges, new_ranges) = changed_ranges(&old_text, &new_text);
            lines[removed_start + offset].changed = old_ranges;
            lines[added_start + offset].changed = new_ranges;
        }
    }
}

fn char_offsets(chars: &[char]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(chars.len() + 1);
    let mut byte = 0usize;
    offsets.push(0);
    for ch in chars {
        byte += ch.len_utf8();
        offsets.push(byte);
    }
    offsets
}

fn bool_ranges(flags: &[bool], base_char: usize, offsets: &[usize]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut index = 0usize;
    while index < flags.len() {
        if !flags[index] {
            index += 1;
            continue;
        }
        let start = index;
        while index < flags.len() && flags[index] {
            index += 1;
        }
        let end = index;
        ranges.push((offsets[base_char + start], offsets[base_char + end]));
    }
    ranges
}

fn changed_ranges(old: &str, new: &str) -> (Vec<(usize, usize)>, Vec<(usize, usize)>) {
    if old == new {
        return (Vec::new(), Vec::new());
    }
    let old_chars: Vec<char> = old.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();
    let old_offsets = char_offsets(&old_chars);
    let new_offsets = char_offsets(&new_chars);
    let mut prefix = 0usize;
    while prefix < old_chars.len()
        && prefix < new_chars.len()
        && old_chars[prefix] == new_chars[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_chars.len().saturating_sub(prefix)
        && suffix < new_chars.len().saturating_sub(prefix)
        && old_chars[old_chars.len() - 1 - suffix] == new_chars[new_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_mid = &old_chars[prefix..old_chars.len() - suffix];
    let new_mid = &new_chars[prefix..new_chars.len() - suffix];
    if old_mid.is_empty() && new_mid.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if old_mid.len().saturating_mul(new_mid.len()) > MAX_LCS_CELLS {
        let old_ranges = if old_mid.is_empty() {
            Vec::new()
        } else {
            vec![(old_offsets[prefix], old_offsets[prefix + old_mid.len()])]
        };
        let new_ranges = if new_mid.is_empty() {
            Vec::new()
        } else {
            vec![(new_offsets[prefix], new_offsets[prefix + new_mid.len()])]
        };
        return (old_ranges, new_ranges);
    }
    let (m, n) = (old_mid.len(), new_mid.len());
    let stride = n + 1;
    let mut table = vec![0u16; (m + 1) * stride];
    for i in 1..=m {
        for j in 1..=n {
            table[i * stride + j] = if old_mid[i - 1] == new_mid[j - 1] {
                table[(i - 1) * stride + (j - 1)] + 1
            } else {
                table[(i - 1) * stride + j].max(table[i * stride + (j - 1)])
            };
        }
    }
    let mut old_changed = vec![false; m];
    let mut new_changed = vec![false; n];
    let (mut i, mut j) = (m, n);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && old_mid[i - 1] == new_mid[j - 1] {
            i -= 1;
            j -= 1;
        } else if j == 0 || (i > 0 && table[(i - 1) * stride + j] >= table[i * stride + (j - 1)]) {
            old_changed[i - 1] = true;
            i -= 1;
        } else {
            new_changed[j - 1] = true;
            j -= 1;
        }
    }
    (
        bool_ranges(&old_changed, prefix, &old_offsets),
        bool_ranges(&new_changed, prefix, &new_offsets),
    )
}
